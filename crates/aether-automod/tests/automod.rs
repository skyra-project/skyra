use aether_automod::{
	Automod, Filter, HardAction, InviteTarget, Mentions, Message, Punishment, SoftAction, Source, Threshold, replace,
};
use aether_db::GuildSettings;
use twilight_model::id::{Id, marker::GuildMarker};

const GUILD: Id<GuildMarker> = Id::new(1);

fn message(id: u64, content: &str) -> Message<'_> {
	Message {
		id: Id::new(id),
		source: Source { author: Id::new(2), roles: &[], channel: Id::new(3) },
		content,
		embed: None,
		attachments: 0,
		mentions: Mentions::default(),
		edited: false,
	}
}

/// The filters that flag a message, with a new state.
fn flagged(settings: &GuildSettings, content: &str) -> Vec<Filter> {
	let report = Automod::default().check(GUILD, settings, &message(1, content), 0);
	report.infractions.iter().map(|infraction| infraction.filter).collect()
}

fn strings(values: &[&str]) -> aether_db::settings::List<Box<str>> {
	values.iter().map(|value| (*value).into()).collect()
}

#[test]
fn links() {
	let settings = GuildSettings {
		selfmod_links_enabled: true,
		selfmod_links_allowed: strings(&["Allowed.com", "*.wild.com", "bücher.example.com", "www.señor.com"]),
		..GuildSettings::default()
	};
	let allowed = [
		"no link",
		"https://allowed.com/path?a=b",
		"HTTPS://Allowed.COM",
		"www.allowed.com",
		"https://a.b.wild.com",
		"https://cdn.discordapp.com/x.png",
		"https://user:pass@allowed.com:443/",
		"https://file.notatld",
		"// a comment",
		"See https://allowed.com.",
		"https://allowed.com/?u=https://other.com",
		"https://allowed.com/web/2020/https://other.com/a_b",
		"www.a.wild.com",
		"www.wild.com",
		"https://media.discordapp.net/x.png",
		"**https://allowed.com**, ||https://allowed.com||",
		"[a](https://allowed.com)@everyone",
		"https://bücher.example.com",
		"10//5 //2024",
		"https://allowed.com请看",
		"[x](https://allowed\\.com/a_\\(b\\))",
		"<https://allowed.com/a b>",
		"www.señor.com",
		"www.señor.comer",
		"https://cdn.my_site.wild.com",
		"<@123> <:name:456> <t:1:R>",
		"awww.so cute",
		"//console.log(user.name)",
		"`https://{window.location.host}/ws`",
		"https://allowed.com/web/*/https://other.com",
		"https://allowed.com/~user?u=https://other.com",
		"{\"url\":\"https://allowed.com\",\"name\":\"file.py\"}",
	];
	let blocked = [
		"https://evil.com",
		"<https://evil.com>",
		"//evil.com",
		"www.evil.com",
		"https://www.allowed.com",
		"https://wild.com",
		"https://a.b.discord.com",
		"https://notdiscord.com",
		"https://127.0.0.1:80",
		"http://localhost",
		"https://xn--e1afmkfd.xn--p1ai",
		"https://пример.рф",
		"https://allowed.com evil https://evil.com",
		"https://evil.com/@allowed.com",
		"https://evil.com\\@allowed.com",
		"[a](https://allowed.com/)[b](https://evil.com)",
		"https://evil\u{3002}com",
		"https:///evil.com",
		"**https://evil.com**@everyone",
		"https://evil.com,@everyone",
		"https://allowed.com|@evil.com",
		"https://allowed.com)@evil.com",
		"https://allowed.com\"@evil.com",
		"https://allowed.com>@evil.com",
		"https://discord.com*@evil.com",
		"https://allowed.com*.evil.com",
		"[a](https://evil.com)@allowed.com",
		"https://evil%2ecom",
		"https://%65vil.com",
		"https://evil.ｃｏｍ",
		"https://evil.co\u{200b}m",
		"http://2130706433",
		"http://127.1",
		"www.http://127.1",
		"http://0x7f.1",
		"http://[2001:db8::1]",
		"http://user@[::1]:80/",
		"[a](https:/evil.com)",
		"[a](https:\\evil.com)",
		"**https://allowed.com/**https://evil.com",
		"||https://allowed.com/||https://evil.com",
		"_https://allowed.com/_=https://evil.com",
		"<https://allowed.com/>https://evil.com",
		"www.allowed.com/https://evil.com",
		"HTTPS://allowed.com/https://evil.com",
		"https://evil.com。",
		"https://evil.com。/x",
		"https://evil.com．/x",
		"https://evil.com｡/x",
		"https://evil.com%2e/x",
		"https://evil.com，",
		"https://evil.com”",
		"https://evil.com请看",
		"https://пример.рф，",
		"__https://evil.com__x",
		"~~https://allowed.com*.evil.com~~x",
		"https://allowed.com\u{85}@evil.com",
		"[x](https://evil\\.com)",
		"[x](https://allowed.com\\@evil.com)",
		"[x](https://allowed.com( )@evil.com)",
		"[x](<https://evil\\.com>)",
		"<https://ev\nil.com>",
		"<ht\ttps://evil\n.com>",
		"<https://allowed.com\u{a0}@evil.com>",
		"<https://allowed.com<@evil.com>",
		"https://ev\u{c}il.com",
		"__https://evil。com__x",
		"__https://bücher.com__x",
		"[x](https://allowed.com\\\u{85}@evil.com)",
		"https://a+\u{301}b.evil.com",
		"{\"a\":\"https://allowed.com\",\"b\":\"https://evil.com\"}",
	];
	for content in allowed {
		assert_eq!(flagged(&settings, content), [], "{content}");
	}
	for content in blocked {
		assert_eq!(flagged(&settings, content), [Filter::Links], "{content}");
	}
	assert_eq!(flagged(&settings, &"//a.b ".repeat(3000)), [Filter::Links]);
}

#[test]
fn invites() {
	let settings = GuildSettings {
		selfmod_invites_enabled: true,
		selfmod_invites_ignored_codes: strings(&["skyra"]),
		selfmod_invites_ignored_guilds: [Id::new(9)].into_iter().collect(),
		..GuildSettings::default()
	};
	let find = |content| {
		let pending = Automod::pending_invites(&settings, &message(1, content));
		pending.iter().map(|invite| (invite.code.to_string(), invite.official)).collect::<Vec<_>>()
	};
	let content = "discord.gg/skyra Discord.com/invite/one discord.gg/one discord.gg/two,discord.me/skyra";
	assert_eq!(find(content), [("one".into(), true), ("two".into(), true), ("skyra".into(), false)]);
	let written = [
		"discord.gg/code",
		"**https://discord.gg/code**",
		"canary.discord.com/invite/code?a=b",
		"discord.gg//code",
		"https://discord.gg/%63ode",
		"discord.com//invite/code",
		"discord.com\\invite\\code",
		"discord.gg:443/code",
		"discord.gg/invite/code",
		"https://discord%2egg/code",
		"https://ｄiscord.gg/code",
		"https://a@discord.gg/./code",
		"[a](https://discord.gg/skyra)[b](https://discord.gg/code)",
		"[x](https://discord\\.gg/code)",
		"<https://discord\n.gg/code>",
		"https://discord.gg。/code",
		"__discord.gg/code__",
		"_discord.gg/code_",
		"https://discord.gg/skyra/../code",
		"discord.gg/code/..",
	];
	for content in written {
		assert_eq!(find(content), [("code".into(), true)], "{content}");
	}
	assert!(find("__discord.gg/code__x__").contains(&("code".into(), true)));
	for content in [
		"discord.com/channels/1/2",
		"https://discord.gg",
		"discord.gg/",
		"discord.com/invite",
		"evil.com/invite/code",
		"https://discord.me@example.com/docs",
	] {
		assert_eq!(find(content), [], "{content}");
	}

	let many = "//a.b ".repeat(3000);
	assert_eq!(find(&many), []);
	let many = format!("{many}discord.gg");
	assert_eq!(find(&many), [(String::new(), false)]);

	let is_allowed = |target: InviteTarget| target.is_allowed(&settings, GUILD);
	assert!(is_allowed(InviteTarget::Invalid));
	assert!(is_allowed(InviteTarget::Guild(GUILD)));
	assert!(is_allowed(InviteTarget::Guild(Id::new(9))));
	assert!(!is_allowed(InviteTarget::Guild(Id::new(8))));
	assert!(!is_allowed(InviteTarget::Other));
}

#[test]
fn text_filters() {
	let settings = GuildSettings { selfmod_capitals_enabled: true, ..GuildSettings::default() };
	assert_eq!(flagged(&settings, "THIS IS VERY LOUD"), []);
	assert_eq!(flagged(&settings, "THIS IS REALLY VERY LOUD"), [Filter::Capitals]);
	assert_eq!(flagged(&settings, "THIS IS REALLY         🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉 VERY LOUD"), [Filter::Capitals]);
	assert_eq!(flagged(&settings, "This Is A Calm And Long Message"), []);

	let settings =
		GuildSettings { selfmod_newlines_enabled: true, selfmod_newlines_maximum: 2, ..GuildSettings::default() };
	assert_eq!(flagged(&settings, "a\nb"), []);
	assert_eq!(flagged(&settings, "a\nb\nc"), [Filter::Newlines]);

	let settings = GuildSettings {
		selfmod_filter_enabled: true,
		selfmod_filter_raw: strings(&["bad", "**", "* *", "y[9-7]", "x[7-9a-c]"]),
		..GuildSettings::default()
	};
	assert_eq!(flagged(&settings, "! !"), []);
	assert_eq!(flagged(&settings, "x8 xb"), [Filter::Words]);
	assert_eq!(flagged(&settings, "x6 y8"), []);
	let settings = GuildSettings {
		selfmod_filter_raw: strings(&["[😀😁]", "[a-😀]", "a[b😀]c", "[❤️🇫🇷👍🏽]"]),
		..settings
	};
	for text in ["😀", "hi 😁", "abc", "a😀c", "❤", "❤️", "🇫🇷", "👍🏽"] {
		assert_eq!(flagged(&settings, text), [Filter::Words], "{text}");
	}
	assert_eq!(flagged(&settings, "👍 🎉 b ac a👍c ☀️ 🇫🇮 👋🏽"), []);
	let settings = GuildSettings { selfmod_filter_raw: strings(&["bad"]), ..settings };
	let content = "é 𝐛aaad, bad";
	let report = Automod::default().check(GUILD, &settings, &message(1, content), 0);
	let words = &report.infractions[0].words;
	assert_eq!(replace(content, words, |word| "*".repeat(word.chars().count())), "é *****, ***");
	assert_eq!(replace(content, words, |word| format!("__{word}__")), "é __𝐛aaad__, __bad__");
}

#[test]
fn repeated_messages_count_in_the_channel_and_edits_replace_them() {
	let settings =
		GuildSettings { selfmod_messages_enabled: true, selfmod_messages_maximum: 3, ..GuildSettings::default() };
	let automod = Automod::default();
	let is_flagged = |message: Message| !automod.check(GUILD, &settings, &message, 0).infractions.is_empty();
	assert!(!is_flagged(message(1, "Hello")));
	assert!(!is_flagged(message(2, "hello")));
	assert!(!is_flagged(Message { edited: true, ..message(2, "hello") }));
	assert!(!is_flagged(Message { edited: true, ..message(2, "bye") }));
	assert!(!is_flagged(message(3, "HELLO")));
	assert!(is_flagged(message(4, "hello")));
}

#[test]
fn mentions_spend_a_budget_that_comes_back_after_a_quiet_period() {
	let settings =
		GuildSettings { no_mention_spam_enabled: true, no_mention_spam_alerts: true, ..GuildSettings::default() };
	let automod = Automod::default();
	let check = |users, roles, now| {
		let mentions = Mentions { users, roles, everyone: false };
		let report = automod.check(GUILD, &settings, &Message { mentions, ..message(1, "") }, now);
		report.infractions.first().map(|infraction| infraction.hard.is_some())
	};
	assert_eq!(check(10, 0, 0), None);
	assert_eq!(check(0, 3, 7_000), Some(false));
	assert_eq!(check(4, 0, 14_000), Some(false));
	assert_eq!(check(1, 0, 21_000), Some(true));
	assert_eq!(check(15, 0, 22_000), None);
	assert_eq!(check(15, 0, 30_000), None);
}

#[test]
fn points_expire_and_lead_to_the_punishment() {
	let mut settings = GuildSettings {
		selfmod_attachments_enabled: true,
		selfmod_attachments_soft_action: 5,
		selfmod_attachments_hard_action: 6,
		selfmod_attachments_hard_action_duration: Some(1000),
		selfmod_attachments_threshold_maximum: 2,
		..GuildSettings::default()
	};
	let automod = Automod::default();
	let check = |settings: &GuildSettings, id, now| {
		let report = automod.check(GUILD, settings, &Message { attachments: 1, ..message(id, "") }, now);
		assert_eq!(report.infractions[0].soft, SoftAction::DELETE | SoftAction::ALERT);
		report.infractions[0].hard
	};
	assert_eq!(check(&settings, 1, 0), None);
	assert_eq!(check(&settings, 2, 60_000), None);
	let threshold = Some(Threshold { points: 2, maximum: 2 });
	assert_eq!(
		check(&settings, 3, 119_999),
		Some(HardAction { punishment: Punishment::Timeout, duration: Some(1000), threshold })
	);
	assert_eq!(check(&settings, 4, 119_999), None);

	// The point from before lasts no longer than a new one.
	settings.selfmod_attachments_threshold_duration = 10_000;
	settings.selfmod_attachments_threshold_maximum = 3;
	assert_eq!(check(&settings, 5, 120_000), None);
	assert_eq!(check(&settings, 6, 130_001), None);
	assert_eq!(check(&settings, 7, 130_002), None);
}

#[test]
fn exempt_sources_and_flagged_edits_are_skipped() {
	let mut settings = GuildSettings { selfmod_links_enabled: true, ..GuildSettings::default() };
	let automod = Automod::default();
	let edit = Message { edited: true, ..message(1, "https://evil.com") };
	let count =
		|settings: &GuildSettings, message: &Message| automod.check(GUILD, settings, message, 0).infractions.len();
	assert_eq!(count(&settings, &edit), 1);
	assert_eq!(count(&settings, &edit), 0);

	settings.selfmod_links_ignored_roles = [Id::new(7)].into_iter().collect();
	let source = Source { roles: &[Id::new(7)], ..edit.source };
	assert_eq!(count(&settings, &Message { source, ..message(2, "https://evil.com") }), 0);
	settings.selfmod_ignored_channels = [Id::new(3)].into_iter().collect();
	assert_eq!(count(&settings, &message(3, "https://evil.com")), 0);
}

#[test]
fn reactions() {
	let settings = GuildSettings {
		selfmod_reactions_enabled: true,
		selfmod_reactions_blocked: strings(&["s123"]),
		selfmod_reactions_hard_action: 5,
		selfmod_reactions_threshold_maximum: 0,
		..GuildSettings::default()
	};
	let automod = Automod::default();
	let source = message(1, "").source;
	assert_eq!(automod.check_reaction(GUILD, &settings, &source, "a123", 0), None);
	let hard = automod.check_reaction(GUILD, &settings, &source, "s123", 0).unwrap().hard;
	assert_eq!(hard, Some(HardAction { punishment: Punishment::Ban, duration: None, threshold: None }));
}
