//! The slash commands. Discord decides who can use each, starting from the
//! permission in its definition.

mod automod;
mod case;
mod conf;
mod dehoist;
mod info;
mod lockdown;
mod moderation;
mod note;
mod options;
mod prune;
mod public_roles;
mod roles;
mod slowmode;
mod twitch;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, bail};
use options::Options;
use reqwest::{
	StatusCode,
	header::{CONTENT_TYPE, RETRY_AFTER, USER_AGENT},
};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::time::{sleep, timeout};
use twilight_model::{
	application::{
		command::{Command, CommandOptionChoice, CommandOptionChoiceValue, CommandType},
		interaction::{Interaction, InteractionContextType, InteractionData, InteractionType},
	},
	channel::{
		ChannelType,
		message::{AllowedMentions, Component, MessageFlags},
	},
	guild::Permissions,
	http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
	id::{
		Id,
		marker::{ApplicationMarker, ChannelMarker, GuildMarker, InteractionMarker, RoleMarker},
	},
	user::User,
};
use twilight_util::builder::command::{BooleanBuilder, CommandBuilder};

use crate::{
	bot::Bot,
	render::{commands as render, plain_card, shorten},
};

/// How long the first answer can take. Discord waits three seconds.
const ANSWER: Duration = Duration::from_secs(5);
pub const AGENT: &str = concat!("DiscordBot (https://github.com/skyra-project/skyra, ", env!("CARGO_PKG_VERSION"), ")");

/// How long the buttons of a message work.
const BUTTONS: time::Duration = time::Duration::minutes(15);

/// Why a command stops.
pub enum Failure {
	/// The text for whoever used the command.
	Told(String),
	Unexpected(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Failure {
	fn from(error: E) -> Self {
		Self::Unexpected(error.into())
	}
}

type Result<T = (), E = Failure> = std::result::Result<T, E>;

/// What a menu shows for a choice, and its value.
type Choice = (String, String);

/// The most choices that Discord shows, and the longest one.
const CHOICES: usize = 25;
const CHOICE: usize = 100;

/// Every command, as Discord has to know it, with its category on the website.
pub fn definitions() -> Vec<(&'static str, Command)> {
	let mut commands = moderation::definitions().into_iter().map(|command| ("Moderation", command)).collect::<Vec<_>>();
	commands.push(("Moderation", case::definition()));
	commands.push(("Moderation", dehoist::definition()));
	commands.push(("Moderation", note::definition()));
	commands.push(("Moderation", lockdown::definition()));
	commands.push(("Moderation", prune::definition()));
	commands.push(("Moderation", slowmode::definition()));
	commands.push(("Management", conf::definition()));
	commands.extend(automod::definitions().into_iter().map(|command| ("Management", command)));
	commands.extend(roles::definitions().into_iter().map(|command| ("Management", command)));
	commands.push(("Management", public_roles::definition()));
	commands.extend(info::definitions());
	commands.push(("Twitch", twitch::definition()));
	commands.push((
		"Moderation",
		CommandBuilder::new(
			"moderation-dm",
			"Choose whether you get a direct message when you are moderated.",
			CommandType::ChatInput,
		)
		.contexts([InteractionContextType::Guild, InteractionContextType::BotDm])
		.option(BooleanBuilder::new("enabled", "Whether to receive the direct messages.").required(true))
		.build(),
	));
	commands
}

fn guild_command(name: &str, description: &str, permissions: Permissions) -> CommandBuilder {
	CommandBuilder::new(name, description, CommandType::ChatInput)
		.contexts([InteractionContextType::Guild])
		.default_member_permissions(permissions)
}

/// How a command was answered so far.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Reply {
	None,
	/// Discord shows that Skyra is thinking.
	Deferred {
		public: bool,
	},
	Done,
}

/// Who used a command, where, and how to answer.
pub struct Invocation {
	bot: Arc<Bot>,
	application: Id<ApplicationMarker>,
	id: Id<InteractionMarker>,
	token: String,
	guild: Option<Id<GuildMarker>>,
	channel: Option<Id<ChannelMarker>>,
	user: User,
	/// The roles in the guild.
	roles: Vec<Id<RoleMarker>>,
	/// In the channel.
	permissions: Permissions,
	reply: Reply,
	/// Whether the answer changes a card, which cannot become plain text.
	is_card: bool,
	/// Whether the member still sees that the answer takes a moment.
	is_deferred: bool,
}

/// What Skyra answers.
pub struct Answer {
	pub content: Content,
	pub public: bool,
}

pub enum Content {
	Text(String),
	Card(Vec<Component>),
}

impl Answer {
	pub fn text(text: String) -> Self {
		Self { content: Content::Text(text), public: false }
	}

	pub fn card(components: Vec<Component>) -> Self {
		Self { content: Content::Card(components), public: false }
	}

	pub fn public(self, public: bool) -> Self {
		Self { public, ..self }
	}

	fn flags(&self) -> MessageFlags {
		let mut flags = MessageFlags::empty();
		flags.set(MessageFlags::EPHEMERAL, !self.public);
		flags.set(MessageFlags::IS_COMPONENTS_V2, matches!(self.content, Content::Card(_)));
		flags
	}
}

impl Invocation {
	fn guild(&self) -> Result<Id<GuildMarker>> {
		Ok(self.guild.context("a guild command ran outside of a guild")?)
	}

	/// Checks what Skyra needs in a channel.
	fn check_own_permissions(&self, channel: Id<ChannelMarker>, needed: Permissions) -> Result {
		let has = self
			.bot
			.store
			.read(self.guild()?, |guild| guild.permissions_in(self.bot.me, &guild.me.as_ref()?.roles, channel));
		// In these, nothing else works without it.
		let kind =
			self.bot.store.read(self.guild()?, |guild| guild.permission_channel(channel).map(|channel| channel.kind));
		let has_voice = matches!(kind.flatten(), Some(ChannelType::GuildVoice | ChannelType::GuildStageVoice));
		let needed = if has_voice { needed | Permissions::CONNECT } else { needed };
		match needed - has.flatten().unwrap_or(needed) {
			missing if missing.is_empty() => Ok(()),
			missing => Err(Failure::Told(render::lacks(missing, channel))),
		}
	}

	/// Shows that the answer takes a moment. Discord waits three seconds.
	async fn defer(&mut self, public: bool) -> Result {
		let flags = if public { MessageFlags::empty() } else { MessageFlags::EPHEMERAL };
		let data = InteractionResponseData { flags: Some(flags), ..InteractionResponseData::default() };
		self.respond(InteractionResponseType::DeferredChannelMessageWithSource, Some(data)).await?;
		self.reply = Reply::Deferred { public };
		self.is_deferred = true;
		Ok(())
	}

	/// Keeps the message that a button is on until the answer changes it.
	async fn defer_update(&mut self) -> Result {
		self.respond(InteractionResponseType::DeferredUpdateMessage, None).await?;
		(self.reply, self.is_card) = (Reply::Deferred { public: false }, true);
		Ok(())
	}

	async fn answer(&mut self, mut answer: Answer) -> Result {
		if let Content::Text(text) = &mut answer.content
			&& self.is_card
		{
			answer.content = Content::Card(plain_card(std::mem::take(text)));
		}
		let client = self.bot.http.interaction(self.application);
		if let Reply::Deferred { public } = self.reply {
			if public && !answer.public {
				// Only a new message can be for one person.
				client.delete_response(&self.token).await?;
				self.is_deferred = false;
				self.reply = Reply::Done;
				let request = client.create_followup(&self.token).flags(answer.flags());
				match &answer.content {
					Content::Text(text) => request.content(text).await?,
					Content::Card(components) => request.components(components).await?,
				};
			} else {
				self.reply = Reply::Done;
				let request = client.update_response(&self.token);
				match &answer.content {
					Content::Text(text) => request.content(Some(text)).await?,
					Content::Card(components) => {
						request.flags(MessageFlags::IS_COMPONENTS_V2).components(Some(components)).await?
					}
				};
				self.is_deferred = false;
			}
			return Ok(());
		}
		self.reply = Reply::Done;
		self.respond(InteractionResponseType::ChannelMessageWithSource, Some(data(answer))).await
	}

	/// Shows how far something is, before the answer. It only works once it is
	/// deferred, and does not have to.
	async fn report(&self, text: &str) {
		let client = self.bot.http.interaction(self.application);
		if let Err(error) = client.update_response(&self.token).content(Some(text)).await {
			tracing::debug!(%error, "could not show the progress of a command");
		}
	}

	/// Shows a menu while the member writes an option.
	async fn suggest(&self, choices: Vec<Choice>) -> Result {
		// A value cannot be cut.
		let choices = choices.into_iter().filter(|(_, value)| value.encode_utf16().count() <= CHOICE).take(CHOICES);
		let choices = choices.map(|(name, value)| CommandOptionChoice {
			name: shorten(&name, CHOICE),
			name_localizations: None,
			value: CommandOptionChoiceValue::String(value),
		});
		let data = InteractionResponseData { choices: Some(choices.collect()), ..InteractionResponseData::default() };
		self.respond(InteractionResponseType::ApplicationCommandAutocompleteResult, Some(data)).await
	}

	/// Changes the message that a button is on.
	async fn update(&mut self, components: Vec<Component>) -> Result {
		self.reply = Reply::Done;
		let data = InteractionResponseData {
			allowed_mentions: Some(AllowedMentions::default()),
			components: Some(components),
			..InteractionResponseData::default()
		};
		self.respond(InteractionResponseType::UpdateMessage, Some(data)).await
	}

	/// The first answer. The library would send them one at a time, although
	/// Discord neither counts them nor waits for long.
	async fn respond(&self, kind: InteractionResponseType, data: Option<InteractionResponseData>) -> Result {
		let url = format!("{}/{}/{}/callback", self.bot.answers, self.id, self.token);
		let body = serde_json::to_vec(&InteractionResponse { kind, data }).context("could not write an answer")?;
		let respond = async {
			loop {
				let request =
					self.bot.web.post(&url).header(USER_AGENT, AGENT).header(CONTENT_TYPE, "application/json");
				// The address has the token.
				let response = request.body(body.clone()).send().await.map_err(reqwest::Error::without_url)?;
				let status = response.status();
				if status == StatusCode::TOO_MANY_REQUESTS {
					let wait =
						response.headers().get(RETRY_AFTER).and_then(|wait| wait.to_str().ok()?.parse::<u64>().ok());
					sleep(Duration::from_secs(wait.unwrap_or(1).max(1))).await;
					continue;
				}
				if !status.is_success() {
					let error = response.bytes().await.map_err(reqwest::Error::without_url)?;
					let code = serde_json::from_slice::<Value>(&error).ok().and_then(|error| error["code"].as_u64());
					bail!("Discord refused it: {status}, code {}", code.unwrap_or_default());
				}
				return Ok(());
			}
		};
		Ok(timeout(ANSWER, respond).await.context("Discord did not take an answer in time")??)
	}
}

fn data(answer: Answer) -> InteractionResponseData {
	let mut data = InteractionResponseData {
		allowed_mentions: Some(AllowedMentions::default()),
		flags: Some(answer.flags()),
		..InteractionResponseData::default()
	};
	match answer.content {
		Content::Text(text) => data.content = Some(text),
		Content::Card(components) => data.components = Some(components),
	}
	data
}

impl Bot {
	/// Runs a command on another task. Called on the shard's task.
	pub fn interact(self: &Arc<Self>, interaction: &Interaction) {
		let (bot, interaction) = (Arc::clone(self), interaction.clone());
		self.tasks.spawn(async move {
			let Some(user) = interaction.author().cloned() else { return };
			let mut invocation = Invocation {
				bot,
				application: interaction.application_id,
				id: interaction.id,
				token: interaction.token.clone(),
				guild: interaction.guild_id,
				channel: interaction.channel.as_ref().map(|channel| channel.id),
				user,
				roles: interaction.member.as_ref().map(|member| member.roles.clone()).unwrap_or_default(),
				permissions: interaction
					.member
					.as_ref()
					.and_then(|member| member.permissions)
					.unwrap_or(Permissions::empty()),
				reply: Reply::None,
				is_card: false,
				is_deferred: false,
			};
			let name = match &interaction.data {
				Some(InteractionData::ApplicationCommand(data)) => data.name.clone(),
				Some(InteractionData::MessageComponent(data)) => {
					data.custom_id.split(':').next().unwrap_or_default().to_owned()
				}
				_ => return,
			};
			let failure = match run(&mut invocation, interaction).await {
				Ok(()) => return,
				Err(failure) => failure,
			};
			let text = match failure {
				Failure::Told(text) => text,
				Failure::Unexpected(error) => {
					tracing::error!(command = name, error = format!("{error:#}"), "a command failed");
					render::unexpected()
				}
			};
			// An answer that Discord refused leaves the member waiting.
			if invocation.reply == Reply::Done && invocation.is_deferred {
				invocation.reply = Reply::Deferred { public: false };
			}
			if invocation.reply != Reply::Done
				&& let Err(Failure::Unexpected(error)) = invocation.answer(Answer::text(text)).await
			{
				tracing::warn!(command = name, error = format!("{error:#}"), "could not answer a command");
			}
		});
	}
}

async fn run(invocation: &mut Invocation, interaction: Interaction) -> Result {
	match (interaction.kind, interaction.data) {
		(InteractionType::ApplicationCommand, Some(InteractionData::ApplicationCommand(data))) => {
			let name = data.name.clone();
			let options = Options::new(*data);
			match &*name {
				"avatar" => info::avatar(invocation, &options).await,
				"case" => case::run(invocation, &options).await,
				"conf" => conf::run(invocation, &options).await,
				"dehoist" => dehoist::run(invocation).await,
				"guild-info" => info::guild(invocation).await,
				"info" => info::skyra(invocation).await,
				"lockdown" => lockdown::run(invocation, &options).await,
				"note" => note::run(invocation, &options).await,
				"permissions" | info::INSPECT => info::permissions(invocation, &options).await,
				"prune" => prune::run(invocation, &options).await,
				"reaction-roles" => roles::reaction_roles(invocation, &options).await,
				"role-info" => info::role(invocation, &options).await,
				"role-sets" => roles::role_sets(invocation, &options).await,
				"roles" => public_roles::run(invocation, &options).await,
				"setup" => roles::setup(invocation, &options).await,
				"sticky-roles" => roles::sticky_roles(invocation, &options).await,
				"slowmode" => slowmode::run(invocation, &options).await,
				"moderation-dm" => moderation_dm(invocation, &options).await,
				"twitch" => twitch::run(invocation, &options).await,
				"whois" | info::GET_INFORMATION => info::whois(invocation, &options).await,
				_ => match name.strip_prefix("automod-") {
					Some(filter) => automod::run(invocation, filter, &options).await,
					None => moderation::run(invocation, &name, &options).await,
				},
			}
		}
		(InteractionType::ApplicationCommandAutocomplete, Some(InteractionData::ApplicationCommand(data))) => {
			// There is no way to tell the member about a failure.
			invocation.reply = Reply::Done;
			let name = data.name.clone();
			let options = Options::new(*data);
			let choices = match &*name {
				"automod-words" => automod::complete(invocation, &options).await?,
				"conf" => conf::complete(invocation, &options).await?,
				"roles" => public_roles::complete(invocation, &options).await?,
				"reaction-roles" | "role-sets" => roles::complete(invocation, &name, &options).await?,
				_ => Vec::new(),
			};
			invocation.suggest(choices).await
		}
		(InteractionType::MessageComponent, Some(InteractionData::MessageComponent(data))) => {
			let message = interaction.message.context("a component has no message")?;
			let sent_at = OffsetDateTime::from_unix_timestamp(message.timestamp.as_secs())?;
			if OffsetDateTime::now_utc() - sent_at > BUTTONS {
				return Err(Failure::Told(render::expired()));
			}
			match data.custom_id.split_once(':') {
				Some(("case", id)) => case::press(invocation, id, &data.values).await,
				Some(("lockdown", id)) => lockdown::press(invocation, id).await,
				Some(("reaction-roles", id)) => roles::press(invocation, id).await,
				_ => Err(Failure::Told(render::expired())),
			}
		}
		_ => Ok(()),
	}
}

async fn moderation_dm(invocation: &mut Invocation, options: &Options) -> Result {
	let enabled = options.boolean("enabled").context("a required option is missing")?;
	invocation.bot.database.set_moderation_dm(invocation.user.id, enabled).await?;
	invocation.answer(Answer::text(render::moderation_dm(enabled))).await
}
