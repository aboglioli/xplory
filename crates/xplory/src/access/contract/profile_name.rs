use std::fmt;

use crate::kernel::{DomainError, Result};

const MAX_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProfileName(String);

impl ProfileName {
    pub fn new(text: &str) -> Result<Self> {
        let is_valid = text.len() <= MAX_CHARS
            && text.starts_with(|c: char| c.is_ascii_alphanumeric())
            && text
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'));
        if !is_valid {
            return Err(DomainError::validation(
                "profile",
                format!(
                    "must be 1 to {MAX_CHARS} lowercase letters, digits, dashes or underscores, and start with a letter or a digit"
                ),
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProfileName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_name_is_safe_as_a_file_name() {
        for accepted in ["shop", "shop-1_v2", "7", &"a".repeat(64)] {
            assert_eq!(ProfileName::new(accepted).unwrap().as_str(), accepted);
        }
        for refused in [
            "",
            "-shop",
            "_shop",
            "Shop",
            "a shop",
            "../shop",
            "ñandú",
            &"a".repeat(65),
        ] {
            assert!(ProfileName::new(refused).is_err(), "{refused:?}");
        }
    }
}
