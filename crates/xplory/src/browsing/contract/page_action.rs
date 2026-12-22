use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PageAction {
    Click { selector: String },
    Fill { selector: String, value: String },
    Type { selector: String, text: String },
    Check { selector: String },
    Uncheck { selector: String },
    Press { key: String },
    Hover { selector: String },
    Select { selector: String, value: String },
    ScrollToBottom,
    ScrollTo { selector: String },
    WaitFor { selector: String },
    WaitForUrl { contains: String },
    GoBack,
    Reload,
    Wait { milliseconds: u64 },
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedResource {
    Image,
    Font,
    Media,
    Stylesheet,
}

impl BlockedResource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Font => "font",
            Self::Media => "media",
            Self::Stylesheet => "stylesheet",
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    pub const DESKTOP: Self = Self {
        width: 1280,
        height: 800,
    };
}
