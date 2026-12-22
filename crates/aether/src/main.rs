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
mod names;
mod render;
mod roles;
mod server;
mod settings;
mod snapshot;
mod timed;
mod twitch;

use std::{sync::Arc, time::Duration};

use aether_db::{Database, Owner};
use anyhow::{Context, Result, bail, ensure};
use bot::Bot;
use config::Config;
use tokio::{net::TcpListener, signal};
use tracing_subscriber::EnvFilter;
use twilight_http::{Client, client::ClientBuilder};
use twilight_model::{
	channel::message::AllowedMentions,
	id::{Id, marker::ApplicationMarker},
	oauth::Application,
};

/// How long a request of the website can take. Skyra may have to wait for Discord.
const API_LIMIT: Duration = Duration::from_secs(60);
/// How long a message of Twitch can take. She answers before she does anything.
const TWITCH_LIMIT: Duration = Duration::from_secs(10);

/// Runs the bot, changes the database with `aether migrate`, gives its data to
/// an application with `aether adopt <application ID>`, or tells Discord about
/// the commands with `aether register <application ID>`.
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
		Some(command @ ("adopt" | "register")) => {
			let id = std::env::args().nth(2).with_context(|| format!("use `aether {command} <application ID>`"))?;
			let http = client(&Config::from_env()?);
			let application = application(&http, id.parse().context("the application ID is not an ID")?).await?;
			return if command == "adopt" { adopt(&application).await } else { register(&http, &application).await };
		}
		Some(command) => bail!("{command} is not a command"),
	}
	// From the start, as a container ignores what nothing listens to.
	let shutdown = tokio::spawn(shutdown());
	let stop = async { shutdown.await.expect("waiting for a signal does not panic") };
	tokio::pin!(stop);
	let (bot, config) = tokio::select! {
		started = start() => started?,
		() = &mut stop => return Ok(()),
	};
	gateway::run(bot, &config, stop).await
}

/// Checks everything and starts what the website and Twitch talk to.
async fn start() -> Result<(Arc<Bot>, Config)> {
	let mut config = Config::from_env()?;
	let database = connect().await?;
	ensure!(database.is_migrated().await?, "run `aether migrate` first, but only on a database that no other bot uses");
	let http = client(&config);
	let me = http.current_user().await?.model().await?;
	let application = http.current_user_application().await?.model().await?;
	check_owner(&database, &application).await?;

	let bot =
		Bot::new(me.id, http, invites_client(&config), database, config.twitch.take(), config.api_proxy.as_deref());
	if let Some(config) = &config.api {
		let listener = TcpListener::bind(config.address).await.context("could not listen on API_ADDRESS")?;
		let router = api::router(Arc::clone(&bot), config.secret.clone());
		tokio::spawn(server::serve(listener, router, API_LIMIT));
	}
	if let Some(address) = config.twitch_address {
		let listener = TcpListener::bind(address).await.context("could not listen on TWITCH_EVENT_SUB_ADDRESS")?;
		let router = twitch::router(Arc::clone(&bot));
		tokio::spawn(server::serve(listener, router, TWITCH_LIMIT));
	}
	Ok((bot, config))
}

async fn connect() -> Result<Database> {
	Database::connect(&config::database_url()?).await.context("could not connect to the database")
}

fn client(config: &Config) -> Client {
	build(config, Client::builder())
}

/// Automod limits these requests itself, and a message cannot wait for long.
fn invites_client(config: &Config) -> Client {
	build(config, Client::builder().ratelimiter(None).timeout(Duration::from_secs(5)))
}

fn build(config: &Config, builder: ClientBuilder) -> Client {
	// Nobody is mentioned unless a message says so.
	let http = builder.token(config.token.clone()).default_allowed_mentions(AllowedMentions::default());
	match &config.api_proxy {
		Some(url) => http.proxy(url.clone(), true).build(),
		None => http.build(),
	}
}

/// The application of the token. The ID has to be given, so that a wrong token
/// does not change another bot.
async fn application(http: &Client, id: Id<ApplicationMarker>) -> Result<Application> {
	let application = http.current_user_application().await?.model().await?;
	ensure!(application.id == id, "the token belongs to {} ({}), not to {id}", application.name, application.id);
	Ok(application)
}

/// Another application is in other servers, so it would delete almost everything
/// as the data of servers it left.
async fn check_owner(database: &Database, application: &Application) -> Result<()> {
	let Application { id, name, .. } = application;
	match database.owner().await? {
		Owner::Application(owner) if owner == *id => Ok(()),
		Owner::Application(owner) => bail!(
			"the database belongs to the application {owner}, but the token to {name} ({id}). Check both, and only run \
			`aether adopt {id}` if {name} should take over the data"
		),
		Owner::Unknown => bail!(
			"the database has the data of a bot, but not of which one, and the token belongs to {name} ({id}). If the \
			data is of {name}, run `aether adopt {id}`"
		),
		Owner::Nobody => Ok(database.set_owner(*id).await?),
	}
}

/// Gives the data to an application.
async fn adopt(application: &Application) -> Result<()> {
	let database = connect().await?;
	ensure!(database.is_migrated().await?, "run `aether migrate` first");
	database.set_owner(application.id).await?;
	tracing::info!(application = application.name, "the database belongs to it now");
	Ok(())
}

/// Replaces every command that the application has.
async fn register(http: &Client, application: &Application) -> Result<()> {
	let commands = commands::definitions().into_iter().map(|(_, command)| command).collect::<Vec<_>>();
	http.interaction(application.id).set_global_commands(&commands).await?;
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
