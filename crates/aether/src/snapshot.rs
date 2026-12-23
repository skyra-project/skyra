//! What a stopping process leaves for the next one, so that it can resume its
//! gateway sessions and receive the events it missed. It has no members,
//! voice states or messages: those are requested again or lost.

use std::{
	fs::{self, File, OpenOptions},
	io::{BufRead, BufReader, BufWriter, Write},
	path::Path,
};

use aether_store::{Guild, Store};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use twilight_gateway::Session;

#[derive(Debug, Deserialize, Serialize)]
pub struct Sessions {
	/// What the sessions receive. A resumed session keeps its intents.
	pub intents: u64,
	/// The session of each shard. `None` when it had none to resume.
	pub shards: Vec<Option<ShardSession>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ShardSession {
	pub session: Session,
	/// `None` after a failed connection. The usual address works too.
	pub resume_url: Option<String>,
}

/// Writes the sessions on the first line, and a guild on each of the others.
pub fn save(path: &Path, sessions: &Sessions, store: &Store) -> Result<()> {
	let partial = path.with_extension("partial");
	let mut options = OpenOptions::new();
	options.write(true).create(true).truncate(true);
	#[cfg(unix)]
	std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

	let mut file = BufWriter::new(options.open(&partial)?);
	serde_json::to_writer(&mut file, sessions)?;
	for id in store.guild_ids() {
		file.write_all(b"\n")?;
		store.read(id, |guild| serde_json::to_writer(&mut file, guild)).transpose()?;
	}
	file.into_inner()?.sync_all()?;
	// A process killed while writing leaves no snapshot.
	fs::rename(partial, path)?;
	Ok(())
}

/// Reads the snapshot into the store and deletes it, as it is only good once.
pub fn load(path: &Path, store: &Store) -> Result<Option<Sessions>> {
	if !path.exists() {
		return Ok(None);
	}
	let file = File::open(path)?;
	fs::remove_file(path)?;

	let mut lines = BufReader::new(file).lines();
	let sessions = serde_json::from_str(&lines.next().context("the snapshot is empty")??)?;
	let guilds = lines.map(|line| Ok(serde_json::from_str(&line?)?)).collect::<Result<Vec<Guild>>>()?;
	for guild in guilds {
		store.restore(guild);
	}
	Ok(Some(sessions))
}
