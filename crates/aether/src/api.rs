//! The API for the website. Its server is the only one that may call it, and
//! says which user it calls for. It must not be reachable from outside.

use std::{
	collections::{HashMap, HashSet},
	sync::Arc,
	time::{Duration, Instant},
};

use aether_db::settings::{InvalidValue, Key, Kind};
use aether_store::Guild;
use anyhow::Context;
use axum::{
	Extension, Json, Router,
	body::Bytes,
	extract::{DefaultBodyLimit, Path, Request, State, rejection::BytesRejection},
	http::{HeaderMap, HeaderValue, StatusCode, header::RETRY_AFTER},
	middleware::{self, Next},
	response::{IntoResponse, Response},
	routing::{get, post},
};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::{sync::Semaphore, task::JoinSet};
use twilight_model::{
	application::command::CommandType,
	guild::Permissions,
	id::{
		Id,
		marker::{GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::{
	access,
	bot::Bot,
	commands,
	settings::{self, ChangeError, Editor, LANGUAGES},
};

type GuildId = Id<GuildMarker>;
type UserId = Id<UserMarker>;

/// What Discord returns at most for a user.
const MAXIMUM_GUILDS: usize = 200;
/// Every setting at its longest is shorter, even with a few lists from before
/// they had a maximum.
const MAXIMUM_BODY: usize = 512 * 1024;
/// How many members of the list of servers are looked up at once.
const LOOKUPS: usize = 4;

struct Api {
	bot: Arc<Bot>,
	secret: String,
	limits: Limits,
	managers: Managers,
	lookups: Semaphore,
}

type Shared = State<Arc<Api>>;

pub fn router(bot: Arc<Bot>, secret: String) -> Router {
	let api = Arc::new(Api {
		bot,
		secret,
		limits: Limits::default(),
		managers: Managers::default(),
		lookups: Semaphore::new(LOOKUPS),
	});
	let commands = Json(list_commands());
	Router::new()
		.route("/languages", get(Json(LANGUAGES)))
		.route("/guilds/access", post(get_access))
		.route("/guilds/{id}", get(get_guild))
		.route("/guilds/{id}/settings", get(get_settings).patch(change_settings))
		.layer(middleware::from_fn_with_state(Arc::clone(&api), authenticate))
		.route("/commands", get(commands))
		.layer(DefaultBodyLimit::max(MAXIMUM_BODY))
		.with_state(api)
}

enum Error {
	/// What is wrong with each value.
	Invalid(Vec<String>),
	Unauthorized,
	/// The user may not manage the guild.
	Forbidden,
	/// Skyra is not in the guild.
	UnknownGuild,
	/// Somebody changed the settings that the new ones were made from.
	Outdated,
	Limited,
	/// The body is too long, or did not arrive.
	Body(BytesRejection),
	/// Skyra does not know the guild yet.
	Starting,
	Unexpected(anyhow::Error),
}

type Result<T, E = Error> = std::result::Result<T, E>;

impl<E: Into<anyhow::Error>> From<E> for Error {
	fn from(error: E) -> Self {
		Self::Unexpected(error.into())
	}
}

impl IntoResponse for Error {
	fn into_response(self) -> Response {
		let (status, text) = match self {
			Self::Invalid(reasons) => return (StatusCode::BAD_REQUEST, Json(reasons)).into_response(),
			Self::Unauthorized => (StatusCode::UNAUTHORIZED, "the secret is wrong"),
			Self::Forbidden => (StatusCode::FORBIDDEN, "the user cannot manage the server"),
			Self::UnknownGuild => (StatusCode::NOT_FOUND, "Skyra is not in the server"),
			Self::Outdated => (StatusCode::CONFLICT, "the settings changed meanwhile"),
			Self::Limited => (StatusCode::TOO_MANY_REQUESTS, "the user makes too many requests"),
			Self::Body(error) => (error.status(), "the body is too long or incomplete"),
			Self::Starting => (StatusCode::SERVICE_UNAVAILABLE, "Skyra is starting"),
			Self::Unexpected(error) => {
				tracing::error!(error = format!("{error:#}"), "the API failed");
				(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
			}
		};
		let mut response = (status, Json(json!({ "error": text }))).into_response();
		if status == StatusCode::TOO_MANY_REQUESTS {
			response.headers_mut().insert(RETRY_AFTER, HeaderValue::from(Limits::PERIOD.as_secs()));
		}
		response
	}
}

async fn authenticate(State(api): Shared, headers: HeaderMap, mut request: Request, next: Next) -> Result<Response> {
	let header = |name| headers.get(name).map_or(&[][..], HeaderValue::as_bytes);
	if !bool::from(header("x-internal-secret").ct_eq(api.secret.as_bytes())) {
		return Err(Error::Unauthorized);
	}
	let user = str::from_utf8(header("x-user-id")).ok().and_then(|id| id.parse::<UserId>().ok());
	let user = user.ok_or_else(|| Error::Invalid(vec!["x-user-id: this is not the ID of a user".to_owned()]))?;
	if !api.limits.take(user) {
		return Err(Error::Limited);
	}
	request.extensions_mut().insert(user);
	Ok(next.run(request).await)
}

/// How many requests each user made lately.
#[derive(Default)]
struct Limits(Mutex<HashMap<UserId, (Instant, u32)>>);

impl Limits {
	const PERIOD: Duration = Duration::from_secs(5);
	/// A page of the dashboard takes three.
	const MAXIMUM: u32 = 20;

	fn take(&self, user: UserId) -> bool {
		let mut users = self.0.lock();
		if users.len() >= 1000 {
			users.retain(|_, (start, _)| start.elapsed() < Self::PERIOD);
		}
		let (start, count) = users.entry(user).or_insert_with(|| (Instant::now(), 0));
		if start.elapsed() >= Self::PERIOD {
			(*start, *count) = (Instant::now(), 0);
		}
		*count += 1;
		*count <= Self::MAXIMUM
	}
}

/// Who could manage which guild a moment ago, for the list of servers.
#[derive(Default)]
struct Managers(Mutex<HashMap<(GuildId, UserId), (Instant, bool)>>);

impl Managers {
	const LIFETIME: Duration = Duration::from_secs(60);

	fn get(&self, guild: GuildId, user: UserId) -> Option<bool> {
		let known = self.0.lock().get(&(guild, user)).copied();
		known.filter(|(since, _)| since.elapsed() < Self::LIFETIME).map(|(_, is_manager)| is_manager)
	}

	fn set(&self, guild: GuildId, user: UserId, is_manager: bool) {
		let mut known = self.0.lock();
		if known.len() >= 10_000 {
			known.retain(|_, (since, _)| since.elapsed() < Self::LIFETIME);
		}
		known.insert((guild, user), (Instant::now(), is_manager));
	}
}

impl Api {
	/// Whether a user may manage a guild, for the list of servers.
	async fn is_manager(&self, guild: GuildId, user: UserId) -> anyhow::Result<bool> {
		if let Some(is_manager) = self.managers.get(guild, user) {
			return Ok(is_manager);
		}
		let _permit = self.lookups.acquire().await?;
		// Another request may have looked it up meanwhile.
		if let Some(is_manager) = self.managers.get(guild, user) {
			return Ok(is_manager);
		}
		let is_manager = manager_roles(&self.bot, guild, user).await?.is_some();
		self.managers.set(guild, user, is_manager);
		Ok(is_manager)
	}

	/// The roles of a user who may manage the guild.
	async fn authorize(&self, id: &str, user: UserId) -> Result<(GuildId, Vec<Id<RoleMarker>>)> {
		let guild = id.parse().map_err(|_| Error::UnknownGuild)?;
		// The snapshot may still have someone as the owner who no longer is.
		if !self.bot.is_current(guild) {
			return Err(Error::Starting);
		}
		if self.bot.store.read(guild, |_| ()).is_none() {
			return Err(Error::UnknownGuild);
		}
		let roles = manager_roles(&self.bot, guild, user).await?;
		self.managers.set(guild, user, roles.is_some());
		let roles = roles.ok_or(Error::Forbidden)?;
		Ok((guild, roles))
	}
}

/// `None` when the user may not manage the guild.
async fn manager_roles(bot: &Bot, guild: GuildId, user: UserId) -> anyhow::Result<Option<Vec<Id<RoleMarker>>>> {
	// The owner may do everything, whatever their roles are.
	if bot.store.read(guild, |guild| guild.meta.owner_id == user) == Some(true) {
		return Ok(Some(Vec::new()));
	}
	let Some((roles, is_timed_out)) = bot.member_roles(guild, user).await? else { return Ok(None) };
	let settings = bot.settings.get(guild).await?;
	let is_manager = bot.store.read(guild, |guild| {
		// Discord takes their permissions meanwhile, unless they are an administrator.
		(!is_timed_out || guild.permissions(user, &roles).contains(Permissions::ADMINISTRATOR))
			&& access::is_manager(guild, &settings, user, &roles)
	});
	Ok(is_manager.unwrap_or(false).then_some(roles))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessBody {
	guild_ids: Vec<GuildId>,
}

/// Which of the guilds have Skyra, and whether the user may manage them. `null`
/// is that nobody knows it now: she is starting, or Discord does not answer.
async fn get_access(
	State(api): Shared,
	Extension(user): Extension<UserId>,
	body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>> {
	let body = body.map_err(Error::Body)?;
	let body = serde_json::from_slice::<AccessBody>(&body).ok().filter(|body| body.guild_ids.len() <= MAXIMUM_GUILDS);
	let guilds = body.ok_or_else(|| Error::Invalid(vec![format!("guildIds: up to {MAXIMUM_GUILDS} IDs")]))?.guild_ids;

	let mut access = JoinSet::new();
	for guild in guilds.into_iter().collect::<HashSet<_>>() {
		if api.bot.is_missing(guild) {
			continue;
		}
		let api = Arc::clone(&api);
		access.spawn(async move {
			let can_manage = if api.bot.is_current(guild) {
				// The other servers still work.
				api.is_manager(guild, user)
					.await
					.inspect_err(|error| {
						tracing::warn!(%guild, error = format!("{error:#}"), "could not look up who manages a server");
					})
					.ok()
			} else {
				None
			};
			json!({ "id": guild, "canManage": can_manage })
		});
	}
	Ok(Json(access.join_all().await.into()))
}

async fn get_guild(
	State(api): Shared,
	Extension(user): Extension<UserId>,
	Path(id): Path<String>,
) -> Result<Json<Value>> {
	let (guild, roles) = api.authorize(&id, user).await?;
	let editor = Editor { user, roles: &roles };
	api.bot.store.read(guild, |guild| describe(guild, editor)).map(Json).ok_or(Error::UnknownGuild)
}

/// What the dashboard needs to show the settings.
fn describe(guild: &Guild, editor: Editor<'_>) -> Value {
	let channels = guild.channels.iter().filter(|(_, channel)| !channel.kind.is_thread()).map(|(id, channel)| {
		json!({
			"id": id,
			"name": channel.name,
			"type": channel.kind,
			"parentId": channel.parent_id,
			"rawPosition": channel.position,
		})
	});
	let roles = guild.roles.iter().map(|(id, role)| {
		json!({
			"id": id,
			"name": role.name,
			"color": role.color,
			"rawPosition": role.position,
			"managed": role.managed,
			// Whether this user can make Skyra give it.
			"assignable": settings::refuse_role(guild, editor, *id, role).is_none(),
		})
	});
	let emojis =
		guild.emojis.values().map(|emoji| json!({ "id": emoji.id, "name": emoji.name, "animated": emoji.animated }));
	json!({
		"id": guild.id,
		"name": guild.meta.name,
		"icon": guild.meta.icon,
		"channels": channels.collect::<Vec<_>>(),
		"roles": roles.collect::<Vec<_>>(),
		"emojis": emojis.collect::<Vec<_>>(),
	})
}

async fn get_settings(
	State(api): Shared,
	Extension(user): Extension<UserId>,
	Path(id): Path<String>,
) -> Result<Json<Value>> {
	let (guild, _) = api.authorize(&id, user).await?;
	Ok(Json(changeable(guild, &*api.bot.settings.get(guild).await?)))
}

/// The settings without those that have their own commands, such as the roles
/// that Skyra remembers for each member.
fn changeable(guild: GuildId, settings: &aether_db::GuildSettings) -> Value {
	let mut settings = settings::json(settings);
	let object = settings.as_object_mut().expect("settings are an object");
	object.retain(|property, _| Key::by_property(property).is_some_and(|key| key.kind != Kind::Structured));
	object.insert("id".to_owned(), json!(guild));
	settings
}

#[derive(Deserialize)]
struct ChangeBody {
	guild_id: GuildId,
	data: Vec<(String, Value)>,
	/// The values that some of the changes were made from, such as the lists that
	/// something was added to. Nothing changes if one is no longer the saved one.
	#[serde(default)]
	previous: HashMap<String, Value>,
}

/// Changes several settings, where `null` resets one.
async fn change_settings(
	State(api): Shared,
	Extension(user): Extension<UserId>,
	Path(id): Path<String>,
	body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>> {
	let body = body.map_err(Error::Body)?;
	let (guild, roles) = api.authorize(&id, user).await?;
	let body = serde_json::from_slice::<ChangeBody>(&body).ok().filter(|body| body.guild_id == guild);
	let ChangeBody { data, previous, .. } =
		body.ok_or_else(|| Error::Invalid(vec!["the body is not valid".to_owned()]))?;
	let keys = data.into_iter().map(|(property, value)| match Key::by_property(&property) {
		Some(key) => Ok((key, value)),
		None => Err(format!("{property}: This setting does not exist")),
	});
	let (changes, unknown): (Vec<_>, Vec<_>) = keys.partition(Result::is_ok);
	if !unknown.is_empty() {
		return Err(Error::Invalid(unknown.into_iter().filter_map(Result::err).collect()));
	}
	let changes = changes.into_iter().filter_map(Result::ok).collect::<Vec<_>>();
	let mut seen = HashSet::new();
	if let Some((key, _)) = changes.iter().find(|(key, _)| !seen.insert(&key.property)) {
		return Err(Error::Invalid(vec![format!("{}: This setting is there twice", key.property)]));
	}

	let edit = api.bot.settings.edit(guild).await?;
	let current = changeable(guild, &edit);
	if previous.iter().any(|(property, value)| current.get(property) != Some(value)) {
		return Err(Error::Outdated);
	}
	let editor = Editor { user, roles: &roles };
	match api.bot.change_settings(guild, edit, editor, changes).await {
		Ok(settings) => Ok(Json(changeable(guild, &settings))),
		Err(ChangeError::Invalid(errors)) => Err(Error::Invalid(errors.iter().map(InvalidValue::to_string).collect())),
		Err(ChangeError::UnknownGuild) => Err(Error::UnknownGuild),
		Err(ChangeError::Database(error)) => Err(error).context("could not save the settings").map_err(Error::from),
	}
}

/// The commands for the website's list, which everybody can see.
fn list_commands() -> Value {
	// The entries of a user's menu have no description.
	let commands = commands::definitions().into_iter().filter(|(_, command)| command.kind == CommandType::ChatInput);
	let commands = commands.map(|(category, command)| {
		let command = serde_json::to_value(command).expect("commands are JSON");
		json!({
			"category": category,
			"name": command["name"],
			"description": command["description"],
			"extendedHelp": {},
			"slashName": command["name"],
			"slashOptions": list_options(&command["options"]),
			"slashPermissions": command["default_member_permissions"],
			"permissionLevel": 0,
		})
	});
	commands.collect()
}

fn list_options(options: &Value) -> Value {
	let options = options.as_array().into_iter().flatten().map(|option| {
		let choices = option["choices"].as_array();
		json!({
			"type": option["type"],
			"name": option["name"],
			"description": option["description"],
			"required": option["required"].as_bool().unwrap_or(false),
			"choices": choices.map(|choices| choices.iter().map(|choice| &choice["name"]).collect::<Vec<_>>()),
			"options": list_options(&option["options"]),
		})
	});
	options.collect()
}
