use twilight_model::id::Id;

/// The database stores IDs as text and PostgreSQL has no unsigned integers.
pub(crate) fn text<T>(id: Id<T>) -> String {
	id.get().to_string()
}

pub(crate) fn parse<T>(text: &str) -> Option<Id<T>> {
	text.parse().ok().and_then(Id::new_checked)
}

/// The key of a guild's advisory lock.
pub(crate) fn lock_key<T>(id: Id<T>) -> i64 {
	id.get().cast_signed()
}

/// Decodes a required ID column.
pub(crate) fn required<T>(column: &'static str, text: &str) -> sqlx::Result<Id<T>> {
	parse(text).ok_or_else(|| sqlx::Error::ColumnDecode {
		index: column.into(),
		source: format!("{text:?} is not a Discord ID").into(),
	})
}
