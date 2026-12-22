//! Needs `DATABASE_URL` to point at a PostgreSQL 15 server. Each test gets its
//! own database there.

use std::{collections::BTreeSet, sync::Arc};

use aether_db::{
	CaseError, CaseFilter, CaseFlags, CaseKind, Completes, Database, NewCase, Owner, PgPool, SettingsStore,
	StreamEvent, StreamNotification, StreamSubscription, UnfinishedAction, UnfinishedCase,
	settings::{KEYS, Kind, ReactionRole, UniqueRoleSet},
};
use serde_json::{Value, json};
use sqlx::Row;
use time::{Duration, OffsetDateTime};
use twilight_model::id::{Id, marker::GuildMarker};

const GUILD: Id<GuildMarker> = Id::new(254_360_814_063_058_944);

fn case(user: u64, kind: CaseKind) -> NewCase<'static> {
	NewCase {
		guild_id: GUILD,
		user_id: Id::new(user),
		moderator_id: Id::new(9),
		kind,
		created_at: OffsetDateTime::now_utc(),
		undo: false,
		duration: None,
		reason: None,
		ends: None,
		extra_data: None,
		completes: (kind == CaseKind::Ban).then_some(Completes { kinds: &[CaseKind::Ban], role: None }),
	}
}

async fn scheduled(pool: &PgPool) -> Vec<(String, Value)> {
	let rows = sqlx::query(r#"SELECT "task_id", "data" FROM "schedule" ORDER BY "id""#).fetch_all(pool).await.unwrap();
	rows.iter().map(|row| (row.get("task_id"), row.get("data"))).collect()
}

#[sqlx::test]
async fn every_setting_survives_a_round_trip(pool: PgPool) {
	let database = Database::new(pool);
	let store = SettingsStore::new(database.clone(), |_, _| {});
	let mut edit = store.edit(GUILD).await.unwrap();
	for key in KEYS.iter() {
		let entry = match key.kind {
			Kind::Boolean => json!(edit.clone_value(&key.property) != json!(true)),
			Kind::Duration { .. } => json!(90_000),
			Kind::HardAction | Kind::SoftAction => json!(5),
			Kind::Integer { maximum, .. } => json!(maximum),
			Kind::Structured => continue,
			Kind::Language => json!("es-ES"),
			_ => json!("254360814063058944"),
		};
		let is_list = edit.clone_value(&key.property).is_array();
		edit.set(key, if is_list { json!([entry]) } else { entry }).unwrap();
	}
	edit.sticky_roles =
		serde_json::from_value(json!([{ "user": "5", "roles": ["6"], "replaced": [{ "from": "4", "to": "6" }] }]))
			.unwrap();
	edit.reaction_roles = [ReactionRole { channel: Id::new(1), emoji: "s2".into(), message: None, role: Id::new(3) }]
		.into_iter()
		.collect();
	edit.roles_unique_role_sets =
		[UniqueRoleSet { name: "colours".into(), roles: [Id::new(7)].into_iter().collect() }].into_iter().collect();
	let saved = edit.save().await.unwrap();

	let defaults = serde_json::to_value(aether_db::GuildSettings::default()).unwrap();
	let values = serde_json::to_value(&*saved).unwrap();
	for key in KEYS.iter() {
		assert_ne!(values[&key.property], defaults[&key.property], "{} was not changed", key.name);
	}
	assert_eq!(SettingsStore::new(database, |_, _| {}).get(GUILD).await.unwrap(), saved);
}

trait CloneValue {
	fn clone_value(&self, property: &str) -> Value;
}

impl CloneValue for aether_db::GuildSettings {
	fn clone_value(&self, property: &str) -> Value {
		serde_json::to_value(self).unwrap()[property].clone()
	}
}

#[sqlx::test]
async fn a_row_is_created_by_the_first_change_only(pool: PgPool) {
	let store = SettingsStore::new(Database::new(pool.clone()), |_, _| {});
	let rows =
		|| async { sqlx::query_scalar::<_, i64>(r#"SELECT count(*) FROM "guilds""#).fetch_one(&pool).await.unwrap() };
	store.get(GUILD).await.unwrap();
	store.edit(GUILD).await.unwrap().save().await.unwrap();
	let mut dropped = store.edit(GUILD).await.unwrap();
	dropped.events_timeout = true;
	drop(dropped);
	assert_eq!(rows().await, 0);
	assert!(!store.get(GUILD).await.unwrap().events_timeout);

	let mut edit = store.edit(GUILD).await.unwrap();
	edit.events_timeout = true;
	edit.save().await.unwrap();
	assert_eq!(rows().await, 1);
}

#[sqlx::test]
async fn edits_at_the_same_time_do_not_undo_each_other(pool: PgPool) {
	let store = Arc::new(SettingsStore::new(Database::new(pool), |_, _| {}));
	let edits = (1..=20).map(|role| {
		let store = Arc::clone(&store);
		tokio::spawn(async move {
			let mut edit = store.edit(GUILD).await.unwrap();
			edit.roles_public.add(Id::new(role));
			edit.save().await.unwrap();
		})
	});
	for edit in edits.collect::<Vec<_>>() {
		edit.await.unwrap();
	}
	assert_eq!(store.get(GUILD).await.unwrap().roles_public.len(), 20);
}

#[sqlx::test]
async fn a_save_that_nobody_waits_for_still_finishes(pool: PgPool) {
	let store = SettingsStore::new(Database::new(pool.clone()), |_, _| {});
	for role in 1..=50 {
		let mut edit = store.edit(GUILD).await.unwrap();
		edit.roles_public.add(Id::new(role));
		_ = tokio::time::timeout(std::time::Duration::from_micros(role * 40), edit.save()).await;
	}
	// Waits for the last one.
	drop(store.edit(GUILD).await.unwrap());
	let settings = store.get(GUILD).await.unwrap();
	assert_eq!(settings.roles_public.len(), 50);
	assert_eq!(SettingsStore::new(Database::new(pool), |_, _| {}).get(GUILD).await.unwrap(), settings);
}

#[sqlx::test]
async fn changes_of_a_case_at_the_same_time_all_count(pool: PgPool) {
	let database = Database::new(pool.clone());
	for id in 1..=40 {
		database.create_case(case(5, CaseKind::Ban)).await.unwrap();
		let edit = database.edit_case_duration(GUILD, id, Some(Duration::HOUR));
		if id % 2 == 0 {
			_ = tokio::join!(edit, database.close_case(GUILD, id, CaseFlags::COMPLETED));
			assert!(database.case(GUILD, id).await.unwrap().unwrap().flags.contains(CaseFlags::COMPLETED));
		} else {
			_ = tokio::join!(edit, database.delete_case(GUILD, id));
		}
		assert!(scheduled(&pool).await.is_empty());
		// Keeps the number of a deleted case from being used again.
		if id % 2 == 1 {
			sqlx::query(r#"INSERT INTO "moderation" ("case_id", "guild_id", "moderator_id", "type", "metadata") VALUES ($1, $2, '1', 99, 0)"#)
				.bind(id)
				.bind(GUILD.to_string())
				.execute(&pool)
				.await
				.unwrap();
		}
	}
	let unknown = database
		.cases(GUILD, CaseFilter::default(), 100, 0)
		.await
		.unwrap()
		.iter()
		.filter(|case| case.kind.is_none())
		.count();
	assert_eq!(unknown, 20);
}

#[sqlx::test(migrations = false)]
async fn an_untouched_database_is_not_migrated(pool: PgPool) {
	let database = Database::new(pool);
	assert!(!database.is_migrated().await.unwrap());
	database.migrate().await.unwrap();
	assert!(database.is_migrated().await.unwrap());
}

#[test]
fn refused_values_name_the_key_and_the_value() {
	let mut settings = aether_db::GuildSettings::default();
	let mut set = |property: &str, value: Value| {
		let key = KEYS.iter().find(|key| key.property == property).unwrap();
		settings.set(key, value).map_err(|error| error.to_string())
	};
	assert_eq!(set("rolesAdmin", json!(["1", "x"])).unwrap_err(), r#"rolesAdmin: "x" is not a valid value"#);
	assert_eq!(set("rolesInitial", json!(["1"])).unwrap_err(), r#"rolesInitial: ["1"] is not a valid value"#);
	assert_eq!(
		set("noMentionSpamMentionsAllowed", json!(1001)).unwrap_err(),
		"noMentionSpamMentionsAllowed: 1001 is not between 0 and 1000"
	);
	assert_eq!(set("stickyRoles", json!([])).unwrap_err(), "stickyRoles: this setting cannot be changed here");
	set("rolesAdmin", json!(["1", "2", "1"])).unwrap();
	set("selfmodLinksThresholdMaximum", json!(5)).unwrap();
	set("selfmodLinksThresholdMaximum", Value::Null).unwrap();
	assert_eq!(settings.roles_admin.len(), 2);
	assert_eq!(settings.selfmod_links_threshold_maximum, 10);

	let list = |length| json!(vec!["a"; length]);
	let check = |new, current| KEYS[0].check_count(&list(new), &list(current)).map_err(|problem| problem.to_string());
	assert_eq!(check(501, 0).unwrap_err(), "501 entries are more than 500");
	// Those from before there was a maximum may get shorter.
	assert!(check(500, 0).is_ok() && check(599, 600).is_ok() && check(601, 600).is_err());
}

#[test]
fn a_mute_by_automod_needs_a_duration() {
	let mut settings = aether_db::GuildSettings { selfmod_capitals_hard_action: 3, ..Default::default() };
	let mut change = |changes: &[(&str, Value)]| {
		let find = |property: &str| KEYS.iter().find(|key| key.property == property).unwrap();
		let changes = changes.iter().map(|(property, value)| (find(property), value.clone())).collect();
		settings.change(changes).map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>())
	};
	let error = |value: &str| {
		Err(vec![format!(
			"selfmodLinksHardActionDuration: {value} is not between 5000 and 2419200000, and a mute or timeout needs a duration"
		)])
	};
	// The capitals filter already lacks one, which is not what this changes.
	assert_eq!(change(&[("selfmodLinksEnabled", json!(true))]), Ok(()));
	assert_eq!(change(&[("selfmodLinksHardAction", json!(3))]), error("null"));
	let changes =
		|duration| [("selfmodLinksHardActionDuration", json!(duration)), ("selfmodLinksHardAction", json!(6))];
	assert_eq!(change(&changes(2_419_200_001_i64)), error("2419200001"));
	assert_eq!(change(&changes(60_000)), Ok(()));
	assert_eq!(change(&[("selfmodLinksHardActionDuration", Value::Null)]), error("null"));
	assert_eq!(change(&[("selfmodLinksHardAction", json!(5))]), Ok(()));
}

#[sqlx::test]
async fn cases_made_at_the_same_time_get_consecutive_numbers(pool: PgPool) {
	let database = Database::new(pool);
	let created = (1..=30).map(|user| {
		let database = database.clone();
		tokio::spawn(async move { database.create_case(case(user, CaseKind::Kick)).await.unwrap().case.id })
	});
	let mut ids = BTreeSet::new();
	for id in created.collect::<Vec<_>>() {
		ids.insert(id.await.unwrap());
	}
	assert_eq!(ids, (1..=30).collect());
}

#[sqlx::test]
async fn a_case_replaces_the_open_one_and_its_schedule(pool: PgPool) {
	let database = Database::new(pool.clone());
	let day = Some(Duration::DAY);
	let first = database.create_case(NewCase { duration: day, ..case(5, CaseKind::Ban) }).await.unwrap().case;
	assert_eq!(first.flags, CaseFlags::TEMPORARY);
	let task = json!({
		"caseID": 1, "userID": "5", "guildID": "254360814063058944", "type": 0, "duration": 86_400_000, "extraData": null,
	});
	assert_eq!(scheduled(&pool).await, [("moderationEndBan".to_owned(), task)]);
	database.create_case(NewCase { duration: day, ..case(6, CaseKind::Ban) }).await.unwrap();

	let unban = database.create_case(NewCase { undo: true, ..case(5, CaseKind::Ban) }).await.unwrap();
	assert_eq!((unban.case.id, unban.completed), (3, vec![1]));
	assert_eq!(scheduled(&pool).await.len(), 1);
	assert!(database.case(GUILD, 1).await.unwrap().unwrap().flags.contains(CaseFlags::COMPLETED));
	let of_user = CaseFilter { user: Some(Id::new(5)), ..CaseFilter::default() };
	let pending = CaseFilter { is_pending: true, kind: Some(CaseKind::Ban), ..CaseFilter::default() };
	for (filter, ids, counts) in [
		(of_user, &[3, 1][..], &[(Some(CaseKind::Ban), 1), (None, 1)][..]),
		(pending, &[2], &[(Some(CaseKind::Ban), 1)]),
	] {
		let cases = database.cases(GUILD, filter, 10, 0).await.unwrap();
		assert_eq!(cases.iter().map(|case| case.id).collect::<Vec<_>>(), ids);
		assert_eq!(database.count_cases(GUILD, filter).await.unwrap(), counts);
	}

	// A warning does not replace others, so only the one that ends is completed.
	for _ in 0..2 {
		database.create_case(NewCase { duration: day, ..case(5, CaseKind::Warning) }).await.unwrap();
	}
	let lift = NewCase { undo: true, ends: Some(4), ..case(5, CaseKind::Warning) };
	assert_eq!(database.create_case(lift).await.unwrap().completed, [4]);
	assert_eq!(scheduled(&pool).await.len(), 2);
}

#[sqlx::test]
async fn the_schedule_follows_edits_of_the_case(pool: PgPool) {
	let database = Database::new(pool.clone());
	database.create_case(case(5, CaseKind::Ban)).await.unwrap();
	database.create_case(case(5, CaseKind::Kick)).await.unwrap();

	let edited = database.edit_case_duration(GUILD, 1, Some(Duration::HOUR)).await.unwrap();
	assert_eq!(edited.flags, CaseFlags::TEMPORARY);
	let end = edited.expires_at().unwrap();
	assert!(database.due_moderation_tasks(end - Duration::SECOND, 10).await.unwrap().is_empty());
	assert_eq!(database.due_moderation_tasks(end, 10).await.unwrap().len(), 1);

	let past = database.edit_case_duration(GUILD, 1, Some(Duration::MICROSECOND)).await;
	assert!(matches!(past, Err(CaseError::InPast)));
	let kick = database.edit_case_duration(GUILD, 2, Some(Duration::HOUR)).await;
	assert!(matches!(kick, Err(CaseError::DurationNotEditable)));
	assert_eq!(scheduled(&pool).await.len(), 1);

	database.close_case(GUILD, 1, CaseFlags::ARCHIVED).await.unwrap();
	assert!(scheduled(&pool).await.is_empty());
	assert!(matches!(database.edit_case_duration(GUILD, 1, None).await, Err(CaseError::Closed)));
}

#[sqlx::test]
async fn a_long_timeout_is_due_before_discord_ends_it(pool: PgPool) {
	let database = Database::new(pool.clone());
	let long = NewCase { duration: Some(Duration::days(60)), ..case(5, CaseKind::Timeout) };
	let case = database.create_case(long).await.unwrap().case;
	let start = case.created_at.unwrap();
	assert!(database.due_moderation_tasks(start + Duration::days(26), 10).await.unwrap().is_empty());
	assert_eq!(database.due_moderation_tasks(start + Duration::days(27), 10).await.unwrap().len(), 1);
	assert_eq!(case.next_run(start + Duration::days(27)), Some(start + Duration::days(54)));
	assert_eq!(case.next_run(start + Duration::days(54)), case.expires_at());

	// The rows of the TypeScript bot stay with it.
	sqlx::query(r#"UPDATE "schedule" SET "task_id" = 'poststats'"#).execute(&pool).await.unwrap();
	assert!(database.due_moderation_tasks(start + Duration::days(27), 10).await.unwrap().is_empty());
}

#[sqlx::test]
async fn an_action_is_unfinished_until_it_has_a_case(pool: PgPool) {
	let database = Database::new(pool.clone());
	let mut new = case(5, CaseKind::Kick);
	// The database does not keep nanoseconds.
	new.created_at = new.created_at.replace_microsecond(new.created_at.microsecond()).unwrap();
	let data = UnfinishedCase {
		moderator_id: new.moderator_id,
		kind: new.kind as i16,
		undo: false,
		ends: None,
		duration: None,
		reason: None,
		extra_data: None,
	};
	let action = UnfinishedAction { guild_id: GUILD, user_id: new.user_id, created_at: new.created_at, data };
	database.begin_action(&action).await.unwrap();
	assert!(database.interrupted_actions(new.created_at, 10).await.unwrap().is_empty());
	assert_eq!(database.interrupted_actions(new.created_at + Duration::MINUTE, 10).await.unwrap().len(), 1);
	// It could not be looked into, and something else happened since.
	let later = UnfinishedAction { created_at: new.created_at + Duration::HOUR, ..action.clone() };
	database.begin_action(&later).await.unwrap();
	assert_eq!(database.unfinished_actions(GUILD, new.user_id).await.unwrap(), [action.clone(), later.clone()]);
	database.create_case(new).await.unwrap();
	assert_eq!(database.unfinished_actions(GUILD, new.user_id).await.unwrap(), std::slice::from_ref(&later));
	database.forget_action(&later).await.unwrap();
	assert_eq!(database.unfinished_actions(GUILD, new.user_id).await.unwrap(), []);

	// One that cannot be read does not hide the others.
	database.begin_action(&action).await.unwrap();
	sqlx::query(r#"UPDATE "unfinished_action" SET "data" = '{}'"#).execute(&pool).await.unwrap();
	database.begin_action(&UnfinishedAction { user_id: Id::new(6), ..later }).await.unwrap();
	let now = new.created_at + Duration::DAY;
	assert_eq!(database.interrupted_actions(now, 10).await.unwrap().len(), 1);
	assert_eq!(database.unfinished_actions(GUILD, new.user_id).await.unwrap(), []);
}

#[sqlx::test]
async fn the_number_of_a_deleted_case_is_not_used_again(pool: PgPool) {
	let database = Database::new(pool);
	let deleted = database.create_case(case(5, CaseKind::Kick)).await.unwrap().case;
	database.delete_case(GUILD, deleted.id).await.unwrap();
	let other = database.create_case(case(6, CaseKind::Kick)).await.unwrap().case;
	assert_eq!(other.id, deleted.id + 1);

	let image = Some("https://cdn.discordapp.com/evidence.png");
	database.set_case_log(&deleted, Id::new(1), Id::new(2), image).await.unwrap();
	assert_eq!(database.case(GUILD, other.id).await.unwrap().unwrap(), other);
	database.set_case_log(&other, Id::new(1), Id::new(2), image).await.unwrap();
	assert_eq!(database.case(GUILD, other.id).await.unwrap().unwrap().image_url.as_deref(), image);
}

#[sqlx::test]
async fn only_users_who_opt_out_of_dms_have_a_row(pool: PgPool) {
	let database = Database::new(pool.clone());
	let user = Id::new(5);
	database.set_moderation_dm(user, false).await.unwrap();
	assert!(!database.moderation_dm(user).await.unwrap());
	database.set_moderation_dm(user, true).await.unwrap();
	assert!(database.moderation_dm(user).await.unwrap());
	assert_eq!(sqlx::query_scalar::<_, i64>(r#"SELECT count(*) FROM "user""#).fetch_one(&pool).await.unwrap(), 0);
}

#[sqlx::test]
async fn deletes_everything_about_a_removed_guild(pool: PgPool) {
	let database = Database::new(pool.clone());
	let other = Id::new(7);
	let now = OffsetDateTime::now_utc();
	for guild in [GUILD, other] {
		let id = guild.to_string();
		let ban = NewCase { guild_id: guild, duration: Some(Duration::DAY), ..case(5, CaseKind::Ban) };
		database.create_case(ban).await.unwrap();
		for query in [
			r#"INSERT INTO "guilds" ("id") VALUES ($1)"#,
			r#"INSERT INTO "unfinished_action" ("guild_id", "user_id", "created_at", "check_at", "data")
			VALUES ($1, '5', now(), now(), '{}')"#,
			r#"INSERT INTO "schedule" ("task_id", "time", "data")
			VALUES ('moderationEndLockdown', now(), jsonb_build_object('guildId', $1))"#,
		] {
			sqlx::query(query).bind(&id).execute(&pool).await.unwrap();
		}
	}
	let mut stored = database.stored_guilds().await.unwrap();
	stored.sort_unstable();
	assert_eq!(stored, [other, GUILD]);

	let removed = now - Duration::days(31);
	database.record_removals(&[GUILD], removed, true).await.unwrap();
	assert!(!database.delete_guild(GUILD, removed, || true).await.unwrap(), "it is too early");
	assert!(!database.delete_guild(GUILD, now, || false).await.unwrap(), "Skyra came back");
	assert_eq!(database.stored_guilds().await.unwrap().len(), 2);
	assert_eq!(database.removals().await.unwrap().len(), 1);

	assert!(database.delete_guild(GUILD, now, || true).await.unwrap());
	assert_eq!(database.stored_guilds().await.unwrap(), [other]);
	assert_eq!(scheduled(&pool).await.len(), 2);
	assert_eq!(database.removals().await.unwrap(), []);
	assert!(!database.delete_guild(other, now, || true).await.unwrap(), "it was never removed");
}

#[sqlx::test]
async fn keeps_the_streams_that_guilds_need(pool: PgPool) {
	let database = Database::new(pool);
	for (event, id) in [(StreamEvent::Started, "a"), (StreamEvent::Started, "b"), (StreamEvent::Ended, "c")] {
		let subscription = StreamSubscription { streamer: "1234567890".to_owned(), event, id: id.to_owned() };
		database.save_stream_subscription(&subscription).await.unwrap();
	}
	assert_eq!(database.stream_subscriptions().await.unwrap().len(), 2, "one of each");

	let notification = |channel| StreamNotification {
		guild_id: GUILD,
		channel_id: Id::new(channel),
		streamer: "1234567890".to_owned(),
		event: StreamEvent::Started,
		message: Some("hi".to_owned()),
	};
	assert!(database.add_notification(&notification(1)).await.unwrap());
	assert!(!database.add_notification(&notification(1)).await.unwrap(), "it exists");
	assert!(database.add_notification(&notification(2)).await.unwrap());
	assert_eq!(database.guild_notifications(GUILD).await.unwrap(), [notification(1), notification(2)]);
	assert_eq!(database.stream_notifications("1234567890", StreamEvent::Ended).await.unwrap(), []);
	assert_eq!(database.delete_unused_stream_subscriptions().await.unwrap(), ["c"]);

	let event = Some(StreamEvent::Started);
	assert_eq!(database.remove_notifications(GUILD, None, Some("5"), event).await.unwrap(), 0);
	assert_eq!(database.remove_notifications(GUILD, Some(Id::new(1)), Some("1234567890"), event).await.unwrap(), 1);
	assert_eq!(database.delete_unused_stream_subscriptions().await.unwrap(), Vec::<String>::new());
	assert_eq!(database.remove_notifications(GUILD, None, None, None).await.unwrap(), 1);
	assert_eq!(database.delete_unused_stream_subscriptions().await.unwrap(), ["b"]);
}

#[sqlx::test]
async fn knows_whose_data_it_has(pool: PgPool) {
	let database = Database::new(pool);
	assert_eq!(database.owner().await.unwrap(), Owner::Nobody);
	database.create_case(case(5, CaseKind::Warning)).await.unwrap();
	assert_eq!(database.owner().await.unwrap(), Owner::Unknown);
	for id in [Id::new(1), Id::new(2)] {
		database.set_owner(id).await.unwrap();
		assert_eq!(database.owner().await.unwrap(), Owner::Application(id));
	}
}
