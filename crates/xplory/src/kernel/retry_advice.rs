use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryAdvice {
    /// The same request will fail again.
    Never,
    /// The same request may work after a while.
    Later,
    /// The same request may work with `page.render: true`.
    WithBrowser,
    /// The request has to change first: see `detail`.
    WithChanges,
}

impl RetryAdvice {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Later => "later",
            Self::WithBrowser => "with_browser",
            Self::WithChanges => "with_changes",
        }
    }
}
