//! Runs the filters on what members write and react with, and does what the
//! guild wants done about it.

use std::{
	collections::{HashMap, HashSet},
	pin::pin,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration as StdDuration, SystemTime, UNIX_EPOCH},
};

use aether_automod::{
	Automod, Filter, HardAction, Infraction, Invite, InviteTarget, Mentions, Message, Punishment, SoftAction, Source,
	replace,
};
use aether_db::GuildSettings;
use futures_util::{StreamExt, stream::FuturesUnordered};
use parking_lot::Mutex;
use reqwest::{
	StatusCode, Url,
	header::{AUTHORIZATION, HeaderValue, USER_AGENT},
};
use serde::Deserialize;
use time::{Duration, OffsetDateTime};
use tokio::{
	sync::Semaphore,
	time::{Instant, sleep_until, timeout},
};
use twilight_http::request::{AuditLogReason, channel::reaction::RequestReactionType};
use twilight_model::{
	channel::{
		Attachment, Message as ModelMessage,
		message::{AllowedMentions, EmojiReactionType, MessageFlags, MessageType},
	},
	gateway::GatewayReaction,
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
	},
};

use crate::{
	access::is_moderator,
	bot::Bot,
	commands::AGENT,
	moderation::{Action, DirectMessage, ModerationError, Request, error_code},
	render::automod::{self as render, Offence},
	settings::encode_emoji,
};

type GuildId = Id<GuildMarker>;

/// How long what Discord says about an invite counts.
const INVITE_LIFETIME: StdDuration = StdDuration::from_secs(15 * 60);
const MINUTE: StdDuration = StdDuration::from_secs(60);
/// How many invites of a message Discord is asked about, before the server's
/// limit counts.
const INVITES: u32 = 10;
/// How many more a server can ask about in a minute. All servers share what
/// Discord allows.
const MORE_INVITES: u32 = 100;
/// How many a server can ask about at once.
const TOGETHER: usize = 10;
/// How many all servers can ask about in a second. Discord allows 50 requests of
/// every kind.
const A_SECOND: u32 = 30;
const SECOND: StdDuration = StdDuration::from_secs(1);
/// How often Discord is asked about one invite, if it wants fewer requests.
const TRIES: u32 = 5;
/// How long the invites of one message take at most.
const LONGEST_LOOKUP: StdDuration = StdDuration::from_secs(5 * 60);
/// A message cannot wait for long.
const INVITE_TIMEOUT: StdDuration = StdDuration::from_secs(5);
/// How many letters a message has at most to not be worth sending back.
const LONG: usize = 25;
/// How much a softban deletes.
const SOFTBAN_MESSAGES: Duration = Duration::minutes(5);

/// What Discord said about invites, and what waits to ask about more.
pub struct Invites {
	/// Not the client for the rest of Discord, which asks about one at a time.
	web: reqwest::Client,
	url: Url,
	token: HeaderValue,
	known: Mutex<HashMap<Box<str>, (InviteTarget, Instant)>>,
	/// Each server has a queue, so that one does not hold up the others.
	queues: Mutex<HashMap<GuildId, Arc<Semaphore>>>,
	/// They take turns here. How many were asked about, and since when.
	turns: tokio::sync::Mutex<(u32, Instant)>,
	/// Discord refused the last request, so they go one by one.
	is_careful: AtomicBool,
	/// Until when Discord does not want to be asked.
	paused_until: Mutex<Option<Instant>>,
	/// How many each server asked about over the limit of a message, and since
	/// when.
	more: Mutex<HashMap<GuildId, (u32, Instant)>>,
}

impl Invites {
	pub fn new(web: reqwest::Client, api: &str, token: HeaderValue) -> Self {
		Self {
			web,
			url: format!("{api}/api/v10/invites").parse().expect("it is a URL"),
			token,
			known: Mutex::default(),
			queues: Mutex::default(),
			turns: tokio::sync::Mutex::new((0, Instant::now())),
			is_careful: AtomicBool::new(false),
			paused_until: Mutex::default(),
			more: Mutex::default(),
		}
	}

	fn get(&self, code: &str) -> Option<InviteTarget> {
		self.known.lock().get(code).filter(|(_, at)| at.elapsed() < INVITE_LIFETIME).map(|(target, _)| *target)
	}

	async fn resolve(&self, guild: GuildId, code: &str) -> Option<InviteTarget> {
		let queue = self.queues.lock().entry(guild).or_insert_with(|| Arc::new(Semaphore::new(TOGETHER))).clone();
		let _place = queue.acquire().await.expect("nothing closes it");
		// Another message may have had the same one.
		if let Some(target) = self.get(code) {
			return Some(target);
		}
		for _ in 0..TRIES {
			self.turn().await;
			match self.ask(code).await {
				Ok(Some(target)) => {
					self.known.lock().insert(code.into(), (target, Instant::now()));
					return Some(target);
				}
				Ok(None) => {}
				Err(error) => {
					tracing::warn!(error = format!("{error:#}"), "could not look up an invite");
					return None;
				}
			}
		}
		tracing::warn!("Discord did not want to look up an invite");
		None
	}

	/// Asks Discord once. `None` when it wants fewer requests.
	async fn ask(&self, code: &str) -> anyhow::Result<Option<InviteTarget>> {
		#[derive(Deserialize)]
		struct Refusal {
			code: Option<u64>,
			retry_after: Option<f64>,
		}
		#[derive(Deserialize)]
		struct Invite {
			guild: Option<InviteGuild>,
		}
		#[derive(Deserialize)]
		struct InviteGuild {
			id: GuildId,
		}

		let mut url = self.url.clone();
		url.path_segments_mut().expect("it has a path").push(code);
		let request = self.web.get(url).header(USER_AGENT, AGENT).header(AUTHORIZATION, self.token.clone());
		let response = request.timeout(INVITE_TIMEOUT).send().await.map_err(reqwest::Error::without_url)?;
		let (status, headers) = (response.status(), response.headers().clone());
		let number = |name: &str| headers.get(name)?.to_str().ok()?.parse::<f64>().ok();
		if number("x-ratelimit-remaining") == Some(0.0)
			&& let Some(reset_after) = number("x-ratelimit-reset-after")
		{
			self.pause(reset_after);
		}
		let body = response.bytes().await.map_err(reqwest::Error::without_url)?;
		if status.is_success() {
			self.is_careful.store(false, Ordering::Relaxed);
			let invite = serde_json::from_slice::<Invite>(&body)?;
			return Ok(Some(invite.guild.map_or(InviteTarget::Other, |guild| InviteTarget::Guild(guild.id))));
		}

		let refusal = serde_json::from_slice::<Refusal>(&body).ok();
		let (reason, retry_after) = refusal.map_or((None, None), |refusal| (refusal.code, refusal.retry_after));
		match status {
			StatusCode::NOT_FOUND if reason == Some(10_006) => {
				self.is_careful.store(false, Ordering::Relaxed);
				Ok(Some(InviteTarget::Invalid))
			}
			// One request a second is enough until one of them works.
			StatusCode::TOO_MANY_REQUESTS | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
				self.is_careful.store(true, Ordering::Relaxed);
				self.pause(retry_after.or_else(|| number("retry-after")).unwrap_or(1.0).max(1.0));
				anyhow::ensure!(status == StatusCode::TOO_MANY_REQUESTS, "Discord answered {status}");
				Ok(None)
			}
			_ => anyhow::bail!("Discord answered {status}"),
		}
	}

	/// Waits for a turn. All servers share what Discord allows.
	async fn turn(&self) {
		let mut turns = self.turns.lock().await;
		loop {
			let paused_until = *self.paused_until.lock();
			if let Some(until) = paused_until.filter(|until| *until > Instant::now()) {
				sleep_until(until).await;
				continue;
			}
			let (count, since) = &mut *turns;
			if since.elapsed() >= SECOND {
				(*count, *since) = (0, Instant::now());
			}
			let limit = if self.is_careful.load(Ordering::Relaxed) { 1 } else { A_SECOND };
			if *count < limit {
				*count += 1;
				return;
			}
			sleep_until(*since + SECOND).await;
		}
	}

	fn pause(&self, seconds: f64) {
		let until = Instant::now() + StdDuration::try_from_secs_f64(seconds).unwrap_or(SECOND).min(MINUTE);
		let mut paused_until = self.paused_until.lock();
		*paused_until = (*paused_until).max(Some(until));
	}

	/// Whether a server can ask about one more.
	fn can_ask_more(&self, guild: GuildId) -> bool {
		let mut more = self.more.lock();
		let (count, since) = more.entry(guild).or_insert_with(|| (0, Instant::now()));
		if since.elapsed() >= MINUTE {
			(*count, *since) = (0, Instant::now());
		}
		*count += 1;
		*count <= MORE_INVITES
	}

	pub fn sweep(&self) {
		self.known.lock().retain(|_, (_, at)| at.elapsed() < INVITE_LIFETIME);
		self.more.lock().retain(|_, (_, since)| since.elapsed() < MINUTE);
		self.queues.lock().retain(|_, queue| Arc::strong_count(queue) > 1);
	}
}

/// Where something against the filters happened, and who did it.
#[derive(Clone, Copy, Debug)]
struct Scene<'a> {
	guild: GuildId,
	channel: Id<ChannelMarker>,
	message: Id<MessageMarker>,
	user: Id<UserMarker>,
	username: &'a str,
	content: &'a str,
	/// `None` for a message.
	reaction: Option<&'a EmojiReactionType>,
}

impl Bot {
	/// Checks a message on another task. Called on the shard's task.
	pub fn check_message(self: &Arc<Self>, message: &ModelMessage, edited: bool) {
		let Some(guild) = message.guild_id else { return };
		let is_from_member = !message.author.bot && message.webhook_id.is_none() && message.member.is_some();
		if !is_from_member || !matches!(message.kind, MessageType::Regular | MessageType::Reply) {
			return;
		}
		// Discord also sends an edit when it adds the embed of a link.
		let was_edited_now = || {
			let now = OffsetDateTime::now_utc().unix_timestamp();
			message.edited_timestamp.is_some_and(|edited| now - edited.as_secs() < 60)
		};
		if edited && !was_edited_now() {
			return;
		}
		let is_read = |settings: &GuildSettings| {
			aether_automod::reads_messages(settings)
				|| (!edited && settings.channels_media_only.contains(&message.channel_id))
		};
		if self.settings.cached(guild).is_some_and(|settings| !is_read(&settings)) {
			return;
		}
		let (bot, message) = (Arc::clone(self), message.clone());
		self.tasks.spawn(async move { bot.filter_message(guild, &message, edited).await });
	}

	async fn filter_message(self: &Arc<Self>, guild: GuildId, message: &ModelMessage, edited: bool) {
		let Some(roles) = message.member.as_ref().map(|member| &member.roles) else { return };
		let Some(settings) = self.filtering(guild, message.author.id, roles).await else { return };
		// A forward has no content of its own.
		let forwarded = message.message_snapshots.first().map(|snapshot| &snapshot.message);
		let content = forwarded.map_or(&message.content, |message| &message.content);
		let embeds = forwarded.map_or(&message.embeds, |message| &message.embeds);
		let attachments = forwarded.map_or(&message.attachments, |message| &message.attachments);
		// The filters still count what is deleted here.
		if !edited && settings.channels_media_only.contains(&message.channel_id) && !attachments.iter().any(is_media) {
			self.remove_text(guild, message).await;
		}
		if !aether_automod::reads_messages(&settings) {
			return;
		}
		let view = Message {
			id: message.id,
			source: Source { author: message.author.id, roles, channel: message.channel_id },
			content,
			embed: embeds.iter().find_map(|embed| {
				embed.description.as_deref().or_else(|| embed.fields.first().map(|field| field.value.as_str()))
			}),
			attachments: attachments.len(),
			mentions: Mentions {
				users: count(message.mentions.iter().filter(|user| !user.bot && user.id != message.author.id)),
				roles: count(message.mention_roles.iter()),
				everyone: message.mention_everyone,
			},
			edited,
		};

		let report = self.automod.check(guild, &settings, &view, now());
		if report.words_timed_out {
			tracing::warn!(%guild, "the word filter took too long");
		}
		let mut infractions = report.infractions;
		let invites = Automod::pending_invites(&settings, &view);
		let scene = Scene {
			guild,
			channel: message.channel_id,
			message: message.id,
			user: message.author.id,
			username: &message.author.name,
			content: if content.is_empty() { view.embed.unwrap_or_default() } else { content },
			reaction: None,
		};
		// What is already known is punished together. Asking Discord can take
		// long, and what the other filters found must not wait for it.
		let mut lookup = pin!(timeout(LONGEST_LOOKUP, self.has_blocked_invite(guild, &settings, &invites)));
		let is_deleted = infractions.iter().any(|infraction| infraction.soft.contains(SoftAction::DELETE));
		let mut is_blocked = timeout(if is_deleted { StdDuration::ZERO } else { SECOND }, &mut lookup).await.ok();
		if is_blocked.is_none() {
			// The lookup can hold a place that other guilds wait for.
			let ((), result) = tokio::join!(self.punish(&settings, scene, &infractions), &mut lookup);
			infractions.clear();
			is_blocked = Some(result);
		}
		if let Some(Ok(true)) = is_blocked {
			infractions.extend(self.automod.check_invites(guild, &settings, &view, now()));
		}
		self.punish(&settings, scene, &infractions).await;
	}

	/// Deletes a message from a channel that is only for media.
	async fn remove_text(&self, guild: GuildId, message: &ModelMessage) {
		if !self.can(guild, message.channel_id, Permissions::MANAGE_MESSAGES) {
			return;
		}
		let request = self.http.delete_message(message.channel_id, message.id).reason(render::MEDIA_ONLY);
		if let Err(error) = request.await
			&& error_code(&error) != Some(10_008)
		{
			tracing::warn!(%guild, %error, "could not delete a message from a media-only channel");
		}
	}

	/// Checks a reaction on another task. Called on the shard's task.
	pub fn check_reaction(self: &Arc<Self>, reaction: &GatewayReaction) {
		let (Some(guild), Some(member)) = (reaction.guild_id, &reaction.member) else { return };
		let has_filter = self.settings.cached(guild).is_none_or(|settings| {
			settings.selfmod_reactions_enabled && !settings.selfmod_reactions_blocked.is_empty()
		});
		if member.user.bot || !has_filter {
			return;
		}
		let (bot, reaction) = (Arc::clone(self), reaction.clone());
		self.tasks.spawn(async move { bot.filter_reaction(guild, &reaction).await });
	}

	async fn filter_reaction(self: &Arc<Self>, guild: GuildId, reaction: &GatewayReaction) {
		let Some(member) = &reaction.member else { return };
		let Some(settings) = self.filtering(guild, reaction.user_id, &member.roles).await else { return };
		let (emoji, shown) = match &reaction.emoji {
			EmojiReactionType::Custom { animated, id, name } => {
				let name = name.as_deref().unwrap_or("emoji");
				let (letter, prefix) = if *animated { ('a', "a") } else { ('s', "") };
				(format!("{letter}{id}"), format!("<{prefix}:{name}:{id}>"))
			}
			EmojiReactionType::Unicode { name } => (encode_emoji(name), name.clone()),
		};
		let source = Source { author: reaction.user_id, roles: &member.roles, channel: reaction.channel_id };
		let Some(infraction) = self.automod.check_reaction(guild, &settings, &source, &emoji, now()) else { return };
		let scene = Scene {
			guild,
			channel: reaction.channel_id,
			message: reaction.message_id,
			user: reaction.user_id,
			username: &member.user.name,
			content: &shown,
			reaction: Some(&reaction.emoji),
		};
		self.punish(&settings, scene, &[infraction]).await;
	}

	/// The settings to filter a member with, or `None` for a moderator.
	async fn filtering(
		&self,
		guild: GuildId,
		user: Id<UserMarker>,
		roles: &[Id<RoleMarker>],
	) -> Option<Arc<GuildSettings>> {
		let settings = match self.settings.get(guild).await {
			Ok(settings) => settings,
			Err(error) => {
				tracing::error!(%guild, %error, "could not load the settings");
				return None;
			}
		};
		let is_exempt = self.store.read(guild, |guild| is_moderator(guild, &settings, user, roles))?;
		(!is_exempt).then_some(settings)
	}

	async fn has_blocked_invite(&self, guild: GuildId, settings: &GuildSettings, invites: &[Invite]) -> bool {
		let is_blocked = |target: InviteTarget| !target.is_allowed(settings, guild);
		let is_known_blocked =
			|invite: &Invite| !invite.official || self.invites.get(&invite.code).is_some_and(is_blocked);
		if invites.iter().any(is_known_blocked) {
			return true;
		}
		let unknown = invites.iter().map(|invite| &*invite.code).filter(|code| self.invites.get(code).is_none());
		let unknown = unknown.collect::<HashSet<_>>();
		let (mut unknown, mut asked, mut lookups) = (unknown.into_iter(), 0, FuturesUnordered::new());
		loop {
			while lookups.len() < TOGETHER
				&& let Some(code) = unknown.next()
			{
				asked += 1;
				if asked > INVITES && !self.invites.can_ask_more(guild) {
					return true;
				}
				lookups.push(self.invites.resolve(guild, code));
			}
			match lookups.next().await {
				Some(Some(target)) if is_blocked(target) => return true,
				// Without an answer, the message gets the benefit of the doubt.
				Some(_) => {}
				None => return false,
			}
		}
	}

	async fn punish(self: &Arc<Self>, settings: &GuildSettings, scene: Scene<'_>, infractions: &[Infraction]) {
		if infractions.is_empty() {
			return;
		}
		let of = |action| infractions.iter().filter(|infraction| infraction.soft.contains(action)).collect::<Vec<_>>();
		let (deletes, alerts, logs) = (of(SoftAction::DELETE), of(SoftAction::ALERT), of(SoftAction::LOG));
		// The most severe one is enough: after a ban there is nobody to time out.
		let hard = infractions
			.iter()
			.filter_map(|infraction| Some((infraction.filter, infraction.hard?)))
			.max_by_key(|(_, hard)| severity(*hard));
		if !alerts.is_empty() {
			self.alert(&scene, &alerts);
		}

		// Deleting takes long in a channel where many write at once.
		tokio::join!(
			async {
				let deleted = !deletes.is_empty() && self.remove(&scene, &deletes).await;
				let is_removed = hard.is_some_and(|(_, hard)| {
					matches!(hard.punishment, Punishment::Kick | Punishment::Softban | Punishment::Ban)
				});
				if deleted && !is_removed {
					self.return_text(&scene, &deletes);
				}
				if !logs.is_empty() {
					self.log_infractions(settings, &scene, &logs, deleted).await;
				}
			},
			async {
				if let Some((filter, hard)) = hard {
					self.punish_member(&scene, filter, hard).await;
				}
			},
		);
	}

	/// Deletes the message or the reaction.
	async fn remove(&self, scene: &Scene<'_>, infractions: &[&Infraction]) -> bool {
		if !self.can(scene.guild, scene.channel, Permissions::MANAGE_MESSAGES) {
			return false;
		}
		let result = match scene.reaction {
			None => {
				let reason = render::reason(infractions[0].filter, None);
				self.http.delete_message(scene.channel, scene.message).reason(&reason).await.map(drop)
			}
			Some(emoji) => {
				let emoji = match emoji {
					EmojiReactionType::Custom { id, name, .. } => {
						RequestReactionType::Custom { id: *id, name: name.as_deref() }
					}
					EmojiReactionType::Unicode { name } => RequestReactionType::Unicode { name },
				};
				self.http.delete_reaction(scene.channel, scene.message, &emoji, scene.user).await.map(drop)
			}
		};
		match result {
			Ok(()) => true,
			// Someone else was faster.
			Err(error) => error_code(&error) == Some(10_008),
		}
	}

	/// Sends the member the text of a long message that was deleted for how it
	/// was written, so that they can change it.
	fn return_text(self: &Arc<Self>, scene: &Scene<'_>, infractions: &[&Infraction]) {
		let is_rewritable = |infraction: &&Infraction| matches!(infraction.filter, Filter::Capitals | Filter::Words);
		if scene.content.chars().count() <= LONG || !infractions.iter().all(is_rewritable) {
			return;
		}
		let Some(guild) = self.store.read(scene.guild, |guild| guild.meta.name.clone()) else { return };
		let words = infractions.iter().flat_map(|infraction| infraction.words.iter().cloned()).collect::<Vec<_>>();
		let text = replace(scene.content, &words, |word| "*".repeat(word.chars().count()));
		let text = render::returned(&guild, &text);
		let (bot, user) = (Arc::clone(self), scene.user);
		self.tasks.spawn(async move {
			match bot.database.moderation_dm(user).await {
				Ok(true) => {
					if let Err(error) = bot.send_direct_message(user, &text).await {
						tracing::debug!(%error, "could not send the text of a deleted message");
					}
				}
				Ok(false) => {}
				Err(error) => tracing::error!(%error, "could not read whether a user wants messages"),
			}
		});
	}

	/// Tells the member, for a moment.
	fn alert(self: &Arc<Self>, scene: &Scene<'_>, infractions: &[&Infraction]) {
		if !self.can_write(scene.guild, scene.channel) {
			return;
		}
		let text = render::alert(scene.user, infractions);
		let (bot, channel, user) = (Arc::clone(self), scene.channel, scene.user);
		let lifetime = StdDuration::from_secs(if scene.reaction.is_some() { 15 } else { 60 });
		// A stopping process does not wait for this one.
		tokio::spawn(async move { bot.post_for(channel, &text, user, lifetime).await });
	}

	/// Tells someone something in a channel, and deletes it after a while.
	pub async fn post_for(&self, channel: Id<ChannelMarker>, text: &str, user: Id<UserMarker>, lifetime: StdDuration) {
		let mentions = AllowedMentions { users: vec![user], ..AllowedMentions::default() };
		let request = self.http.create_message(channel).content(text).allowed_mentions(Some(&mentions));
		let Ok(response) = request.await else { return };
		let Ok(message) = response.model().await else { return };
		tokio::time::sleep(lifetime).await;
		_ = self.http.delete_message(channel, message.id).await;
	}

	async fn log_infractions(
		&self,
		settings: &GuildSettings,
		scene: &Scene<'_>,
		infractions: &[&Infraction],
		deleted: bool,
	) {
		let Some(channel) = settings.channels_logs_moderation else { return };
		let link = format!("https://discord.com/channels/{}/{}/{}", scene.guild, scene.channel, scene.message);
		let words = infractions.iter().flat_map(|infraction| infraction.words.iter().cloned()).collect::<Vec<_>>();
		let content = replace(scene.content, &words, |word| format!("__{word}__"));
		let offence = Offence {
			user: scene.user,
			username: scene.username,
			channel: scene.channel,
			link: &link,
			content: &content,
			deleted,
		};
		let components = render::log(offence, infractions);
		let request = self.http.create_message(channel).flags(MessageFlags::IS_COMPONENTS_V2).components(&components);
		if let Err(error) = request.await {
			self.forget_log_channel(scene.guild, channel, &error).await;
		}
	}

	async fn punish_member(self: &Arc<Self>, scene: &Scene<'_>, filter: Filter, hard: HardAction) {
		let duration = hard.duration.filter(|duration| *duration > 0).map(Duration::milliseconds);
		let (action, duration) = match hard.punishment {
			Punishment::Warning => (Action::Warning, duration),
			Punishment::Kick => (Action::Kick, None),
			// It has always needed a duration.
			Punishment::Timeout if duration.is_none() => return,
			Punishment::Timeout => (Action::Timeout, duration),
			// Older settings may lack one, and new ones cannot.
			Punishment::Mute => (Action::Timeout, duration.or(Some(aether_db::MAXIMUM_TIMEOUT))),
			Punishment::Softban => (Action::Softban { delete_messages: SOFTBAN_MESSAGES }, None),
			Punishment::Ban => (Action::Ban { delete_messages: Duration::ZERO }, duration),
		};
		let mut reason = render::reason(filter, hard.threshold);
		if hard.punishment == Punishment::Mute && hard.duration.is_none_or(|duration| duration <= 0) {
			reason = render::without_duration(&reason);
		}
		let request = Request {
			guild: scene.guild,
			user: scene.user,
			username: Some(scene.username.to_owned()),
			moderator: None,
			action,
			lift: false,
			ends: None,
			duration,
			reason: Some(reason),
			evidence: None,
			message: DirectMessage::None,
		};
		match self.moderate(request).await {
			Ok(_) | Err(ModerationError::AlreadyActive | ModerationError::NotMember) => {}
			Err(error) => tracing::warn!(guild = %scene.guild, %error, "automod could not punish a member"),
		}
	}

	/// Whether Skyra may send messages in a channel or thread.
	pub fn can_write(&self, guild: GuildId, channel: Id<ChannelMarker>) -> bool {
		let is_thread = self
			.store
			.read(guild, |guild| guild.channels.get(&channel).is_some_and(|channel| channel.kind.is_thread()));
		let needed =
			if is_thread == Some(true) { Permissions::SEND_MESSAGES_IN_THREADS } else { Permissions::SEND_MESSAGES };
		self.can(guild, channel, needed)
	}

	/// Whether Skyra has a permission in a channel. Discord decides when she does
	/// not know.
	pub fn can(&self, guild: GuildId, channel: Id<ChannelMarker>, permission: Permissions) -> bool {
		self.store
			.read(guild, |guild| {
				let me = guild.me.as_ref()?;
				Some(guild.permissions_in(self.me, &me.roles, channel)?.contains(permission))
			})
			.flatten()
			.unwrap_or(true)
	}
}

/// Whether Discord shows or plays it.
fn is_media(attachment: &Attachment) -> bool {
	let kind = attachment.content_type.as_deref().and_then(|kind| kind.split('/').next());
	match kind {
		Some("audio") => true,
		Some("image" | "video") => attachment.width.is_some() && attachment.height.is_some(),
		_ => false,
	}
}

/// The longer of two that are the same is the more severe one.
fn severity(hard: HardAction) -> (u8, i64) {
	let kind = match hard.punishment {
		Punishment::Warning => 0,
		// Both are a timeout.
		Punishment::Timeout | Punishment::Mute => 1,
		Punishment::Kick => 2,
		Punishment::Softban => 3,
		Punishment::Ban => 4,
	};
	let duration = hard.duration.filter(|duration| *duration > 0);
	// Without a duration, there is no timeout. The others do not end, or last as
	// long as a mute can.
	(kind, duration.unwrap_or(if hard.punishment == Punishment::Timeout { 0 } else { i64::MAX }))
}

fn count<T>(items: impl Iterator<Item = T>) -> u32 {
	items.count().try_into().unwrap_or(u32::MAX)
}

fn now() -> u64 {
	SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}
