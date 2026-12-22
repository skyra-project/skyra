use std::{env, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result, ensure};

/// What the process reads from its environment.
pub struct Config {
	pub token: String,
	/// Where a stopping process leaves what the next one needs to resume. Without
	/// it, every start connects from scratch.
	pub snapshot: Option<PathBuf>,
	/// Without it, the website has no dashboard.
	pub api: Option<Api>,
	/// A plain HTTP server that stands in for Discord's API, for tests.
	pub api_proxy: Option<String>,
	/// A WebSocket server that stands in for Discord's gateway, for tests.
	pub gateway_proxy: Option<String>,
}

/// Where the website's server finds the API, and what it proves itself with.
pub struct Api {
	pub address: SocketAddr,
	pub secret: String,
}

impl Api {
	fn from_env() -> Result<Option<Self>> {
		let Some(address) = optional("API_ADDRESS") else { return Ok(None) };
		let address = address.parse().context("API_ADDRESS is not an address with a port")?;
		let secret = required("API_SECRET")?;
		// Whoever has it can act as any user.
		ensure!(secret.len() >= 32, "API_SECRET has less than 32 characters");
		Ok(Some(Self { address, secret }))
	}
}

impl Config {
	pub fn from_env() -> Result<Self> {
		Ok(Self {
			token: required("DISCORD_TOKEN")?,
			snapshot: optional("SNAPSHOT_PATH").map(Into::into),
			api: Api::from_env()?,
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
