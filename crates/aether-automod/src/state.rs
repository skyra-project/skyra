use std::{
	collections::{BTreeSet, HashMap, VecDeque},
	hash::{BuildHasher, RandomState},
	ops::Range,
	sync::Arc,
};

use aether_db::{GuildSettings, settings::List};
use parking_lot::Mutex;
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, GuildMarker, MessageMarker, UserMarker},
};
use word_match::{DEFAULT_BUDGET, Mode, WordSet};

use crate::{
	Filter, HardAction, Infraction, Invite, Mentions, Message, Punishment, Report, SoftAction, Source, Threshold,
	filters, invites, links,
	rule::{MESSAGE_FILTERS, Rule},
};

type GuildId = Id<GuildMarker>;
type UserId = Id<UserMarker>;

/// How many flagged messages a guild remembers, to not punish their edits again.
const FLAGGED: usize = 256;

/// The filters, with what they have to remember between messages. Times are in
/// Unix milliseconds.
#[derive(Debug, Default)]
pub struct Automod {
	guilds: Mutex<HashMap<GuildId, Guild>>,
	/// Has a random key, so the hashes of short messages cannot be looked up.
	hasher: RandomState,
}

#[derive(Debug, Default)]
struct Guild {
	points: HashMap<Filter, Points>,
	mentions: HashMap<UserId, Budget>,
	/// The hashes of each channel's latest messages, newest first.
	latest: HashMap<Id<ChannelMarker>, VecDeque<(Id<MessageMarker>, u64)>>,
	flagged: BTreeSet<(Id<MessageMarker>, u8)>,
	words: Option<(List<Box<str>>, Arc<WordSet>)>,
}

/// The points of a filter, oldest first, with when each one expires.
#[derive(Debug, Default)]
struct Points(VecDeque<(UserId, u64)>);

/// The mentions a member spent, all of which come back at once.
#[derive(Clone, Copy, Debug)]
struct Budget {
	spent: u32,
	resets_at: u64,
}

impl Automod {
	/// Checks a message with every filter but the one for invites, which have
	/// to be resolved first. See [`pending_invites`].
	///
	/// [`pending_invites`]: Self::pending_invites
	pub fn check(&self, guild: GuildId, settings: &GuildSettings, message: &Message, now: u64) -> Report {
		let mut report = Report::default();
		if !message.edited {
			report.infractions.extend(self.check_mentions(guild, settings, &message.source, message.mentions, now));
		}

		for filter in MESSAGE_FILTERS {
			let rule = Rule::of(settings, filter);
			if !rule.applies(settings, &message.source) {
				continue;
			}

			let mut words = Vec::new();
			let is_match = match filter {
				// They cannot be added in an edit.
				Filter::Attachments => message.attachments > 0 && !message.edited,
				Filter::Capitals => filters::capitals(message.content, settings),
				Filter::Emojis => {
					message.text().is_some_and(|text| filters::emojis(text, settings.selfmod_emojis_maximum))
				}
				Filter::Links => links::has_blocked(message.content, &settings.selfmod_links_allowed),
				Filter::Messages => self.is_repeated(guild, settings, message),
				Filter::Newlines => {
					message.text().is_some_and(|text| filters::newlines(text, settings.selfmod_newlines_maximum))
				}
				Filter::Spoilers => {
					message.text().is_some_and(|text| filters::spoilers(text, settings.selfmod_spoilers_maximum))
				}
				Filter::Words => match self.find_words(guild, settings, message) {
					Some(found) => {
						words = found;
						!words.is_empty()
					}
					None => {
						report.words_timed_out = true;
						false
					}
				},
				Filter::Invites | Filter::Mentions | Filter::Reactions => false,
			};
			if is_match {
				report.infractions.extend(self.flag(guild, filter, rule, message, words, now));
			}
		}
		report
	}

	/// The invites that decide whether the message is allowed. Resolve the
	/// official ones, and call [`check_invites`](Self::check_invites) if any is
	/// blocked.
	pub fn pending_invites(settings: &GuildSettings, message: &Message) -> Vec<Invite> {
		if !Rule::of(settings, Filter::Invites).applies(settings, &message.source) {
			return Vec::new();
		}
		invites::find(message.content, &settings.selfmod_invites_ignored_codes)
	}

	/// Reports a message that has a blocked invite.
	pub fn check_invites(
		&self,
		guild: GuildId,
		settings: &GuildSettings,
		message: &Message,
		now: u64,
	) -> Option<Infraction> {
		self.flag(guild, Filter::Invites, Rule::of(settings, Filter::Invites), message, Vec::new(), now)
	}

	/// Checks a reaction of a member who is neither a bot nor a moderator. The
	/// emoji is written as the settings have it.
	pub fn check_reaction(
		&self,
		guild: GuildId,
		settings: &GuildSettings,
		source: &Source,
		emoji: &str,
		now: u64,
	) -> Option<Infraction> {
		let rule = Rule::of(settings, Filter::Reactions);
		let is_blocked = settings.selfmod_reactions_blocked.iter().any(|blocked| **blocked == *emoji);
		if !is_blocked
			|| settings.channels_ignore_reaction_add.contains(&source.channel)
			|| !rule.applies(settings, source)
		{
			return None;
		}
		let hard = self.guilds.lock().entry(guild).or_default().punish(Filter::Reactions, rule, source.author, now);
		Some(Infraction { filter: Filter::Reactions, soft: rule.soft_action(), hard, words: Vec::new() })
	}

	/// Forgets a guild Skyra left.
	pub fn evict(&self, guild: GuildId) {
		self.guilds.lock().remove(&guild);
	}

	/// Forgets a deleted channel.
	pub fn evict_channel(&self, guild: GuildId, channel: Id<ChannelMarker>) {
		if let Some(guild) = self.guilds.lock().get_mut(&guild) {
			guild.latest.remove(&channel);
		}
	}

	fn check_mentions(
		&self,
		guild: GuildId,
		settings: &GuildSettings,
		source: &Source,
		mentions: Mentions,
		now: u64,
	) -> Option<Infraction> {
		let points = mentions.users + mentions.roles * 2 + if mentions.everyone { 5 } else { 0 };
		if points == 0
			|| !settings.no_mention_spam_enabled
			|| settings.selfmod_ignored_channels.contains(&source.channel)
		{
			return None;
		}

		let maximum = u32::try_from(settings.no_mention_spam_mentions_allowed).unwrap_or(0);
		let period = u64::try_from(settings.no_mention_spam_time_period).unwrap_or(0) * 1000;
		let mut guilds = self.guilds.lock();
		let budgets = &mut guilds.entry(guild).or_default().mentions;
		budgets.retain(|_, budget| budget.resets_at > now);
		let budget = budgets.entry(source.author).or_insert(Budget { spent: 0, resets_at: 0 });
		// Each mention restarts the period, so a slow spammer runs out too.
		*budget = Budget { spent: budget.spent + points, resets_at: now + period };
		let spent = budget.spent;

		let hard = (spent > maximum).then(|| {
			budgets.remove(&source.author);
			let threshold = Some(Threshold { points: spent, maximum });
			HardAction { punishment: Punishment::Ban, duration: None, threshold }
		});
		let is_close = settings.no_mention_spam_alerts && (maximum.saturating_sub(spent)) * 5 <= maximum;
		(hard.is_some() || is_close).then_some(Infraction {
			filter: Filter::Mentions,
			soft: SoftAction::ALERT,
			hard,
			words: Vec::new(),
		})
	}

	/// Whether the channel's latest messages have the same text too often. An
	/// edit replaces what the message had.
	fn is_repeated(&self, guild: GuildId, settings: &GuildSettings, message: &Message) -> bool {
		let maximum = usize::try_from(settings.selfmod_messages_maximum).unwrap_or(0);
		let Some(text) = message.text().filter(|_| maximum > 0) else {
			return false;
		};
		let hash = self.hasher.hash_one(text.to_lowercase());

		let mut guilds = self.guilds.lock();
		let latest = guilds.entry(guild).or_default().latest.entry(message.source.channel).or_default();
		match latest.iter_mut().find(|(id, _)| *id == message.id) {
			Some(entry) => entry.1 = hash,
			None => {
				latest.push_front((message.id, hash));
				latest.truncate(usize::try_from(settings.selfmod_messages_queue_size).unwrap_or(0).max(1));
			}
		}
		latest.iter().filter(|(_, other)| *other == hash).count() >= maximum
	}

	/// `None` when matching took too long.
	fn find_words(&self, guild: GuildId, settings: &GuildSettings, message: &Message) -> Option<Vec<Range<usize>>> {
		let list = &settings.selfmod_filter_raw;
		let Some(text) = message.text().filter(|_| !list.is_empty()) else {
			return Some(Vec::new());
		};
		let compiled = match self.guilds.lock().get(&guild).and_then(|guild| guild.words.as_ref()) {
			Some((compiled, set)) if compiled == list => Some(Arc::clone(set)),
			_ => None,
		};
		let set = compiled.unwrap_or_else(|| {
			// It takes a while, so the other guilds must not wait for it.
			let set = Arc::new(WordSet::compile(list.iter().map(|word| in_order(word)), Mode::V6, DEFAULT_BUDGET).set);
			self.guilds.lock().entry(guild).or_default().words = Some((list.clone(), Arc::clone(&set)));
			set
		});
		let found = set.find_all(text, 25).ok()?;
		Some(found.into_iter().map(|found| found.start as usize..found.end as usize).collect())
	}

	/// `None` when the filter already flagged the message before an edit.
	fn flag(
		&self,
		guild: GuildId,
		filter: Filter,
		rule: Rule,
		message: &Message,
		words: Vec<Range<usize>>,
		now: u64,
	) -> Option<Infraction> {
		let mut guilds = self.guilds.lock();
		let guild = guilds.entry(guild).or_default();
		if !guild.flagged.insert((message.id, filter as u8)) {
			return None;
		}
		if guild.flagged.len() > FLAGGED {
			guild.flagged.pop_first();
		}
		let hard = guild.punish(filter, rule, message.source.author, now);
		Some(Infraction { filter, soft: rule.soft_action(), hard, words })
	}
}

/// A blocked word with its ranges in order. New ones have to be, but a guild may
/// have an older `[z-a]`, which means `[a-z]`.
fn in_order(word: &str) -> String {
	let mut letters = word.chars().collect::<Vec<_>>();
	let mut index = 0;
	while let Some(start) = letters[index..].iter().position(|letter| *letter == '[').map(|start| index + start + 1) {
		let Some(end) = letters[start..].iter().position(|letter| *letter == ']').map(|end| start + end) else { break };
		index = start;
		while index + 2 < end {
			if letters[index + 1] == '-' {
				if letters[index] > letters[index + 2] {
					letters.swap(index, index + 2);
				}
				index += 3;
			} else {
				index += 1;
			}
		}
		index = end;
	}
	letters.into_iter().collect()
}

impl Guild {
	/// Adds a point, and returns the punishment if the member reached it.
	fn punish(&mut self, filter: Filter, rule: Rule, user: UserId, now: u64) -> Option<HardAction> {
		let (punishment, duration) = rule.punishment()?;
		let threshold = match rule.threshold() {
			None => None,
			Some((maximum, period)) => {
				let points = self.points.entry(filter).or_default().add(user, maximum, period, now)?;
				Some(Threshold { points, maximum })
			}
		};
		Some(HardAction { punishment, duration, threshold })
	}
}

impl Points {
	/// Returns the member's points once they reach the maximum, and clears them.
	fn add(&mut self, user: UserId, maximum: u32, period: u64, now: u64) -> Option<u32> {
		while self.0.front().is_some_and(|(_, expires_at)| *expires_at <= now) {
			self.0.pop_front();
		}
		self.0.push_back((user, now + period));
		let points = self.0.iter().filter(|(other, _)| *other == user).count() as u32;
		if points < maximum {
			return None;
		}
		self.0.retain(|(other, _)| *other != user);
		Some(points)
	}
}
