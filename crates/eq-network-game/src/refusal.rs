//! A command that may not be carried out, and why.
//!
//! A rule that decides whether a command may go out returns
//! `Result<_, Refused>`. A refusal is an answer for whoever made the
//! command, never a failure of the session, and the type keeps the two
//! apart: [`Refused`](crate::refusal::Refused) is deliberately not an
//! [`std::error::Error`], so `?` cannot move one into an `anyhow::Result`,
//! and an `anyhow::Error` does not turn into one by itself either.

/// Why a command was not carried out, as its caller hears it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refused {
    /// This library's words for it.
    reason: String,
    /// The official client's string for it (`eqstr_us.txt`), where it has
    /// one.
    official: Option<u32>,
    /// What the official string names, in its order.
    names: Vec<String>,
}

impl Refused {
    /// A refusal in this library's words.
    #[must_use]
    pub fn because(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            official: None,
            names: Vec::new(),
        }
    }

    /// Refuses in these words unless the condition holds.
    ///
    /// # Errors
    /// Returns the refusal when the condition does not hold.
    pub fn unless(condition: bool, reason: impl Into<String>) -> Result<(), Self> {
        if condition {
            Ok(())
        } else {
            Err(Self::because(reason))
        }
    }

    /// What a rule that still reports through `anyhow` said about a
    /// command. This crate reads and decides and reaches no connection, so
    /// an error from a rule it applies to a command is a refusal.
    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "by value, so that `map_err(Refused::by_rule)` is the whole classification"
    )]
    pub fn by_rule(error: anyhow::Error) -> Self {
        Self::because(error.to_string())
    }

    /// The refusal's words as an error, for a function that reports a
    /// refusal and a failure through the one `anyhow::Result` it returns.
    /// It is a method and not a `From`, so that `?` alone never does this.
    #[must_use]
    pub fn to_error(&self) -> anyhow::Error {
        anyhow::Error::msg(self.reason.clone())
    }

    /// Names the official client's string for the refusal, where it has
    /// one.
    #[must_use]
    pub fn officially(mut self, string_id: impl Into<Option<u32>>) -> Self {
        self.official = string_id.into();
        self
    }

    /// Names what the official string names, in its order.
    #[must_use]
    pub fn naming(mut self, names: Vec<String>) -> Self {
        self.names = names;
        self
    }

    /// This library's words for the refusal.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// The official client's string for the refusal, where it has one.
    #[must_use]
    pub const fn official(&self) -> Option<u32> {
        self.official
    }

    /// What the official string names, in its order.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }
}

impl From<&str> for Refused {
    fn from(reason: &str) -> Self {
        Self::because(reason)
    }
}

#[cfg(test)]
mod tests {
    use super::Refused;

    #[test]
    fn a_refusal_keeps_its_words_its_official_string_and_what_that_names() {
        let refused = Refused::because("They are not in your raid.")
            .officially(5045)
            .naming(vec!["Someone".into()]);
        assert_eq!(refused.reason(), "They are not in your raid.");
        assert_eq!(refused.official(), Some(5045));
        assert_eq!(refused.names(), ["Someone".to_owned()]);
        assert_eq!(Refused::from("no").officially(None).official(), None);
    }

    #[test]
    fn unless_refuses_only_when_the_condition_fails() {
        assert_eq!(Refused::unless(true, "never said"), Ok(()));
        assert_eq!(
            Refused::unless(false, "door is moving"),
            Err(Refused::because("door is moving"))
        );
    }
}
