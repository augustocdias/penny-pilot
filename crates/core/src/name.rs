//! The name rule the aggregates that store a name share: trimmed, not blank, at most
//! [`MAX_CHARS`] characters. Each refusal names its own aggregate in the message.

use crate::Violation;

/// The longest name the API accepts, in characters. SQLite stores the column as TEXT and
/// enforces no length, so this rule is the only cap.
pub const MAX_CHARS: usize = 255;

/// Trims a requested name and refuses a blank or over-long one. `subject` names the aggregate
/// in the message, such as `A merchant` or `An account`.
pub fn validated(requested: &str, subject: &str) -> Result<String, Violation> {
    let name = requested.trim();

    if name.is_empty() {
        return Err(Violation::new("name", format!("{subject} needs a name.")));
    }

    if name.chars().count() > MAX_CHARS {
        return Err(Violation::new(
            "name",
            format!("{subject} name may be at most {MAX_CHARS} characters."),
        ));
    }

    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_trimmed_and_a_blank_or_over_long_one_is_refused() {
        assert_eq!(
            validated("  Groceries ", "A category").expect("a name"),
            "Groceries"
        );

        let blank = validated("   ", "A merchant").expect_err("a blank name");
        assert_eq!(blank.field, "name");
        assert_eq!(blank.message, "A merchant needs a name.");

        // Two-byte characters, so a byte cap would refuse the longest legal name.
        let longest = "é".repeat(MAX_CHARS);
        assert!(validated(&longest, "A category").is_ok());

        let over_long = validated(&format!("{longest}e"), "An account").expect_err("a long name");
        assert_eq!(
            over_long.message,
            "An account name may be at most 255 characters."
        );
    }
}
