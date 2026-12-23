//! The parts twilight's cache does not have.

use std::time::{Duration, UNIX_EPOCH};

use aether_store::{Before, Guild, Messages, Retention, Store};
use serde_json::{Value, json};
use twilight_model::{
	gateway::event::Event,
	guild::Permissions,
	id::{Id, marker::GuildMarker},
};

const GUILD: Id<GuildMarker> = Id::new(1);
const MEMBERS: Retention = Retention { members: true, usernames: false, messages: false, voice_states: false };

fn member(id: u64, roles: &[&str]) -> Value {
	json!({
		"deaf": false, "mute": false, "flags": 0, "pending": false, "nick": null, "roles": roles, "guild_id": "1",
		"joined_at": "2026-01-01T00:00:00.000000+00:00",
		"user": { "id": id.to_string(), "username": format!("user-{id}"), "discriminator": "0", "avatar": null },
	})
}

fn role(id: u64, permissions: u64) -> Value {
	json!({
		"id": id.to_string(), "name": "role", "color": 0, "hoist": false, "managed": false, "mentionable": false,
		"colors": { "primary_color": 0, "secondary_color": null, "tertiary_color": null },
		"permissions": permissions.to_string(), "position": 1, "flags": 0,
	})
}

fn channel(id: u64, kind: u64, parent: Option<&str>, flags: u64) -> Value {
	json!({
		"id": id.to_string(), "guild_id": "1", "type": kind, "name": "___hidden___", "parent_id": parent, "flags": flags,
		"permission_overwrites": [{ "id": "1", "type": 0, "allow": "0", "deny": "1024" }],
	})
}

fn connect(store: &Store) {
	let guild = json!({
		"id": "1", "name": "guild", "owner_id": "899", "afk_timeout": 60, "features": [], "emojis": [], "presences": [],
		"channels": [channel(20, 0, None, 1 << 17), channel(21, 0, None, 0)], "threads": [], "voice_states": [],
		"members": [member(900, &["10"])], "stickers": [], "default_message_notifications": 0, "nsfw_level": 0,
		"explicit_content_filter": 0, "mfa_level": 0, "preferred_locale": "en-US", "premium_tier": 0, "large": true,
		"premium_progress_bar_enabled": false, "system_channel_flags": 0, "verification_level": 0, "member_count": 3,
		"unavailable": false, "roles": [role(1, 1024), role(10, 8)],
	});
	store.apply(&Event::GuildCreate(Box::new(serde_json::from_value(guild).unwrap())));
}

fn store() -> Store {
	let store = Store::new(Id::new(900));
	connect(&store);
	store
}

fn chunk(index: u64, count: u64, ids: &[u64]) -> Event {
	let members = ids.iter().map(|id| member(*id, &["10"])).collect::<Vec<_>>();
	let chunk =
		json!({ "guild_id": "1", "chunk_index": index, "chunk_count": count, "members": members, "not_found": [] });
	Event::MemberChunk(serde_json::from_value(chunk).unwrap())
}

fn known_members(store: &Store) -> Vec<u64> {
	let mut ids = store
		.read(GUILD, |guild| guild.members.iter().flat_map(|members| members.iter()).map(|(id, _)| id.get()).collect())
		.unwrap_or(vec![]);
	ids.sort_unstable();
	ids
}

fn message(id: u64, content: &str) -> Value {
	json!({
		"id": id.to_string(), "channel_id": "21", "guild_id": "1", "content": content, "type": 0, "tts": false,
		"author": { "id": "5", "username": "user", "discriminator": "0", "avatar": null }, "attachments": [],
		"embeds": [], "mentions": [], "mention_roles": [], "mention_everyone": false, "pinned": false,
		"timestamp": "2026-12-22T00:00:00.000000+00:00", "edited_timestamp": null,
	})
}

#[test]
fn personal_data_is_kept_only_where_needed() {
	let store = store();
	store.apply(&chunk(0, 1, &[5, 6]));
	store.apply(&Event::MessageCreate(Box::new(serde_json::from_value(message(50, "hello")).unwrap())));
	store.read(GUILD, |guild| {
		assert!(guild.members.is_none() && guild.messages.is_none());
		assert!(guild.me.is_some());
	});

	store.set_retention(GUILD, MEMBERS);
	assert_eq!(store.read(GUILD, Guild::needs_members), Some(true));
	store.apply(&chunk(0, 1, &[5, 6]));
	assert_eq!(known_members(&store), [5, 6]);
	store.set_retention(GUILD, MEMBERS);
	assert_eq!(store.read(GUILD, Guild::needs_members), Some(false));

	store.set_retention(GUILD, Retention::default());
	assert!(known_members(&store).is_empty());
}

#[test]
fn members_who_left_during_a_disconnect_are_dropped() {
	let store = store();
	store.set_retention(GUILD, MEMBERS);
	store.apply(&chunk(0, 2, &[5, 6]));
	store.apply(&chunk(1, 2, &[7]));

	connect(&store);
	assert!(store.read(GUILD, |guild| guild.needs_members()).unwrap());
	// A request that stops halfway must not drop anyone.
	store.apply(&chunk(0, 2, &[5]));
	store.apply(&chunk(0, 2, &[5]));
	store.apply(&Event::MemberAdd(Box::new(serde_json::from_value(member(8, &[])).unwrap())));
	assert_eq!(known_members(&store), [5, 6, 7, 8]);
	store.apply(&chunk(1, 2, &[7]));
	assert_eq!(known_members(&store), [5, 7, 8]);
	assert!(!store.read(GUILD, |guild| guild.needs_members()).unwrap());
}

#[test]
fn a_deleted_role_does_not_look_like_a_role_change() {
	let store = store();
	store.set_retention(GUILD, MEMBERS);
	store.apply(&chunk(0, 1, &[5]));
	let delete = json!({ "guild_id": "1", "role_id": "10" });
	store.apply(&Event::RoleDelete(serde_json::from_value(delete).unwrap()));

	let before = store.apply(&Event::MemberUpdate(Box::new(serde_json::from_value(member(5, &[])).unwrap())));
	let Before::Member { member, .. } = before else { panic!("{before:?}") };
	assert!(member.roles.is_empty());
}

#[test]
fn voice_states_say_whether_the_previous_one_is_known() {
	let voice = |user: u64, channel: Option<&str>| {
		let state = json!({
			"guild_id": "1", "user_id": user.to_string(), "channel_id": channel, "session_id": "a", "deaf": false,
			"mute": false, "self_deaf": false, "self_mute": false, "self_video": false, "suppress": false,
			"request_to_speak_timestamp": null,
		});
		Event::VoiceStateUpdate(Box::new(serde_json::from_value(state).unwrap()))
	};
	let store = store();
	store.set_retention(GUILD, Retention::default());
	assert_eq!(store.apply(&voice(5, Some("20"))), Before::Unknown);

	store.set_retention(GUILD, Retention { voice_states: true, ..Retention::default() });
	assert_eq!(store.apply(&voice(5, None)), Before::Unknown);
	connect(&store);
	assert_eq!(store.apply(&voice(5, Some("20"))), Before::VoiceState(None));
	let Before::VoiceState(Some(before)) = store.apply(&voice(5, None)) else { panic!() };
	assert_eq!(before.channel_id.get(), 20);

	let saved = store.read(GUILD, |guild| serde_json::to_value(guild).unwrap()).unwrap();
	assert!(["members", "messages", "voice_states"].iter().all(|key| saved.get(key).is_none()));

	// A restart that cannot resume connects before the settings are loaded.
	store.restore(serde_json::from_value(saved).unwrap());
	connect(&store);
	store.set_retention(GUILD, Retention { voice_states: true, ..Retention::default() });
	assert_eq!(store.apply(&voice(5, Some("20"))), Before::VoiceState(None));
}

#[test]
fn messages_expire_and_report_what_they_replaced() {
	let store = store();
	store.set_retention(GUILD, Retention { messages: true, ..Retention::default() });
	let at = |seconds: u64| ((1_800_000_000 + seconds) * 1000 - 1_420_070_400_000) << 22;
	let (old, new) = (at(0), at(60));
	for id in [old, new] {
		store.apply(&Event::MessageCreate(Box::new(serde_json::from_value(message(id, "before")).unwrap())));
	}

	let edit = |id| Event::MessageUpdate(Box::new(serde_json::from_value(message(id, "after")).unwrap()));
	let Before::Message(before) = store.apply(&edit(new)) else { panic!() };
	assert_eq!(&*before.content, "before");
	assert_eq!(store.apply(&edit(1)), Before::Unknown);

	store.sweep_messages(UNIX_EPOCH + Duration::from_secs(1_800_000_001) + Messages::LIFETIME);
	let delete = json!({ "guild_id": "1", "channel_id": "21", "ids": [new.to_string(), old.to_string()] });
	let before = store.apply(&Event::MessageDeleteBulk(serde_json::from_value(delete).unwrap()));
	let Before::Messages(messages) = before else { panic!("{before:?}") };
	assert_eq!(
		messages.iter().map(|(id, message)| (id.get(), &*message.content)).collect::<Vec<_>>(),
		[(new, "after")]
	);
}

#[test]
fn permissions_follow_roles_channels_and_threads() {
	let store = store();
	let thread = channel(30, 11, Some("21"), 0);
	store.apply(&Event::ThreadCreate(Box::new(serde_json::from_value(thread).unwrap())));
	let chat = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::MANAGE_MESSAGES;
	let mut voice = channel(31, 2, None, 0);
	voice["guild_id"] = json!("1");
	voice["permission_overwrites"] = json!([{ "id": "1", "type": 0, "allow": chat, "deny": "0" }]);
	store.apply(&Event::ChannelCreate(Box::new(serde_json::from_value(voice).unwrap())));
	store.read(GUILD, |guild| {
		let (user, admin) = (Id::new(5), [Id::new(10)]);
		assert_eq!(guild.permissions(user, &[]), Permissions::VIEW_CHANNEL);
		assert!(guild.permissions(user, &admin).contains(Permissions::BAN_MEMBERS));
		assert_eq!(guild.permissions(guild.meta.owner_id, &[]), Permissions::all());
		for id in [21, 30] {
			assert_eq!(guild.permissions_in(user, &[], Id::new(id)), Some(Permissions::empty()));
			assert_eq!(guild.permissions_in(user, &admin, Id::new(id)), Some(Permissions::all()));
		}
		assert_eq!(guild.permissions_in(user, &[], Id::new(31)), Some(chat));
		assert_eq!(guild.channels[&Id::new(20)].name, None);
	});
}
