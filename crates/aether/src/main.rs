mod access;
mod api;
mod audit;
mod automod;
mod bot;
mod by_hand;
mod cleanup;
mod commands;
mod config;
mod gateway;
mod lockdown;
mod logs;
mod members;
mod moderation;
mod render;
mod roles;
mod settings;
mod snapshot;
mod timed;

use std::sync::Arc;

use aether_db::Database;
use anyhow::{Context, Result, bail, ensure};
use bot::Bot;
use config::Config;
use tokio::{net::TcpListener, signal};
use tracing_subscriber::EnvFilter;
use twilight_http::Client;
use twilight_model::{
	channel::message::AllowedMentions,
	id::{Id, marker::ApplicationMarker},
};

/// Runs the bot, changes the database with `aether migrate`, or tells Discord
/// about the commands with `aether register <application ID>`.
#[tokio::main]
async fn main() -> Result<()> {
	let filter =
		EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx::postgres::notice=warn"));
	tracing_subscriber::fmt().with_env_filter(filter).init();
	// Only fails when there is one already.
	_ = rustls::crypto::aws_lc_rs::default_provider().install_default();

	match std::env::args().nth(1).as_deref() {
		None => {}
		Some("migrate") => return connect().await?.migrate().await.context("could not migrate the database"),
		Some("register") => {
			let id = std::env::args().nth(2).context("use `aether register <application ID>`")?;
			let id = id.parse().context("the application ID is not an ID")?;
			return register(&client(&Config::from_env()?), id).await;
		}
		Some(command) => bail!("{command} is not a command"),
	}
	let config = Config::from_env()?;
	let database = connect().await?;
	ensure!(database.is_migrated().await?, "run `aether migrate` first, but only on a database that no other bot uses");
	let http = client(&config);
	let me = http.current_user().await?.model().await?;

	let bot = Bot::new(me.id, http, database);
	if let Some(config) = &config.api {
		let listener = TcpListener::bind(config.address).await.context("could not listen on API_ADDRESS")?;
		let router = api::router(Arc::clone(&bot), config.secret.clone());
		tokio::spawn(async move { axum::serve(listener, router).await });
	}
	gateway::run(bot, &config, shutdown()).await
}

async fn connect() -> Result<Database> {
	Database::connect(&config::database_url()?).await.context("could not connect to the database")
}

fn client(config: &Config) -> Client {
	// Nobody is mentioned unless a message says so.
	let http = Client::builder().token(config.token.clone()).default_allowed_mentions(AllowedMentions::default());
	match &config.api_proxy {
		Some(url) => http.proxy(url.clone(), true).build(),
		None => http.build(),
	}
}

/// Replaces every command that the application has. The ID has to be given, so
/// that a wrong token does not change another bot.
async fn register(http: &Client, id: Id<ApplicationMarker>) -> Result<()> {
	let application = http.current_user_application().await?.model().await?;
	ensure!(application.id == id, "the token belongs to {} ({}), not to {id}", application.name, application.id);
	let commands = commands::definitions().into_iter().map(|(_, command)| command).collect::<Vec<_>>();
	http.interaction(id).set_global_commands(&commands).await?;
	tracing::info!(application = application.name, count = commands.len(), "registered the commands");
	Ok(())
}

/// Completes when the process is asked to stop.
async fn shutdown() {
	let interrupt = async { signal::ctrl_c().await.expect("the signal handler is installed once") };
	#[cfg(unix)]
	{
		let mut terminate =
			signal::unix::signal(signal::unix::SignalKind::terminate()).expect("the signal handler is installed once");
		tokio::select! {
			() = interrupt => {}
			_ = terminate.recv() => {}
		}
	}
	#[cfg(not(unix))]
	interrupt.await;
}
