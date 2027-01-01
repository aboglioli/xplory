use std::fmt;

use crate::kernel::DomainError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PauseReason {
    Asked,
    OwnerGone,
    ReadRefused(DomainError),
}

impl fmt::Display for PauseReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Asked => formatter.write_str("paused on request"),
            Self::OwnerGone => formatter.write_str("its key was revoked or expired"),
            Self::ReadRefused(refusal) => write!(formatter, "its read is refused: {refusal}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_says_why_in_the_words_its_owner_reads() {
        let refusal = DomainError::forbidden("this key lacks the render capability");
        let told = format!("its read is refused: {refusal}");
        for (reason, words) in [
            (PauseReason::Asked, "paused on request"),
            (PauseReason::OwnerGone, "its key was revoked or expired"),
            (PauseReason::ReadRefused(refusal), told.as_str()),
        ] {
            assert_eq!(reason.to_string(), words);
        }
    }
}
