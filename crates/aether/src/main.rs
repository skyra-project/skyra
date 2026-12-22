mod bot;
mod config;
mod gateway;
mod snapshot;

use std::sync::Arc;

use aether_db::{Database, SettingsStore};
use aether_store::Store;
use anyhow::{Context, Result};
use bot::Bot;
use config::Config;
use tokio::signal;
use tracing_subscriber::EnvFilter;
use twilight_http::Client;

#[tokio::main]
async fn main() -> Result<()> {
	let filter =
		EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx::postgres::notice=warn"));
	tracing_subscriber::fmt().with_env_filter(filter).init();
	// Only fails when there is one already.
	_ = rustls::crypto::aws_lc_rs::default_provider().install_default();

	let config = Config::from_env()?;
	let database = Database::connect(&config.database_url).await.context("could not connect to the database")?;
	database.migrate().await.context("could not migrate the database")?;

	let mut http = Client::builder().token(config.token.clone());
	if let Some(url) = &config.api_proxy {
		http = http.proxy(url.clone(), true);
	}
	let http = http.build();
	let me = http.current_user().await?.model().await?;

	let bot = Arc::new(Bot { http, settings: SettingsStore::new(database), store: Store::new(me.id) });
	gateway::run(bot, &config, shutdown()).await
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
