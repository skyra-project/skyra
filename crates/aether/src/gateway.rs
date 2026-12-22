use std::{
	sync::Arc,
	time::{Duration, SystemTime},
};

use anyhow::{Result, ensure};
use tokio::{sync::watch, task::JoinSet, time};
use twilight_gateway::{CloseFrame, ConfigBuilder, Event, Intents, Shard, ShardId, StreamExt, queue::InMemoryQueue};

use crate::{
	bot::{Bot, EVENTS},
	config::Config,
	snapshot::{self, Sessions, ShardSession},
};

const INTENTS: Intents = Intents::GUILDS
	.union(Intents::GUILD_MEMBERS)
	.union(Intents::GUILD_MODERATION)
	.union(Intents::GUILD_EMOJIS_AND_STICKERS)
	.union(Intents::GUILD_VOICE_STATES)
	.union(Intents::GUILD_MESSAGES)
	.union(Intents::GUILD_MESSAGE_REACTIONS)
	.union(Intents::MESSAGE_CONTENT);

/// How long a stopping process waits for its shards. Docker kills it after 10 seconds.
const SHUTDOWN: Duration = Duration::from_secs(4);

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
			builder = builder.session(session).resume_url(resume_url);
		}
		Shard::with_config(ShardId::new(number, total), builder.build())
	});
	let shards = shards.collect::<Vec<_>>();
	// A resumed session does not send its guilds again.
	for guild in bot.store.guild_ids() {
		bot.prepare(guild, shards[((guild.get() >> 22) % u64::from(total)) as usize].sender());
	}

	let (stop, stopping) = watch::channel(false);
	let mut shards =
		shards.into_iter().map(|shard| run_shard(Arc::clone(&bot), shard, stopping.clone())).collect::<JoinSet<_>>();
	tracing::info!(total, resumed, "started the shards");

	let mut sweep = time::interval(Duration::from_secs(60));
	let mut stopped = Vec::new();
	tokio::pin!(shutdown);
	loop {
		tokio::select! {
			() = &mut shutdown => break,
			_ = sweep.tick() => bot.store.sweep_messages(SystemTime::now()),
			// Discord refused the token, the intents or the shard count.
			Some(shard) = shards.join_next() => {
				stopped.push(shard?);
				ensure!(!shards.is_empty(), "every shard stopped");
			}
		}
	}

	tracing::info!("stopping");
	stop.send_replace(true);
	stopped.extend(shards.join_all().await);

	if let Some(path) = &config.snapshot {
		stopped.sort_unstable_by_key(|(number, _)| *number);
		let shards = stopped.into_iter().map(|(_, session)| session).collect();
		snapshot::save(path, &Sessions { shards }, &bot.store)?;
	}
	Ok(())
}

/// The session of each shard to start. Discord ties sessions to a shard count,
/// so they are dropped once it recommends more.
fn load_sessions(bot: &Bot, config: &Config, recommended: u32) -> Vec<Option<ShardSession>> {
	let sessions = config.snapshot.as_deref().and_then(|path| {
		snapshot::load(path, &bot.store)
			.inspect_err(|error| tracing::warn!(%error, "could not read the snapshot"))
			.ok()
			.flatten()
	});
	match sessions {
		Some(Sessions { shards }) if shards.len() >= recommended as usize => shards,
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
	let sender = shard.sender();
	loop {
		let event = tokio::select! {
			_ = stopping.wait_for(|stopping| *stopping) => break,
			event = shard.next_event(EVENTS) => event,
		};
		match event {
			Some(Ok(event)) => {
				if let Event::Ready(_) | Event::Resumed = event {
					tracing::info!(shard = number, event = ?event.kind(), "connected");
				}
				bot.handle(&event, &sender);
			}
			// The shard reconnects by itself.
			Some(Err(error)) => tracing::warn!(shard = number, %error, "gateway error"),
			None => {
				tracing::error!(shard = number, "Discord closed the shard for good");
				return (number, None);
			}
		}
	}

	shard.close(CloseFrame::RESUME);
	let drain = async {
		while let Some(event) = shard.next_event(EVENTS).await {
			match event {
				Ok(Event::GatewayClose(_)) => break,
				Ok(event) => bot.handle(&event, &sender),
				Err(_) => {}
			}
		}
	};
	if time::timeout(SHUTDOWN, drain).await.is_err() {
		tracing::warn!(shard = number, "the shard took too long to close");
	}
	let session = shard.session().cloned().zip(shard.resume_url().map(ToOwned::to_owned));
	(number, session.map(|(session, resume_url)| ShardSession { session, resume_url }))
}
