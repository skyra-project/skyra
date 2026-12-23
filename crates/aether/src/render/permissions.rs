use twilight_model::guild::Permissions;

/// The names of permissions as Discord's settings show them.
pub fn names(permissions: Permissions) -> String {
	let mut names = permissions.iter_names().map(|(name, _)| title(name)).collect::<Vec<_>>();
	if !Permissions::all().contains(permissions) {
		names.push("permissions that I don't know".to_owned());
	}
	names.join(", ")
}

fn title(name: &str) -> String {
	let known = match name {
		"CREATE_INVITE" => "Create Invite",
		"MANAGE_GUILD" => "Manage Server",
		"STREAM" => "Video",
		"SEND_TTS_MESSAGES" => "Send Text-to-Speech Messages",
		"MENTION_EVERYONE" => "Mention @everyone, @here, and All Roles",
		"VIEW_GUILD_INSIGHTS" => "View Server Insights",
		"USE_VAD" => "Use Voice Activity",
		"MANAGE_EMOJIS_AND_STICKERS" | "MANAGE_GUILD_EXPRESSIONS" => "Manage Expressions",
		"CREATE_GUILD_EXPRESSIONS" => "Create Expressions",
		"USE_SLASH_COMMANDS" => "Use Application Commands",
		"USE_EMBEDDED_ACTIVITIES" => "Use Activities",
		"MODERATE_MEMBERS" => "Timeout Members",
		"VIEW_CREATOR_MONETIZATION_ANALYTICS" => "View Server Subscription Insights",
		"SEND_POLLS" => "Create Polls",
		"VIEW_CHANNEL" => "View Channels",
		"REQUEST_TO_SPEAK" => "Request to Speak",
		"SEND_MESSAGES_IN_THREADS" => "Send Messages in Threads",
		_ => {
			let words = name.split('_').map(|word| format!("{}{}", &word[..1], word[1..].to_lowercase()));
			return words.collect::<Vec<_>>().join(" ");
		}
	};
	known.to_owned()
}
