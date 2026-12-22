//! Posts when streams on Twitch start and end. Twitch tells Skyra through a
//! webhook, see <https://dev.twitch.tv/docs/eventsub/>.

use std::{
	collections::{HashMap, HashSet},
	fmt::Display,
	sync::{Arc, LazyLock},
	time::Duration as StdDuration,
};

use aether_db::{StreamEvent, StreamNotification, StreamSubscription};
use anyhow::{Context, anyhow, bail};
use aws_lc_rs::hmac;
use axum::{
	Router,
	body::Bytes,
	extract::{DefaultBodyLimit, State},
	http::{HeaderMap, StatusCode},
	routing::post,
};
use parking_lot::Mutex;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use reqwest::Method;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
	sync::{Mutex as AsyncMutex, Notify},
	time::{Instant, sleep, sleep_until, timeout},
};
use twilight_model::{
	channel::message::{AllowedMentions, MentionType},
	id::{
		Id,
		marker::{ChannelMarker, RoleMarker, UserMarker},
	},
};

use crate::{bot::Bot, moderation::error_code, render::twitch as render};

/// How often to compare what Twitch knows with the database.
const SYNC: StdDuration = StdDuration::from_secs(24 * 60 * 60);
/// How long to wait before the next try when that fails.
const RETRY: StdDuration = StdDuration::from_secs(10 * 60);
/// How old a message can be. Twitch recommends this, against someone who sends
/// a copy later.
const MAXIMUM_AGE: Duration = Duration::minutes(10);
/// A stream that starts again so soon after the last post had a bad connection.
const QUIET: StdDuration = StdDuration::from_secs(10 * 60);
/// How often to ask for a stream that just started, and how long to wait.
const LOOKUPS: usize = 4;
const LOOKUP_WAIT: StdDuration = StdDuration::from_secs(15);
/// How many users Twitch returns at once.
const MAXIMUM_USERS: usize = 100;
const MAXIMUM_BODY: usize = 64 * 1024;

pub struct TwitchConfig {
	pub client_id: String,
	pub client_secret: String,
	/// What Twitch signs its messages with.
	pub event_secret: String,
	/// The public address that Twitch sends them to.
	pub callback: String,
	/// A plain HTTP server that stands in for Twitch, for tests.
	pub proxy: Option<String>,
}

/// Where, about whom, and what.
type Channel = (Id<ChannelMarker>, String);

/// The posts about a streamer in a channel.
#[derive(Debug, Default)]
struct Posts {
	started_at: Option<Instant>,
	ended_at: Option<Instant>,
	last: Option<StreamEvent>,
}

impl Posts {
	fn at(&mut self, event: StreamEvent) -> &mut Option<Instant> {
		match event {
			StreamEvent::Started => &mut self.started_at,
			StreamEvent::Ended => &mut self.ended_at,
		}
	}
}

/// Whether to post about an event.
enum Turn {
	Now,
	/// There was such a post, but the latest one says the opposite.
	At(Instant),
	Never,
}

pub struct Twitch {
	config: TwitchConfig,
	web: reqwest::Client,
	token: AsyncMutex<Option<(String, Instant)>>,
	/// One change at a time, as Twitch and the database have to agree.
	changes: AsyncMutex<()>,
	/// Asks for a comparison before it is time.
	outdated: Notify,
	/// The messages that arrived lately. Twitch may send one twice.
	seen: Mutex<HashMap<String, Instant>>,
	/// The posts of the last minutes.
	posted: Mutex<HashMap<Channel, Posts>>,
	/// The latest event of each streamer, and when it arrived.
	latest: Mutex<HashMap<String, (Instant, StreamEvent)>>,
	/// When a message with another signature was last logged.
	refused_at: Mutex<Option<Instant>>,
}

#[derive(Debug, thiserror::Error)]
pub enum TwitchError {
	#[error("Twitch answered with the status {0}")]
	Status(u16),
	#[error(transparent)]
	Other(#[from] anyhow::Error),
}

impl From<reqwest::Error> for TwitchError {
	fn from(error: reqwest::Error) -> Self {
		// The address of a token request has the secret.
		Self::Other(error.without_url().into())
	}
}

#[derive(Deserialize)]
struct Data<T> {
	data: Vec<T>,
	#[serde(default)]
	pagination: Pagination,
}

#[derive(Default, Deserialize)]
struct Pagination {
	cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Streamer {
	pub id: String,
	pub display_name: String,
}

#[derive(Debug, Deserialize)]
pub struct Stream {
	pub title: String,
	pub game_name: String,
}

#[derive(Deserialize)]
struct Listed {
	id: String,
	status: String,
	#[serde(rename = "type")]
	kind: String,
	condition: Value,
	transport: Value,
}

impl Listed {
	fn works(&self) -> bool {
		matches!(&*self.status, "enabled" | "webhook_callback_verification_pending")
	}

	/// `None` for something that Skyra did not ask for.
	fn subscription(&self) -> Option<StreamSubscription> {
		let streamer = self.condition.get("broadcaster_user_id")?.as_str()?.to_owned();
		Some(StreamSubscription { streamer, event: StreamEvent::from_name(&self.kind)?, id: self.id.clone() })
	}
}

/// What Twitch sends to the webhook.
#[derive(Deserialize)]
struct Message {
	challenge: Option<String>,
	subscription: MessageSubscription,
	event: Option<MessageEvent>,
}

#[derive(Deserialize)]
struct MessageSubscription {
	#[serde(rename = "type")]
	kind: String,
	status: String,
}

#[derive(Deserialize)]
struct MessageEvent {
	broadcaster_user_id: String,
	broadcaster_user_login: String,
	broadcaster_user_name: String,
}

impl Twitch {
	pub fn new(config: TwitchConfig, web: reqwest::Client) -> Self {
		Self {
			config,
			web,
			token: AsyncMutex::default(),
			changes: AsyncMutex::default(),
			outdated: Notify::new(),
			seen: Mutex::default(),
			posted: Mutex::default(),
			latest: Mutex::default(),
			refused_at: Mutex::default(),
		}
	}

	/// Takes the turn to post, so that a stream that keeps dropping does not
	/// flood a channel.
	fn take_turn(&self, channel: Channel, event: StreamEvent) -> Turn {
		let mut posted = self.posted.lock();
		posted.retain(|_, posts| posts.started_at.into_iter().chain(posts.ended_at).any(|at| at.elapsed() < 2 * QUIET));
		let posts = posted.entry(channel).or_default();
		match *posts.at(event) {
			Some(at) if at.elapsed() < QUIET => {
				if posts.last == Some(event) {
					Turn::Never
				} else {
					Turn::At(at + QUIET)
				}
			}
			_ => {
				*posts.at(event) = Some(Instant::now());
				posts.last = Some(event);
				Turn::Now
			}
		}
	}

	fn is_latest(&self, streamer: &MessageEvent, arrived_at: Instant) -> bool {
		self.latest.lock().get(&streamer.broadcaster_user_id).is_some_and(|(at, _)| *at == arrived_at)
	}

	/// Whether nothing else happened since, or the same again.
	fn is_current(&self, streamer: &MessageEvent, event: StreamEvent) -> bool {
		self.latest.lock().get(&streamer.broadcaster_user_id).is_none_or(|(_, latest)| *latest == event)
	}

	/// Takes the turn again for a post that was prepared for a while. Another
	/// event may have had one since.
	fn renew_turn(&self, channel: Channel, event: StreamEvent) {
		let mut posted = self.posted.lock();
		let posts = posted.entry(channel).or_default();
		*posts.at(event) = Some(Instant::now());
		posts.last = Some(event);
	}

	/// Says that Twitch signs with something else, but not each time, as anyone
	/// can send something here.
	fn log_refusal(&self) {
		let mut refused_at = self.refused_at.lock();
		if refused_at.is_none_or(|at| at.elapsed() > StdDuration::from_secs(3600)) {
			*refused_at = Some(Instant::now());
			tracing::warn!(
				"refused a message that is not signed with TWITCH_EVENT_SUB_SECRET or is old. If streams are missing, \
				it is not the secret that Twitch has for the callback"
			);
		}
	}

	/// Gives the turn back when nothing was posted.
	fn return_turn(&self, channel: &Channel, event: StreamEvent) {
		if let Some(posts) = self.posted.lock().get_mut(channel) {
			*posts.at(event) = None;
			if posts.last == Some(event) {
				let opposite = event.opposite();
				posts.last = posts.at(opposite).map(|_| opposite);
			}
		}
	}

	async fn token(&self) -> Result<String, TwitchError> {
		#[derive(Deserialize)]
		struct Token {
			access_token: String,
			expires_in: u64,
		}

		let mut token = self.token.lock().await;
		if let Some((token, expires_at)) = &*token
			&& Instant::now() < *expires_at
		{
			return Ok(token.clone());
		}
		let base = self.config.proxy.as_deref().unwrap_or("https://id.twitch.tv");
		let TwitchConfig { client_id, client_secret, .. } = &self.config;
		let body = format!(
			"grant_type=client_credentials&client_id={}&client_secret={}",
			encode(client_id),
			encode(client_secret)
		);
		let request = self.web.post(format!("{base}/oauth2/token")).body(body);
		let response = request.header("content-type", "application/x-www-form-urlencoded").send().await?;
		if !response.status().is_success() {
			return Err(TwitchError::Status(response.status().as_u16()));
		}
		let new = read::<Token>(&response.bytes().await?)?;
		let lasts = StdDuration::from_secs(new.expires_in.saturating_sub(60));
		*token = Some((new.access_token.clone(), Instant::now() + lasts));
		Ok(new.access_token)
	}

	async fn request(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Bytes, TwitchError> {
		let base = self.config.proxy.as_deref().unwrap_or("https://api.twitch.tv");
		let mut is_retry = false;
		loop {
			let token = self.token().await?;
			let request = self.web.request(method.clone(), format!("{base}/helix/{path}"));
			let request = request.header("client-id", &self.config.client_id).bearer_auth(token);
			let request = match body {
				Some(body) => request.header("content-type", "application/json").body(body.to_string()),
				None => request,
			};
			let response = request.send().await?;
			match response.status().as_u16() {
				// Twitch can revoke a token early.
				401 if !is_retry => {
					*self.token.lock().await = None;
					is_retry = true;
				}
				status if !response.status().is_success() => return Err(TwitchError::Status(status)),
				_ => return Ok(response.bytes().await?),
			}
		}
	}

	async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Data<T>, TwitchError> {
		Ok(read(&self.request(Method::GET, path, None).await?)?)
	}

	/// Finds a streamer by the name in the address of their channel.
	pub async fn streamer(&self, login: &str) -> Result<Option<Streamer>, TwitchError> {
		Ok(self.get(&format!("users?login={}", encode(login))).await?.data.pop())
	}

	/// By their ID. Those who deleted their account are missing.
	pub async fn streamers(&self, ids: &HashSet<&str>) -> Result<HashMap<String, Streamer>, TwitchError> {
		let mut streamers = HashMap::new();
		let ids = ids.iter().map(|id| format!("id={}", encode(id))).collect::<Vec<_>>();
		for ids in ids.chunks(MAXIMUM_USERS) {
			let users = self.get::<Streamer>(&format!("users?{}", ids.join("&"))).await?.data;
			streamers.extend(users.into_iter().map(|user| (user.id.clone(), user)));
		}
		Ok(streamers)
	}

	async fn stream(&self, streamer: &str) -> Result<Option<Stream>, TwitchError> {
		Ok(self.get(&format!("streams?user_id={}", encode(streamer))).await?.data.pop())
	}

	/// What Twitch sends to this process. Others may use the same credentials with
	/// another address.
	async fn listed(&self) -> Result<Vec<Listed>, TwitchError> {
		let mut listed = Vec::new();
		let mut path = "eventsub/subscriptions".to_owned();
		loop {
			let page = self.get::<Listed>(&path).await?;
			let is_ours = |listed: &Listed| listed.transport.get("callback") == Some(&json!(self.config.callback));
			listed.extend(page.data.into_iter().filter(is_ours));
			match page.pagination.cursor.filter(|cursor| !cursor.is_empty()) {
				Some(cursor) => path = format!("eventsub/subscriptions?after={}", encode(cursor)),
				None => return Ok(listed),
			}
		}
	}

	/// Asks Twitch to tell about something, and returns the ID.
	async fn subscribe(&self, streamer: &str, event: StreamEvent) -> Result<String, TwitchError> {
		let TwitchConfig { callback, event_secret, .. } = &self.config;
		let body = json!({
			"type": event.name(),
			"version": "1",
			"condition": { "broadcaster_user_id": streamer },
			"transport": { "method": "webhook", "callback": callback, "secret": event_secret },
		});
		match self.request(Method::POST, "eventsub/subscriptions", Some(&body)).await {
			Ok(response) => {
				let created = read::<Data<Listed>>(&response)?.data.pop();
				Ok(created.context("Twitch did not return the subscription")?.id)
			}
			// There is one already.
			Err(TwitchError::Status(409)) => {
				let listed = self.listed().await?;
				let subscription = listed.iter().filter(|listed| listed.works()).find_map(|listed| {
					listed.subscription().filter(|listed| listed.streamer == streamer && listed.event == event)
				});
				Ok(subscription.context("Twitch did not list the subscription that exists")?.id)
			}
			Err(error) => Err(error),
		}
	}

	async fn unsubscribe(&self, id: &str) -> Result<(), TwitchError> {
		match self.request(Method::DELETE, &format!("eventsub/subscriptions?id={}", encode(id)), None).await {
			Ok(_) | Err(TwitchError::Status(404)) => Ok(()),
			Err(error) => Err(error),
		}
	}

	/// Whether Twitch sent this, and not long ago.
	fn is_authentic(&self, id: &str, sent_at: &str, signature: &str, body: &[u8]) -> bool {
		let Some(signature) = signature.strip_prefix("sha256=").and_then(read_hex) else { return false };
		let key = hmac::Key::new(hmac::HMAC_SHA256, self.config.event_secret.as_bytes());
		let message = [id.as_bytes(), sent_at.as_bytes(), body].concat();
		let sent_at = OffsetDateTime::parse(sent_at, &Rfc3339);
		hmac::verify(&key, &message, &signature).is_ok()
			&& sent_at.is_ok_and(|sent_at| (OffsetDateTime::now_utc() - sent_at).abs() <= MAXIMUM_AGE)
	}
}

/// Whether it was not there during the last minutes. It is from now on.
fn is_new<K: Eq + std::hash::Hash>(recent: &Mutex<HashMap<K, Instant>>, key: K, period: StdDuration) -> bool {
	let mut recent = recent.lock();
	recent.retain(|_, at| at.elapsed() < period);
	let is_new = !recent.contains_key(&key);
	recent.entry(key).or_insert_with(Instant::now);
	is_new
}

fn encode(text: impl Display) -> String {
	utf8_percent_encode(&text.to_string(), NON_ALPHANUMERIC).to_string()
}

fn read<T: DeserializeOwned>(bytes: &[u8]) -> anyhow::Result<T> {
	serde_json::from_slice(bytes).context("Twitch's answer could not be read")
}

fn read_hex(text: &str) -> Option<Vec<u8>> {
	let digits = text.chars().map(|c| c.to_digit(16)).collect::<Option<Vec<_>>>()?;
	digits.len().is_multiple_of(2).then(|| digits.chunks(2).map(|pair| (pair[0] * 16 + pair[1]) as u8).collect())
}

/// Who a text mentions.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Mentions {
	pub users: Vec<Id<UserMarker>>,
	pub roles: Vec<Id<RoleMarker>>,
	pub everyone: bool,
}

impl Mentions {
	pub fn of(text: &str) -> Self {
		static MENTION: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(r"<@(&?)!?(\d{1,20})>|@(?:everyone|here)").expect("it is valid"));
		let mut mentions = Self::default();
		for mention in MENTION.captures_iter(text) {
			match (mention.get(1).map(|sign| sign.as_str()), mention.get(2).map(|id| id.as_str())) {
				(Some("&"), Some(id)) => mentions.roles.extend(id.parse::<Id<RoleMarker>>()),
				(_, Some(id)) => mentions.users.extend(id.parse::<Id<UserMarker>>()),
				_ => mentions.everyone = true,
			}
		}
		// Discord refuses repeated ones.
		mentions.users.sort_unstable();
		mentions.users.dedup();
		mentions.roles.sort_unstable();
		mentions.roles.dedup();
		mentions
	}
}

impl From<Mentions> for AllowedMentions {
	fn from(mentions: Mentions) -> Self {
		let Mentions { users, roles, everyone } = mentions;
		let parse = if everyone { vec![MentionType::Everyone] } else { vec![] };
		Self { parse, replied_user: false, roles, users }
	}
}

/// Runs until it is dropped.
pub async fn run(bot: Arc<Bot>) {
	let Some(twitch) = &bot.twitch else { return std::future::pending().await };
	loop {
		let wait = match bot.sync_streams(twitch).await {
			Ok(()) => SYNC,
			Err(error) => {
				tracing::error!(error = format!("{error:#}"), "could not compare the streams with Twitch");
				RETRY
			}
		};
		if timeout(wait, twitch.outdated.notified()).await.is_ok() {
			// Twitch often tells about many at once.
			sleep(StdDuration::from_secs(60)).await;
		}
	}
}

/// Where Twitch sends its messages. It has to be reachable from outside.
pub fn router(bot: Arc<Bot>) -> Router {
	// The proxy in front of it may change the path.
	Router::new().fallback(post(receive)).layer(DefaultBodyLimit::max(MAXIMUM_BODY)).with_state(bot)
}

async fn receive(State(bot): State<Arc<Bot>>, headers: HeaderMap, body: Bytes) -> (StatusCode, String) {
	let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default();
	let id = header("twitch-eventsub-message-id");
	let sent_at = header("twitch-eventsub-message-timestamp");
	let signature = header("twitch-eventsub-message-signature");
	let Some(twitch) = bot.twitch.as_ref().filter(|twitch| twitch.is_authentic(id, sent_at, signature, &body)) else {
		if let Some(twitch) = bot.twitch.as_ref().filter(|_| !signature.is_empty()) {
			twitch.log_refusal();
		}
		return (StatusCode::FORBIDDEN, String::new());
	};
	let Ok(message) = serde_json::from_slice::<Message>(&body) else {
		tracing::warn!("could not read a message of Twitch");
		return (StatusCode::BAD_REQUEST, String::new());
	};
	match header("twitch-eventsub-message-type") {
		"webhook_callback_verification" => return (StatusCode::OK, message.challenge.unwrap_or_default()),
		"revocation" => {
			tracing::info!(reason = message.subscription.status, "Twitch no longer tells about a stream");
			twitch.outdated.notify_one();
		}
		"notification" => {
			// The timestamp of an older one is refused, but the clocks may differ.
			let is_new = is_new(&twitch.seen, id.to_owned(), StdDuration::from_secs(25 * 60));
			let event = StreamEvent::from_name(&message.subscription.kind);
			if let (true, Some(event), Some(streamer)) = (is_new, event, message.event) {
				let arrived_at = Instant::now();
				let mut latest = twitch.latest.lock();
				latest.retain(|_, (at, _)| at.elapsed() < 2 * QUIET);
				latest.insert(streamer.broadcaster_user_id.clone(), (arrived_at, event));
				drop(latest);
				let bot = Arc::clone(&bot);
				tokio::spawn(async move { bot.stream_changed(event, streamer, arrived_at).await });
			}
		}
		_ => {}
	}
	(StatusCode::NO_CONTENT, String::new())
}

impl Bot {
	/// Posts about an event, and again later where it could not yet, unless the
	/// stream changed since.
	async fn stream_changed(self: Arc<Self>, event: StreamEvent, streamer: MessageEvent, arrived_at: Instant) {
		let Some(twitch) = &self.twitch else { return };
		let time = OffsetDateTime::now_utc();
		let streamer = Arc::new(streamer);
		loop {
			let (bot, streamer_of_post) = (Arc::clone(&self), Arc::clone(&streamer));
			// A stopping process waits for a post, but not for the next one.
			let post = self.tasks.spawn(async move { bot.announce_stream(event, &streamer_of_post, time).await });
			match post.await {
				Ok(Ok(Some(next))) => sleep_until(next).await,
				Ok(Ok(None)) => return,
				Ok(Err(error)) => {
					tracing::error!(error = format!("{error:#}"), "could not post about a stream");
					return;
				}
				Err(_) => return,
			}
			if !twitch.is_latest(&streamer, arrived_at) || self.tasks.is_closed() {
				return;
			}
		}
	}

	/// Returns when to try again, if a channel has to wait.
	async fn announce_stream(
		self: &Arc<Self>,
		event: StreamEvent,
		streamer: &MessageEvent,
		time: OffsetDateTime,
	) -> anyhow::Result<Option<Instant>> {
		let Some(twitch) = &self.twitch else { return Ok(None) };
		let notifications = self.database.stream_notifications(&streamer.broadcaster_user_id, event).await?;
		let mut next = None::<Instant>;
		let is_due = |notification: &StreamNotification| {
			if self.is_missing(notification.guild_id) {
				return false;
			}
			match twitch.take_turn((notification.channel_id, notification.streamer.clone()), event) {
				Turn::Now => true,
				Turn::At(at) => {
					next = Some(next.map_or(at, |next| next.max(at)));
					false
				}
				Turn::Never => false,
			}
		};
		let notifications = notifications.into_iter().filter(is_due).collect::<Vec<_>>();
		if notifications.is_empty() {
			return Ok(next);
		}
		let stream = if event == StreamEvent::Started { self.started_stream(twitch, streamer).await } else { None };
		if event == StreamEvent::Started {
			// It may have ended while Skyra asked for its details.
			let is_current = twitch.is_current(streamer, event);
			for notification in &notifications {
				let channel = (notification.channel_id, notification.streamer.clone());
				if is_current { twitch.renew_turn(channel, event) } else { twitch.return_turn(&channel, event) }
			}
			if !is_current {
				return Ok(None);
			}
		}
		let MessageEvent { broadcaster_user_login: login, broadcaster_user_name: name, .. } = streamer;
		for StreamNotification { guild_id: guild, channel_id: channel, message, streamer, .. } in notifications {
			let mentions = Mentions::of(message.as_deref().unwrap_or_default()).into();
			let text = match event {
				StreamEvent::Started => render::started(message.as_deref(), name, login, stream.as_ref()),
				StreamEvent::Ended => render::ended(message.as_deref(), name, time),
			};
			let request = self.http.create_message(channel).content(&text).allowed_mentions(Some(&mentions));
			let Err(error) = request.await else { continue };
			twitch.return_turn(&(channel, streamer), event);
			if error_code(&error) == Some(10_003) {
				// The other channels do not have to wait for Twitch.
				let bot = Arc::clone(self);
				self.tasks.spawn(async move {
					let Some(twitch) = &bot.twitch else { return };
					if let Err(error) = bot.remove_streams(twitch, guild, Some(channel), None, None).await {
						tracing::warn!(%guild, %error, "could not remove the streams of a deleted channel");
					}
				});
			} else {
				tracing::warn!(%guild, %error, "could not post about a stream");
			}
		}
		Ok(next)
	}

	/// Twitch often tells about a stream before it can be looked up.
	async fn started_stream(&self, twitch: &Twitch, streamer: &MessageEvent) -> Option<Stream> {
		for attempt in 0..LOOKUPS {
			if attempt > 0 {
				sleep(LOOKUP_WAIT).await;
			}
			match twitch.stream(&streamer.broadcaster_user_id).await {
				Ok(Some(stream)) => return Some(stream),
				Ok(None) => {}
				Err(error) => tracing::warn!(%error, "could not look up a stream"),
			}
		}
		None
	}

	/// Returns `false` if the guild has it already.
	pub async fn add_stream(&self, twitch: &Twitch, notification: &StreamNotification) -> Result<bool, TwitchError> {
		let _lock = twitch.changes.lock().await;
		let StreamNotification { streamer, event, .. } = notification;
		let known = self.database.stream_subscriptions().await.map_err(anyhow::Error::from)?;
		if !known.iter().any(|known| known.streamer == *streamer && known.event == *event) {
			let id = twitch.subscribe(streamer, *event).await?;
			let subscription = StreamSubscription { streamer: streamer.clone(), event: *event, id };
			self.database.save_stream_subscription(&subscription).await.map_err(anyhow::Error::from)?;
		}
		Ok(self.database.add_notification(notification).await.map_err(anyhow::Error::from)?)
	}

	/// Removes the notifications that match everything that is given, and returns
	/// how many.
	pub async fn remove_streams(
		&self,
		twitch: &Twitch,
		guild: Id<twilight_model::id::marker::GuildMarker>,
		channel: Option<Id<ChannelMarker>>,
		streamer: Option<&str>,
		event: Option<StreamEvent>,
	) -> aether_db::Result<u64> {
		let _lock = twitch.changes.lock().await;
		let removed = self.database.remove_notifications(guild, channel, streamer, event).await?;
		if removed > 0 {
			for id in self.database.delete_unused_stream_subscriptions().await? {
				// The next comparison removes it otherwise.
				if let Err(error) = twitch.unsubscribe(&id).await {
					tracing::warn!(%error, "could not tell Twitch that a stream is no longer needed");
				}
			}
		}
		Ok(removed)
	}

	/// Asks Twitch again for what it no longer tells about, and stops what no
	/// guild needs.
	async fn sync_streams(&self, twitch: &Twitch) -> anyhow::Result<()> {
		let _lock = twitch.changes.lock().await;
		self.database.delete_unused_stream_subscriptions().await?;
		let needed = self.database.stream_subscriptions().await?;
		let mut working = HashMap::new();
		let mut stopped = 0;
		for listed in twitch.listed().await? {
			let Some(subscription) = listed.subscription() else { continue };
			let key = (subscription.streamer.clone(), subscription.event);
			let is_needed = needed.iter().any(|needed| (&needed.streamer, needed.event) == (&key.0, key.1));
			if is_needed && listed.works() && !working.contains_key(&key) {
				working.insert(key, subscription);
			} else {
				twitch.unsubscribe(&listed.id).await?;
				stopped += 1;
			}
		}

		let (mut started, mut failed) = (0, 0);
		for old in needed {
			let id = match working.remove(&(old.streamer.clone(), old.event)) {
				Some(current) => current.id,
				None => match twitch.subscribe(&old.streamer, old.event).await {
					Ok(id) => {
						started += 1;
						id
					}
					// Twitch does not know the streamer anymore.
					Err(TwitchError::Status(400 | 403 | 404)) => {
						failed += 1;
						continue;
					}
					Err(error) => return Err(anyhow!(error)),
				},
			};
			if id != old.id {
				self.database.save_stream_subscription(&StreamSubscription { id, ..old }).await?;
			}
		}
		if started + stopped + failed > 0 {
			tracing::info!(started, stopped, failed, "changed which streams Twitch tells about");
		}
		Ok(())
	}
}

/// Checks what Twitch would refuse.
pub fn check(config: &TwitchConfig) -> anyhow::Result<()> {
	if !config.callback.starts_with("https://") && config.proxy.is_none() {
		bail!("TWITCH_EVENT_SUB_CALLBACK has to start with https://");
	}
	let secret = &config.event_secret;
	if !secret.is_ascii() || !(10..=100).contains(&secret.len()) {
		bail!("TWITCH_EVENT_SUB_SECRET needs 10 to 100 ASCII characters");
	}
	Ok(())
}

#[test]
fn mentions() {
	let mentions = Mentions::of("<@&5> <@!7> <@7> hi <#9> <@&5>");
	assert_eq!(mentions, Mentions { users: vec![Id::new(7)], roles: vec![Id::new(5)], everyone: false });
	assert!(Mentions::of("go @here").everyone);
}
