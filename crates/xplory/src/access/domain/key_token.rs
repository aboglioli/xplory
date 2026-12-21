use std::fmt;

use crate::kernel::{DomainError, Result};

const TOKEN_LEAD: &str = "xpl";
const PREFIX_LENGTH: usize = 8;
const MIN_SECRET_LENGTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyPrefix(String);

#[derive(Clone, PartialEq, Eq)]
pub struct KeyToken {
    prefix: KeyPrefix,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyTokenHash(String);

impl KeyPrefix {
    pub fn new(text: &str) -> Result<Self> {
        let is_valid = text.len() == PREFIX_LENGTH
            && text
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
        if !is_valid {
            return Err(DomainError::unauthorized("the key is malformed"));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl KeyToken {
    pub fn new(text: &str) -> Result<Self> {
        let malformed = || DomainError::unauthorized("the key is malformed");
        let mut pieces = text.trim().splitn(3, '_');
        let (Some(lead), Some(prefix), Some(secret)) =
            (pieces.next(), pieces.next(), pieces.next())
        else {
            return Err(malformed());
        };
        let has_valid_secret = secret.len() >= MIN_SECRET_LENGTH
            && secret
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if lead != TOKEN_LEAD || !has_valid_secret {
            return Err(malformed());
        }
        Ok(Self {
            prefix: KeyPrefix::new(prefix)?,
            text: text.trim().to_owned(),
        })
    }

    pub fn compose(prefix: &str, secret: &str) -> Result<Self> {
        Self::new(&format!("{TOKEN_LEAD}_{prefix}_{secret}"))
    }

    pub fn prefix(&self) -> &KeyPrefix {
        &self.prefix
    }

    pub fn reveal(&self) -> &str {
        &self.text
    }
}

impl fmt::Debug for KeyToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "KeyToken({TOKEN_LEAD}_{}_…)",
            self.prefix.as_str()
        )
    }
}

impl KeyTokenHash {
    pub fn new(text: &str) -> Result<Self> {
        if text.is_empty() || text.len() > 128 || !text.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(DomainError::validation(
                "token_hash",
                "is not a valid digest",
            ));
        }
        Ok(Self(text.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, other: &Self) -> bool {
        let own = self.0.as_bytes();
        let theirs = other.0.as_bytes();
        own.len() == theirs.len()
            && own
                .iter()
                .zip(theirs)
                .fold(0_u8, |difference, (left, right)| {
                    difference | (left ^ right)
                })
                == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";

    #[test]
    fn a_well_formed_token_exposes_its_prefix() {
        let token = KeyToken::new(&format!("xpl_ab12cd34_{SECRET}")).unwrap();
        assert_eq!(token.prefix().as_str(), "ab12cd34");
    }

    #[test]
    fn malformed_tokens_are_unauthorized() {
        for text in [
            "",
            "xpl_ab12cd34",
            "abc_ab12cd34_0123456789abcdefghijklmnopqrstuv",
            "xpl_AB12CD34_0123456789abcdefghijklmnopqrstuv",
            "xpl_ab12cd3_0123456789abcdefghijklmnopqrstuv",
            "xpl_ab12cd34_short",
            "xpl_ab12cd34_0123456789abcdefghijklmnop qrstuv",
        ] {
            assert!(KeyToken::new(text).is_err(), "{text}");
        }
    }

    #[test]
    fn debug_output_never_shows_the_secret() {
        let token = KeyToken::compose("ab12cd34", SECRET).unwrap();
        assert!(!format!("{token:?}").contains(SECRET));
    }

    #[test]
    fn hashes_match_only_when_equal() {
        let one = KeyTokenHash::new("ABCDEF01").unwrap();
        assert!(one.matches(&KeyTokenHash::new("abcdef01").unwrap()));
        assert!(!one.matches(&KeyTokenHash::new("abcdef02").unwrap()));
        assert!(!one.matches(&KeyTokenHash::new("abcdef0102").unwrap()));
        assert!(KeyTokenHash::new("not hex").is_err());
    }
}
