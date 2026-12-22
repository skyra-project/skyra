//! Applies the same random events to the store and to twilight's own cache, and
//! checks that both end up with the same guild.

use std::collections::BTreeMap;

use aether_store::{Channel, Emoji, Member, Retention, Role, Store, VoiceState};
use serde_json::{Value, json};
use twilight_cache_inmemory::{DefaultInMemoryCache, ResourceType};
use twilight_model::{
	gateway::event::Event,
	id::{Id, marker::GuildMarker},
};

const GUILD: u64 = 1;
const ME: u64 = 900;

struct Random(u64);

impl Random {
	fn below(&mut self, limit: u64) -> u64 {
		self.0 ^= self.0 << 13;
		self.0 ^= self.0 >> 7;
		self.0 ^= self.0 << 17;
		self.0 % limit
	}

	fn pick(&mut self, from: &[u64]) -> Option<u64> {
		if from.is_empty() { None } else { Some(from[usize::try_from(self.below(from.len() as u64)).unwrap()]) }
	}

	fn role(&mut self, id: u64) -> Value {
		json!({
			"id": id.to_string(), "name": format!("role {}", self.below(100)), "color": 0,
			"colors": { "primary_color": self.below(0xFF_FFFF), "secondary_color": null, "tertiary_color": null },
			"hoist": self.below(2) == 0, "managed": false, "mentionable": self.below(2) == 0,
			"permissions": self.below(1 << 40).to_string(), "position": self.below(50), "flags": 0,
		})
	}

	fn emoji(&mut self, id: u64) -> Value {
		json!({
			"id": id.to_string(), "name": format!("emoji_{}", self.below(100)), "animated": self.below(2) == 0,
			"available": self.below(2) == 0, "managed": false, "require_colons": true, "roles": [],
		})
	}

	fn channel(&mut self, id: u64, thread_parent: Option<u64>) -> Value {
		let mut channel = json!({
			"id": id.to_string(), "guild_id": GUILD.to_string(), "name": format!("channel-{}", self.below(100)),
			"type": if thread_parent.is_some() { 11 } else { 0 }, "parent_id": thread_parent.map(|id| id.to_string()),
			"rate_limit_per_user": self.below(100),
		});
		if thread_parent.is_some() {
			channel["thread_metadata"] = json!({
				"archived": self.below(4) == 0, "auto_archive_duration": 60, "locked": false,
				"archive_timestamp": "2026-12-22T00:00:00.000000+00:00",
			});
		} else {
			channel["topic"] = json!(format!("topic {}", self.below(100)));
			channel["position"] = json!(self.below(50));
			channel["permission_overwrites"] = json!([
				{ "id": self.below(20).max(1).to_string(), "type": self.below(2), "allow": "1024", "deny": "2048" },
			]);
		}
		channel
	}

	fn member(&mut self, id: u64, roles: &[u64]) -> Value {
		let mut member_roles = (0..self.below(4)).filter_map(|_| self.pick(roles)).collect::<Vec<_>>();
		member_roles.sort_unstable();
		member_roles.dedup();
		json!({
			"guild_id": GUILD.to_string(), "deaf": false, "mute": false, "flags": 0, "pending": false,
			"joined_at": "2026-01-01T00:00:00.000000+00:00",
			"nick": if self.below(2) == 0 { Some(format!("nick {}", self.below(100))) } else { None },
			"roles": member_roles.iter().map(u64::to_string).collect::<Vec<_>>(),
			"user": {
				"id": id.to_string(), "username": format!("user {}", self.below(100)), "discriminator": "0",
				"avatar": null, "bot": false,
			},
		})
	}
}

fn guild() -> Value {
	json!({
		"id": GUILD.to_string(), "name": "guild", "owner_id": "899", "afk_timeout": 60, "features": [], "emojis": [],
		"channels": [], "members": [], "presences": [], "threads": [], "voice_states": [], "stickers": [],
		"default_message_notifications": 0, "explicit_content_filter": 0, "mfa_level": 0, "nsfw_level": 0,
		"preferred_locale": "en-US", "premium_progress_bar_enabled": false, "premium_tier": 0, "large": false,
		"system_channel_flags": 0, "verification_level": 0, "member_count": 0, "unavailable": false,
		"roles": [{
			"id": GUILD.to_string(), "name": "@everyone", "color": 0, "hoist": false, "managed": false,
			"colors": { "primary_color": 0, "secondary_color": null, "tertiary_color": null },
			"mentionable": false, "permissions": "1024", "position": 0, "flags": 0,
		}],
	})
}

fn event(kind: &str, data: Value) -> Event {
	macro_rules! event {
		($($name:literal => $variant:ident $(($boxed:ident))?),* $(,)?) => {
			match kind {
				$($name => Event::$variant(event!(@ $($boxed)? serde_json::from_value(data).unwrap())),)*
				_ => unreachable!("{kind}"),
			}
		};
		(@ boxed $value:expr) => { Box::new($value) };
		(@ $value:expr) => { $value };
	}
	event! {
		"GUILD_CREATE" => GuildCreate(boxed), "GUILD_EMOJIS_UPDATE" => GuildEmojisUpdate,
		"GUILD_ROLE_CREATE" => RoleCreate, "GUILD_ROLE_UPDATE" => RoleUpdate, "GUILD_ROLE_DELETE" => RoleDelete,
		"CHANNEL_CREATE" => ChannelCreate(boxed), "CHANNEL_UPDATE" => ChannelUpdate(boxed),
		"CHANNEL_DELETE" => ChannelDelete(boxed), "THREAD_CREATE" => ThreadCreate(boxed),
		"THREAD_UPDATE" => ThreadUpdate(boxed), "GUILD_MEMBER_ADD" => MemberAdd(boxed),
		"GUILD_MEMBER_UPDATE" => MemberUpdate(boxed), "GUILD_MEMBER_REMOVE" => MemberRemove,
		"VOICE_STATE_UPDATE" => VoiceStateUpdate(boxed),
	}
}

/// Everything compared, in a stable order.
#[derive(Debug, PartialEq)]
struct Snapshot {
	channels: BTreeMap<u64, Channel>,
	emojis: BTreeMap<u64, Emoji>,
	members: BTreeMap<u64, (String, Member)>,
	roles: BTreeMap<u64, Role>,
	voice_states: BTreeMap<u64, VoiceState>,
	member_count: u64,
}

fn ours(store: &Store) -> Snapshot {
	store
		.read(Id::new(GUILD), |guild| {
			let members = guild.members.as_ref().unwrap();
			Snapshot {
				channels: guild.channels.iter().map(|(id, channel)| (id.get(), channel.clone())).collect(),
				emojis: guild.emojis.iter().map(|(id, emoji)| (id.get(), emoji.clone())).collect(),
				members: members
					.iter()
					.map(|(id, member)| (id.get(), (members.username(id).unwrap().to_owned(), member.clone())))
					.collect(),
				roles: guild.roles.iter().map(|(id, role)| (id.get(), role.clone())).collect(),
				voice_states: guild
					.voice_states
					.as_ref()
					.unwrap()
					.iter()
					.map(|(id, state)| (id.get(), state))
					.collect(),
				member_count: guild.meta.member_count,
			}
		})
		.unwrap()
}

/// twilight keeps archived threads, threads of deleted channels and the IDs of
/// deleted roles. The store drops all three on purpose.
fn theirs(cache: &DefaultInMemoryCache) -> Snapshot {
	let guild: Id<GuildMarker> = Id::new(GUILD);
	let all = cache.guild_channels(guild).map(|ids| ids.iter().copied().collect::<Vec<_>>()).unwrap_or_default();
	let roles = cache.guild_roles(guild).unwrap().iter().copied().collect::<Vec<_>>();
	Snapshot {
		channels: all
			.iter()
			.map(|id| cache.channel(*id).unwrap().clone())
			.filter(|channel| channel.thread_metadata.as_ref().is_none_or(|metadata| !metadata.archived))
			.filter(|channel| !channel.kind.is_thread() || all.contains(&channel.parent_id.unwrap()))
			.map(|channel| (channel.id.get(), (&channel).into()))
			.collect(),
		emojis: cache
			.guild_emojis(guild)
			.map(|ids| ids.iter().copied().collect::<Vec<_>>())
			.unwrap_or_default()
			.into_iter()
			.map(|id| {
				let emoji = cache.emoji(id).unwrap();
				let emoji = Emoji {
					id,
					animated: emoji.animated(),
					available: emoji.available(),
					managed: emoji.managed(),
					name: emoji.name().into(),
					require_colons: emoji.require_colons(),
					roles: emoji.roles().into(),
				};
				(id.get(), emoji)
			})
			.collect(),
		members: cache
			.guild_members(guild)
			.map(|ids| ids.iter().copied().collect::<Vec<_>>())
			.unwrap_or_default()
			.into_iter()
			.map(|id| {
				let member = cache.member(guild, id).unwrap();
				let member = Member {
					roles: member.roles().iter().copied().filter(|id| roles.contains(id)).collect(),
					nick: member.nick().map(Into::into),
					joined_at: member.joined_at().map(|at| at.as_secs().try_into().unwrap()),
					timeout_until: None,
				};
				(id.get(), (cache.user(id).unwrap().name.clone(), member))
			})
			.collect(),
		roles: roles.iter().map(|id| (id.get(), cache.role(*id).unwrap().resource().into())).collect(),
		voice_states: cache
			.guild_voice_states(guild)
			.map(|ids| ids.iter().copied().collect::<Vec<_>>())
			.unwrap_or_default()
			.into_iter()
			.map(|id| {
				let state = cache.voice_state(id, guild).unwrap();
				(id.get(), VoiceState { channel_id: state.channel_id(), mute: state.mute() })
			})
			.collect(),
		member_count: cache.guild(guild).unwrap().member_count().unwrap(),
	}
}

fn run(seed: u64, steps: usize) {
	let store = Store::new(Id::new(ME));
	let cache = DefaultInMemoryCache::builder()
		.resource_types(ResourceType::all() - ResourceType::MESSAGE - ResourceType::PRESENCE)
		.build();
	let mut random = Random(seed);
	let (mut roles, mut channels, mut threads, mut members) = (vec![], vec![], vec![], vec![]);
	let mut next_id = 1000;
	let guild_id = GUILD.to_string();

	let apply = |kind: &str, data: Value| {
		let event = event(kind, data);
		store.apply(&event);
		cache.update(&event);
	};
	apply("GUILD_CREATE", guild());
	store.set_retention(
		Id::new(GUILD),
		Retention { members: true, usernames: true, messages: false, voice_states: true },
	);

	for step in 0..steps {
		next_id += 1;
		match random.below(15) {
			0 | 1 => {
				apply("GUILD_ROLE_CREATE", json!({ "guild_id": guild_id, "role": random.role(next_id) }));
				roles.push(next_id);
			}
			2 => {
				let Some(id) = random.pick(&roles) else { continue };
				apply("GUILD_ROLE_UPDATE", json!({ "guild_id": guild_id, "role": random.role(id) }));
			}
			3 => {
				let Some(id) = random.pick(&roles) else { continue };
				apply("GUILD_ROLE_DELETE", json!({ "guild_id": guild_id, "role_id": id.to_string() }));
				roles.retain(|role| *role != id);
			}
			4 => {
				apply("CHANNEL_CREATE", random.channel(next_id, None));
				channels.push(next_id);
			}
			5 => {
				let Some(id) = random.pick(&channels) else { continue };
				apply("CHANNEL_UPDATE", random.channel(id, None));
			}
			6 => {
				let Some(id) = random.pick(&channels) else { continue };
				apply("CHANNEL_DELETE", random.channel(id, None));
				channels.retain(|channel| *channel != id);
				threads.retain(|(_, parent)| *parent != id);
			}
			7 => {
				let Some(parent) = random.pick(&channels) else { continue };
				apply("THREAD_CREATE", random.channel(next_id, Some(parent)));
				threads.push((next_id, parent));
			}
			8 => {
				let index = random.below(threads.len().max(1) as u64);
				let Some((id, parent)) = threads.get(usize::try_from(index).unwrap()).copied() else { continue };
				apply("THREAD_UPDATE", random.channel(id, Some(parent)));
			}
			9 | 10 => {
				apply("GUILD_MEMBER_ADD", random.member(next_id, &roles));
				members.push(next_id);
			}
			11 => {
				let Some(id) = random.pick(&members) else { continue };
				apply("GUILD_MEMBER_UPDATE", random.member(id, &roles));
			}
			12 => {
				let Some(id) = random.pick(&members) else { continue };
				let user = random.member(id, &[])["user"].clone();
				// A user who leaves is disconnected from voice first.
				apply("VOICE_STATE_UPDATE", voice(id, None, false));
				apply("GUILD_MEMBER_REMOVE", json!({ "guild_id": guild_id, "user": user }));
				members.retain(|member| *member != id);
			}
			13 => {
				let emojis = (0..random.below(6)).map(|id| random.emoji(id + 1)).collect::<Vec<_>>();
				apply("GUILD_EMOJIS_UPDATE", json!({ "guild_id": guild_id, "emojis": emojis }));
			}
			_ => {
				let Some(id) = random.pick(&members) else { continue };
				let channel = random.pick(&channels).filter(|_| random.below(3) != 0);
				apply("VOICE_STATE_UPDATE", voice(id, channel, random.below(2) == 0));
			}
		}
		assert_eq!(ours(&store), theirs(&cache), "seed {seed}, step {step}");
	}
}

fn voice(user: u64, channel: Option<u64>, mute: bool) -> Value {
	json!({
		"guild_id": GUILD.to_string(), "user_id": user.to_string(), "channel_id": channel.map(|id| id.to_string()),
		"deaf": false, "mute": mute, "self_deaf": false, "self_mute": false, "self_stream": false,
		"self_video": false, "session_id": "session", "suppress": false, "request_to_speak_timestamp": null,
	})
}

#[test]
fn matches_twilight_cache() {
	for seed in 1..=30 {
		run(seed * 0x9E37_79B9, 400);
	}
}
