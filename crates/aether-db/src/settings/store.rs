use std::{
	collections::HashMap,
	ops::{Deref, DerefMut},
	sync::{Arc, LazyLock},
};

use parking_lot::{Mutex, RwLock};
use sqlx::{AssertSqlSafe, Postgres, QueryBuilder};
use tokio::sync::OwnedMutexGuard;
use twilight_model::id::{Id, marker::GuildMarker};

use super::table::{COLUMNS, Change, GuildSettings};
use crate::{Database, Result, ids};

type GuildId = Id<GuildMarker>;

type OnChange = Arc<dyn Fn(GuildId, &GuildSettings) + Send + Sync>;

static DEFAULTS: LazyLock<Arc<GuildSettings>> = LazyLock::new(Arc::default);

/// The settings of the guilds Skyra is in. Only one process may write a guild's
/// settings, as the cache does not see changes made elsewhere.
pub struct SettingsStore {
	database: Database,
	cache: Arc<RwLock<HashMap<GuildId, Arc<GuildSettings>>>>,
	/// Edits of the same guild wait for each other.
	locks: Mutex<HashMap<GuildId, Arc<tokio::sync::Mutex<()>>>>,
	on_change: OnChange,
}

impl SettingsStore {
	/// `on_change` runs for every [`refresh`](Self::refresh) and every change,
	/// in order for each guild. It must not wait for anything.
	pub fn new(database: Database, on_change: impl Fn(GuildId, &GuildSettings) + Send + Sync + 'static) -> Self {
		Self { database, cache: Arc::default(), locks: Mutex::default(), on_change: Arc::new(on_change) }
	}

	/// Loads a guild's settings and tells `on_change` about them.
	pub async fn refresh(&self, guild: GuildId) -> Result<()> {
		let _lock = self.lock(guild).await;
		let settings = self.load(guild).await?;
		(self.on_change)(guild, &settings);
		Ok(())
	}

	/// A guild without a row has the defaults, and gets a row when it changes
	/// one.
	pub async fn get(&self, guild: GuildId) -> Result<Arc<GuildSettings>> {
		if let Some(settings) = self.cached(guild) {
			return Ok(settings);
		}
		let _lock = self.lock(guild).await;
		self.load(guild).await
	}

	pub fn cached(&self, guild: GuildId) -> Option<Arc<GuildSettings>> {
		self.cache.read().get(&guild).cloned()
	}

	/// Starts an edit. Change the fields, then call [`Edit::save`]. Dropping it
	/// discards the changes.
	pub async fn edit(&self, guild: GuildId) -> Result<Edit<'_>> {
		let lock = self.lock(guild).await;
		let previous = self.load(guild).await?;
		Ok(Edit { store: self, guild, settings: (*previous).clone(), previous, _lock: lock })
	}

	/// Forgets a guild Skyra left. Its row stays.
	pub fn evict(&self, guild: GuildId) {
		self.cache.write().remove(&guild);
		// A lock that is held stays, so the edit in progress still counts.
		self.locks.lock().retain(|id, lock| *id != guild || Arc::strong_count(lock) > 1);
	}

	async fn lock(&self, guild: GuildId) -> OwnedMutexGuard<()> {
		let lock = Arc::clone(self.locks.lock().entry(guild).or_default());
		lock.lock_owned().await
	}

	/// The caller holds the guild's lock.
	async fn load(&self, guild: GuildId) -> Result<Arc<GuildSettings>> {
		if let Some(settings) = self.cached(guild) {
			return Ok(settings);
		}
		let query = format!(r#"SELECT {COLUMNS} FROM "guilds" WHERE "id" = $1"#);
		let row = sqlx::query(AssertSqlSafe(query)).bind(ids::text(guild)).fetch_optional(&self.database.pool).await?;
		let settings = match row {
			Some(row) => Arc::new(GuildSettings::read(&row)?),
			None => Arc::clone(&DEFAULTS),
		};
		self.cache.write().insert(guild, Arc::clone(&settings));
		Ok(settings)
	}
}

/// An edit of a guild's settings. It holds the guild's lock.
pub struct Edit<'a> {
	store: &'a SettingsStore,
	guild: GuildId,
	settings: GuildSettings,
	previous: Arc<GuildSettings>,
	_lock: OwnedMutexGuard<()>,
}

impl Edit<'_> {
	/// Writes only the columns that changed. A caller that stops waiting does not
	/// stop it, so the cache cannot miss a change.
	pub async fn save(self) -> Result<Arc<GuildSettings>> {
		let changes = self.settings.changes(&self.previous);
		if changes.is_empty() {
			return Ok(self.previous);
		}

		let Self { store, guild, settings, previous: _, _lock: lock } = self;
		let (pool, cache) = (store.database.pool.clone(), Arc::clone(&store.cache));
		let on_change = Arc::clone(&store.on_change);
		let save = async move {
			let _lock = lock;
			if let Err(error) = upsert(guild, &settings, &changes).build().execute(&pool).await {
				// It may be written anyway, so it has to be read again.
				cache.write().remove(&guild);
				return Err(error);
			}
			let settings = Arc::new(settings);
			cache.write().insert(guild, Arc::clone(&settings));
			on_change(guild, &settings);
			Ok(settings)
		};
		tokio::spawn(save).await.expect("saving does not panic")
	}
}

fn upsert(guild: GuildId, settings: &GuildSettings, changes: &[Change]) -> QueryBuilder<Postgres> {
	let mut query = QueryBuilder::<Postgres>::new(r#"INSERT INTO "guilds" ("id""#);
	for (column, _) in changes {
		query.push(", \"").push(column).push('"');
	}
	query.push(") VALUES (").push_bind(ids::text(guild));
	for (_, bind) in changes {
		query.push(", ");
		bind(settings, &mut query);
	}
	query.push(r#") ON CONFLICT ("id") DO UPDATE SET "#);
	for (index, (column, _)) in changes.iter().enumerate() {
		query.push(if index == 0 { "\"" } else { ", \"" });
		query.push(column).push("\" = EXCLUDED.\"").push(column).push('"');
	}
	query
}

impl Deref for Edit<'_> {
	type Target = GuildSettings;

	fn deref(&self) -> &GuildSettings {
		&self.settings
	}
}

impl DerefMut for Edit<'_> {
	fn deref_mut(&mut self) -> &mut GuildSettings {
		&mut self.settings
	}
}
