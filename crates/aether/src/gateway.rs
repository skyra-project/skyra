use std::{
	future::poll_fn,
	pin::pin,
	sync::Arc,
	task::Poll,
	time::{Duration, Instant, SystemTime},
};

use anyhow::{Result, bail};
use tokio::{sync::watch, task::JoinSet, time};
use twilight_gateway::{
	CloseFrame, ConfigBuilder, Event, Intents, Shard, ShardId, ShardState, StreamExt,
	error::{ReceiveMessageError, ReceiveMessageErrorType},
	queue::InMemoryQueue,
};
use twilight_model::gateway::event::GatewayEventDeserializer;

use crate::{
	bot::{Bot, EVENTS},
	cleanup,
	config::Config,
	snapshot::{self, Sessions, ShardSession},
	timed, twitch,
};

/// Only what a feature reads.
const INTENTS: Intents = Intents::GUILDS
	.union(Intents::GUILD_MEMBERS)
	.union(Intents::GUILD_MODERATION)
	.union(Intents::GUILD_EMOJIS_AND_STICKERS)
	.union(Intents::GUILD_VOICE_STATES)
	.union(Intents::GUILD_MESSAGES)
	.union(Intents::GUILD_MESSAGE_REACTIONS)
	.union(Intents::MESSAGE_CONTENT);

/// How long a stopping process waits for its shards and tasks. Docker kills it
/// after 10 seconds, and with many guilds the snapshot takes some of them.
const SHUTDOWN: Duration = Duration::from_secs(4);

/// How long a connection has to last to be a good one, and the longest pause
/// after one that did not.
const LASTING: Duration = Duration::from_secs(60);
/// How many connections in a row have to be lost for a warning.
const WARNING: u32 = 3;

type NextEvent = Option<Result<Event, ReceiveMessageError>>;

/// Runs every shard until `shutdown` completes, then leaves a snapshot.
pub async fn run(bot: Arc<Bot>, config: &Config, shutdown: impl Future<Output = ()>) -> Result<()> {
	let info = bot.http.gateway().authed().await?.model().await?;
	let sessions = load_sessions(&bot, config, info.shards);
	let limit = info.session_start_limit;
	let queue = InMemoryQueue::new(
		limit.max_concurrency,
		limit.remaining,
		Duration::from_millis(limit.reset_after),
		limit.total,
	);

	let resumed = sessions.iter().flatten().count();
	let total = u32::try_from(sessions.len())?;
	let shards = (0..).zip(sessions).map(|(number, session)| {
		let mut builder = ConfigBuilder::new(config.token.clone(), INTENTS).queue(queue.clone());
		if let Some(url) = &config.gateway_proxy {
			builder = builder.proxy_url(url.clone());
		}
		if let Some(ShardSession { session, resume_url }) = session {
			builder = builder.session(session);
			if let Some(url) = resume_url {
				builder = builder.resume_url(url);
			}
		}
		Shard::with_config(ShardId::new(number, total), builder.build())
	});
	let shards = shards.collect::<Vec<_>>();
	bot.set_shards(shards.iter().map(Shard::sender).collect());
	// A resumed session does not send its guilds again.
	for guild in bot.store.guild_ids() {
		bot.prepare(guild);
	}

	let (stop, stopping) = watch::channel(false);
	let mut shards =
		shards.into_iter().map(|shard| run_shard(Arc::clone(&bot), shard, stopping.clone())).collect::<JoinSet<_>>();
	tracing::info!(total, resumed, "started the shards");

	let mut timed = tokio::spawn(timed::run(Arc::clone(&bot)));
	let mut cleanup = tokio::spawn(cleanup::run(Arc::clone(&bot), config.cleanup_confirmed_before));
	let mut streams = tokio::spawn(twitch::run(Arc::clone(&bot)));
	let mut sweep = time::interval(Duration::from_secs(60));
	let (mut stopped, mut is_refused) = (Vec::new(), false);
	tokio::pin!(shutdown);
	loop {
		tokio::select! {
			() = &mut shutdown => break,
			_ = sweep.tick() => {
				bot.store.sweep_messages(SystemTime::now());
				bot.logs.sweep();
				bot.invites.sweep();
			}
			result = &mut timed => result?,
			result = &mut cleanup => result?,
			result = &mut streams => result?,
			// Discord refused the token, the intents or the shard count. The
			// next process asks again.
			Some(shard) = shards.join_next() => {
				stopped.push(shard?);
				is_refused = true;
				break;
			}
		}
	}

	tracing::info!("stopping");
	timed.abort();
	cleanup.abort();
	streams.abort();
	stop.send_replace(true);
	let deadline = time::Instant::now() + SHUTDOWN;
	stopped.extend(shards.join_all().await);
	// An action in progress still needs its case.
	bot.tasks.close();
	if time::timeout_at(deadline, bot.tasks.wait()).await.is_err() {
		tracing::warn!(tasks = bot.tasks.len(), "stopped before every task finished");
	}

	if let Some(path) = &config.snapshot {
		stopped.sort_unstable_by_key(|(number, _)| *number);
		let shards = stopped.into_iter().map(|(_, session)| session).collect();
		snapshot::save(path, &Sessions { intents: INTENTS.bits(), shards }, &bot.store)?;
	}
	if is_refused {
		bail!("Discord closed a shard for good");
	}
	Ok(())
}

/// The session of each shard to start. Discord ties sessions to a shard count,
/// so they are dropped once it recommends more, or when the intents change.
fn load_sessions(bot: &Bot, config: &Config, recommended: u32) -> Vec<Option<ShardSession>> {
	let sessions = config.snapshot.as_deref().and_then(|path| {
		snapshot::load(path, &bot.store)
			.inspect_err(|error| tracing::warn!(%error, "could not read the snapshot"))
			.ok()
			.flatten()
	});
	match sessions {
		Some(Sessions { intents, shards }) if intents == INTENTS.bits() && shards.len() >= recommended as usize => {
			shards
		}
		_ => vec![None; recommended as usize],
	}
}

/// Returns the shard's number, and its session if the next process can resume
/// it.
async fn run_shard(
	bot: Arc<Bot>,
	mut shard: Shard<InMemoryQueue>,
	mut stopping: watch::Receiver<bool>,
) -> (u32, Option<ShardSession>) {
	let number = shard.id().number();
	let mut connection = Connection::default();
	loop {
		let (event, pause) = tokio::select! {
			_ = stopping.wait_for(|stopping| *stopping) => break,
			next = connection.next_event(&mut shard) => next,
		};
		match event {
			None | Some(Some(Ok(Event::GatewayClose(_)))) => {}
			Some(Some(Ok(event))) => {
				if let Event::Ready(_) | Event::Resumed = event {
					tracing::info!(shard = number, event = ?event.kind(), "connected");
				}
				bot.connected(number, &event);
				bot.handle(&event);
			}
			// The shard reconnects by itself.
			Some(Some(Err(error))) => log_error(number, &error),
			Some(None) => {
				tracing::error!(shard = number, "Discord closed the shard for good");
				return (number, None);
			}
		}
		if let Some(pause) = pause {
			if connection.losses == WARNING {
				tracing::warn!(
					shard = number,
					"Discord keeps closing the connection, so the shard waits before each new one"
				);
			}
			tokio::select! {
				_ = stopping.wait_for(|stopping| *stopping) => break,
				() = time::sleep(pause) => {}
			}
		}
	}

	shard.close(CloseFrame::RESUME);
	let drain = async {
		while let Some(event) = shard.next_event(EVENTS).await {
			match event {
				Ok(Event::GatewayClose(_)) => break,
				Ok(event) => bot.handle(&event),
				Err(_) => {}
			}
		}
	};
	if time::timeout(SHUTDOWN, drain).await.is_err() {
		tracing::warn!(shard = number, "the shard took too long to close");
	}
	let resume_url = shard.resume_url().map(ToOwned::to_owned);
	(number, shard.session().map(|session| ShardSession { session: session.clone(), resume_url }))
}

/// Counts the connections that Discord closes soon. The library only waits after
/// one that it could not open.
#[derive(Default)]
struct Connection {
	open_since: Option<Instant>,
	/// The shard closed it, and Discord still has to confirm that.
	is_closing: bool,
	/// How many in a row did not last.
	losses: u32,
}

impl Connection {
	/// The next event, or `None` if there is none yet, and how long to wait if
	/// the connection was lost.
	async fn next_event(&mut self, shard: &mut Shard<InMemoryQueue>) -> (Option<NextEvent>, Option<Duration>) {
		poll_fn(|cx| {
			let event = pin!(shard.next_event(EVENTS)).poll(cx);
			let is_open = !matches!(shard.state(), ShardState::Disconnected { .. });
			let is_close = matches!(event, Poll::Ready(Some(Ok(Event::GatewayClose(_)))));
			match (event, self.update(is_open, is_close)) {
				(Poll::Ready(event), pause) => Poll::Ready((Some(event), pause)),
				(Poll::Pending, None) => Poll::Pending,
				(Poll::Pending, pause) => Poll::Ready((None, pause)),
			}
		})
		.await
	}

	fn update(&mut self, is_open: bool, is_close: bool) -> Option<Duration> {
		if is_open {
			self.open_since.get_or_insert_with(Instant::now);
			self.is_closing = false;
			return None;
		}
		let open_since = self.open_since.take();
		// It can open and close at once.
		let is_lost = open_since.is_some() || (is_close && !self.is_closing);
		if is_close || is_lost {
			self.is_closing = !is_close;
		}
		if !is_lost {
			return None;
		}
		let has_lasted = open_since.is_some_and(|since| since.elapsed() >= LASTING);
		self.losses = if has_lasted { 0 } else { self.losses.saturating_add(1) };
		let pause = self.losses.checked_sub(1).map(|losses| Duration::from_secs(1 << losses.min(6)));
		Some(pause.unwrap_or_default().min(LASTING))
	}
}

/// The error of an event that could not be read has the whole event, with what
/// people wrote, so only its type is logged.
fn log_error(shard: u32, error: &ReceiveMessageError) {
	match error.kind() {
		ReceiveMessageErrorType::Deserializing { event } => {
			let event = GatewayEventDeserializer::from_json(event);
			let kind = event.as_ref().and_then(|event| event.event_type()).unwrap_or("unknown");
			// Twilight does not know every change that Discord sends. Those that
			// Aether reads, it does.
			if kind == "GUILD_AUDIT_LOG_ENTRY_CREATE" {
				tracing::debug!(shard, kind, "could not read an event");
			} else {
				tracing::warn!(shard, kind, "could not read an event");
			}
		}
		_ => tracing::warn!(shard, %error, "gateway error"),
	}
}
