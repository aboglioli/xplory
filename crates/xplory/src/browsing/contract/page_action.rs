use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};

use super::selector_syntax::is_well_formed;

pub const MAX_ACTIONS: usize = 50;
const MAX_SELECTOR_CHARS: usize = 2000;
const MAX_FILE_NAME_CHARS: usize = 255;
const MAX_UPLOAD_BYTES: usize = 10 * 1024 * 1024;
pub(crate) const REDACTED: &str = "redacted";
const FRAME_MARK: &str = " >> ";
const ROLE_MARK: &str = "role=";
const TEXT_MARK: &str = "text=";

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
    /// Wait this long, 1 to 15000.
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

impl PageAction {
    pub const LONGEST_WAIT: Duration = Duration::from_secs(15);

    pub(crate) fn selector(&self) -> Option<&str> {
        match self {
            Self::Click { selector }
            | Self::Fill { selector, .. }
            | Self::Type { selector, .. }
            | Self::Check { selector }
            | Self::Uncheck { selector }
            | Self::Hover { selector }
            | Self::Select { selector, .. }
            | Self::ScrollTo { selector }
            | Self::WaitFor { selector }
            | Self::Upload { selector, .. } => Some(selector),
            Self::Press { .. }
            | Self::ScrollToBottom {}
            | Self::WaitForUrl { .. }
            | Self::WaitForResponse { .. }
            | Self::GoBack {}
            | Self::Reload {}
            | Self::Wait { .. } => None,
        }
    }

    pub fn without_secrets(&self) -> Self {
        let redacted = || REDACTED.to_owned();
        match self {
            Self::Fill { selector, value: _ } => Self::Fill {
                selector: selector.clone(),
                value: redacted(),
            },
            Self::Type { selector, text: _ } => Self::Type {
                selector: selector.clone(),
                text: redacted(),
            },
            Self::Select { selector, value: _ } => Self::Select {
                selector: selector.clone(),
                value: redacted(),
            },
            Self::Upload {
                selector,
                file_name: _,
                base64: _,
                media_type,
            } => Self::Upload {
                selector: selector.clone(),
                file_name: redacted(),
                base64: redacted(),
                media_type: media_type.as_ref().map(|_| redacted()),
            },
            Self::Click { selector: _ }
            | Self::Check { selector: _ }
            | Self::Uncheck { selector: _ }
            | Self::Press { key: _ }
            | Self::Hover { selector: _ }
            | Self::ScrollToBottom {}
            | Self::ScrollTo { selector: _ }
            | Self::WaitFor { selector: _ }
            | Self::WaitForUrl { contains: _ }
            | Self::WaitForResponse { contains: _ }
            | Self::GoBack {}
            | Self::Reload {}
            | Self::Wait { milliseconds: _ } => self.clone(),
        }
    }

    pub fn check(&self) -> Result<()> {
        match self {
            Self::Click { selector }
            | Self::Fill { selector, .. }
            | Self::Check { selector }
            | Self::Uncheck { selector }
            | Self::Hover { selector }
            | Self::Select { selector, .. }
            | Self::ScrollTo { selector }
            | Self::WaitFor { selector } => check_selector("selector", selector),
            Self::Type { selector, text } => {
                check_selector("selector", selector)?;
                if text.is_empty() {
                    return Err(DomainError::validation("text", "cannot be empty"));
                }
                Ok(())
            }
            Self::Press { key } => check_filled("key", key),
            Self::WaitForUrl { contains } | Self::WaitForResponse { contains } => {
                check_filled("contains", contains)
            }
            Self::Upload {
                selector,
                file_name,
                base64,
                media_type,
            } => {
                check_selector("selector", selector)?;
                check_file_name(file_name)?;
                check_upload(base64)?;
                if media_type
                    .as_deref()
                    .is_some_and(|kind| !kind.contains('/'))
                {
                    return Err(DomainError::validation(
                        "media_type",
                        "must read like text/plain",
                    ));
                }
                Ok(())
            }
            Self::Wait { milliseconds } => {
                let longest = Self::LONGEST_WAIT.as_millis();
                if *milliseconds == 0 || u128::from(*milliseconds) > longest {
                    return Err(DomainError::validation(
                        "milliseconds",
                        format!("must be between 1 and {longest}"),
                    ));
                }
                Ok(())
            }
            Self::ScrollToBottom {} | Self::GoBack {} | Self::Reload {} => Ok(()),
        }
    }
}

pub(crate) fn selector_parts(selector: &str) -> impl Iterator<Item = &str> {
    let mut segments = selector.split(FRAME_MARK).map(str::trim).peekable();
    std::iter::from_fn(move || {
        let part = segments.next()?;
        (segments.peek().is_some() || !(part.starts_with(TEXT_MARK) || part.starts_with(ROLE_MARK)))
            .then_some(part)
    })
}

pub(crate) fn check_selector(field: &str, selector: &str) -> Result<()> {
    if selector.chars().count() > MAX_SELECTOR_CHARS {
        return Err(DomainError::validation(
            field,
            format!("must hold at most {MAX_SELECTOR_CHARS} characters"),
        ));
    }
    let mut frames: Vec<&str> = selector.split(FRAME_MARK).map(str::trim).collect();
    if frames.iter().any(|part| part.is_empty()) {
        return Err(DomainError::validation(field, "cannot be blank"));
    }
    let own = frames.pop().unwrap_or_default();
    if own
        .strip_prefix(TEXT_MARK)
        .is_some_and(|text| text.trim().is_empty())
    {
        return Err(DomainError::validation(field, "names no text after text="));
    }
    if own
        .strip_prefix(ROLE_MARK)
        .is_some_and(|role| !is_role(role))
    {
        return Err(DomainError::validation(
            field,
            "reads role=button or role=button[name=\"Text\"]",
        ));
    }
    let malformed = selector_parts(selector).find(|part| !is_well_formed(part));
    match malformed {
        Some(part) => Err(DomainError::validation(
            field,
            format!("is not a valid CSS selector: {part}"),
        )),
        None => Ok(()),
    }
}

pub(crate) fn check_filled(field: &str, text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(DomainError::validation(field, "cannot be blank"));
    }
    Ok(())
}

fn is_role(role: &str) -> bool {
    let (kind, name) = role
        .split_once('[')
        .map_or((role, None), |(kind, name)| (kind, Some(name)));
    !kind.is_empty()
        && kind.chars().all(|letter| letter.is_ascii_alphabetic())
        && name.is_none_or(|name| {
            name.starts_with("name=\"") && name.ends_with("\"]") && name.len() >= 8
        })
}

fn check_file_name(name: &str) -> Result<()> {
    let is_plain = !name.trim().is_empty()
        && name.chars().count() <= MAX_FILE_NAME_CHARS
        && !name
            .chars()
            .any(|letter| letter.is_control() || letter == '/' || letter == '\\');
    if !is_plain {
        return Err(DomainError::validation(
            "file_name",
            format!("must hold 1 to {MAX_FILE_NAME_CHARS} characters and no path"),
        ));
    }
    Ok(())
}

fn check_upload(encoded: &str) -> Result<()> {
    if encoded.len() / 4 * 3 > MAX_UPLOAD_BYTES + 3 {
        return Err(DomainError::validation(
            "base64",
            format!("holds more than {MAX_UPLOAD_BYTES} bytes"),
        ));
    }
    STANDARD
        .decode(encoded)
        .map(|_| ())
        .map_err(|_| DomainError::validation("base64", "is not base64"))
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

impl Default for Viewport {
    fn default() -> Self {
        Self::DESKTOP
    }
}

impl Viewport {
    pub const DESKTOP: Self = Self {
        width: 1280,
        height: 800,
    };
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, from_value, json};

    use super::*;

    fn refused(action: Value) -> String {
        from_value::<PageAction>(action)
            .unwrap()
            .check()
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn an_action_that_cannot_work_names_the_field_that_is_wrong() {
        for (action, field) in [
            (json!({ "do": "click", "selector": "  " }), "selector"),
            (
                json!({ "do": "click", "selector": "iframe >> " }),
                "selector",
            ),
            (
                json!({ "do": "click", "selector": "role=button[name=Pay]" }),
                "selector",
            ),
            (json!({ "do": "click", "selector": "text=" }), "selector"),
            (json!({ "do": "click", "selector": "[" }), "selector"),
            (
                json!({ "do": "wait_for", "selector": "div:foo((" }),
                "selector",
            ),
            (
                json!({ "do": "hover", "selector": "iframe[ >> text=Pay" }),
                "selector",
            ),
            (
                json!({ "do": "type", "selector": "#q", "text": "" }),
                "text",
            ),
            (json!({ "do": "press", "key": "" }), "key"),
            (json!({ "do": "wait_for_url", "contains": "" }), "contains"),
            (
                json!({ "do": "wait_for_response", "contains": " " }),
                "contains",
            ),
            (json!({ "do": "wait", "milliseconds": 0 }), "milliseconds"),
            (
                json!({ "do": "wait", "milliseconds": 15001 }),
                "milliseconds",
            ),
            (
                json!({ "do": "upload", "selector": "#f", "file_name": "../a", "base64": "" }),
                "file_name",
            ),
            (
                json!({ "do": "upload", "selector": "#f", "file_name": "a", "base64": "%%" }),
                "base64",
            ),
            (
                json!({ "do": "upload", "selector": "#f", "file_name": "a", "base64": "", "media_type": "text" }),
                "media_type",
            ),
        ] {
            let error = refused(action.clone());
            assert!(error.starts_with(field), "{action}: {error}");
        }
    }

    #[test]
    fn every_kind_of_selector_and_an_empty_fill_are_accepted() {
        for selector in [
            "#a > b",
            "text=Next page",
            "role=button",
            "role=button[name=\"Pay [now]\"]",
            "iframe#pay >> role=link[name=\"\"]",
            "iframe#pay >> div:has(> .a):nth-child(2 of .b)",
            "text=a [ b",
        ] {
            let action = PageAction::Fill {
                selector: selector.to_owned(),
                value: String::new(),
            };
            assert!(action.check().is_ok(), "{selector}");
        }
    }
}
