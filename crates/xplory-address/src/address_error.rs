use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AddressError {
    #[error("the address is empty")]
    Empty,
    #[error("the address is longer than {limit} characters")]
    TooLong { limit: usize },
    #[error("the address contains whitespace or control characters")]
    ForbiddenCharacter,
    #[error("the address is not a valid absolute URL: {reason}")]
    Malformed { reason: String },
    #[error("the address must use http or https, not {scheme}")]
    UnsupportedScheme { scheme: String },
    #[error("the address has no host")]
    MissingHost,
    #[error("the address must not carry a user name or a password")]
    Credentials,
}
