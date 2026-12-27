use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
/// One thing to do on a page, named by `do`. A `selector` is CSS, `text=<visible text>` or `role=<role>[name="<name>"]`; to reach inside
/// a frame of the same site, put the selector of the frame and ` >> ` before it: `iframe#pay >> button`.
pub enum PageAction {
    Click {
        selector: String,
    },
    Fill {
        selector: String,
        value: String,
    },
    Type {
        selector: String,
        text: String,
    },
    Check {
        selector: String,
    },
    Uncheck {
        selector: String,
    },
    Press {
        key: String,
    },
    Hover {
        selector: String,
    },
    Select {
        selector: String,
        value: String,
    },
    ScrollToBottom {},
    ScrollTo {
        selector: String,
    },
    WaitFor {
        selector: String,
    },
    WaitForUrl {
        contains: String,
    },
    /// Wait for a response from an address containing this, received since the last step that was not a wait.
    WaitForResponse {
        contains: String,
    },
    /// Give a file to a file input.
    Upload {
        selector: String,
        file_name: String,
        /// The bytes of the file.
        base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        media_type: Option<String>,
    },
    GoBack {},
    Reload {},
    Wait {
        milliseconds: u64,
    },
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
#[serde(deny_unknown_fields)]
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
