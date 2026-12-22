use std::{env, path::PathBuf};

use anyhow::{Context, Result};

/// What the process reads from its environment.
pub struct Config {
	pub token: String,
	/// Where a stopping process leaves what the next one needs to resume. Without
	/// it, every start connects from scratch.
	pub snapshot: Option<PathBuf>,
	/// A plain HTTP server that stands in for Discord's API, for tests.
	pub api_proxy: Option<String>,
	/// A WebSocket server that stands in for Discord's gateway, for tests.
	pub gateway_proxy: Option<String>,
}

impl Config {
	pub fn from_env() -> Result<Self> {
		Ok(Self {
			token: required("DISCORD_TOKEN")?,
			snapshot: optional("SNAPSHOT_PATH").map(Into::into),
			api_proxy: optional("DISCORD_API_PROXY"),
			gateway_proxy: optional("DISCORD_GATEWAY_PROXY"),
		})
	}
}

pub fn database_url() -> Result<String> {
	required("DATABASE_URL")
}

fn optional(name: &str) -> Option<String> {
	env::var(name).ok().filter(|value| !value.is_empty())
}

fn required(name: &str) -> Result<String> {
	optional(name).with_context(|| format!("{name} is not set"))
}
