use serde::{Deserialize, Serialize};
use serde_json::{Value, from_value, json};
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::reading::contract::{Asked, AskedWith, PartDto, ReadPageRequest};

const READ_FORM: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "StoredRead", into = "StoredRead")]
pub struct WatchedRead {
    request: ReadPageRequest,
    compared: ComparedPart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparedPart {
    Text,
    Markdown,
    Html,
    Metadata,
    Links,
    Fields,
    Matches,
}

#[derive(Serialize, Deserialize)]
struct StoredRead {
    #[serde(default = "first_form")]
    form: u32,
    request: Value,
}

impl WatchedRead {
    pub fn new(mut request: ReadPageRequest) -> Result<Self> {
        WebAddress::new(&request.url)
            .map_err(|error| DomainError::validation("url", error.to_string()))?;
        if request.limits.max_age_seconds.is_some() {
            return Err(DomainError::validation(
                "read.limits.max_age_seconds",
                "does not apply to a watch: every check asks the site again",
            ));
        }
        if request.select.is_empty() {
            request.select.text = Some(AskedWith::Plainly(Asked));
        }
        let compared = match request.select.parts().as_slice() {
            [part] => ComparedPart::of(*part),
            _ => None,
        }
        .ok_or_else(|| {
            DomainError::validation(
                "read.select",
                "a watch compares exactly one of text, markdown, html, metadata, links, fields or matches",
            )
        })?;
        Ok(Self { request, compared })
    }

    pub fn address(&self) -> &str {
        &self.request.url
    }

    pub fn compared(&self) -> ComparedPart {
        self.compared
    }

    pub fn fresh_request(&self) -> ReadPageRequest {
        let mut request = self.request.clone();
        request.limits.max_age_seconds = Some(0);
        request
    }

    pub fn request_without_secrets(&self) -> ReadPageRequest {
        self.request.without_secrets()
    }

    pub(super) fn without_secrets(&self) -> Self {
        Self {
            request: self.request_without_secrets(),
            compared: self.compared,
        }
    }
}

impl ComparedPart {
    fn of(part: PartDto) -> Option<Self> {
        match part {
            PartDto::Text => Some(Self::Text),
            PartDto::Markdown => Some(Self::Markdown),
            PartDto::Html => Some(Self::Html),
            PartDto::Metadata => Some(Self::Metadata),
            PartDto::Links => Some(Self::Links),
            PartDto::Fields => Some(Self::Fields),
            PartDto::Matches => Some(Self::Matches),
            PartDto::Data
            | PartDto::Assets
            | PartDto::Http
            | PartDto::Screenshot
            | PartDto::Network
            | PartDto::Accessibility
            | PartDto::File => None,
        }
    }
}

impl TryFrom<StoredRead> for WatchedRead {
    type Error = DomainError;

    fn try_from(stored: StoredRead) -> Result<Self> {
        if stored.form != READ_FORM {
            return Err(DomainError::validation(
                "source.read.form",
                format!("{} is not a form this version knows", stored.form),
            ));
        }
        let request = from_value(stored.request)
            .map_err(|error| DomainError::validation("source.read.request", error.to_string()))?;
        Self::new(request)
    }
}

impl From<WatchedRead> for StoredRead {
    fn from(read: WatchedRead) -> Self {
        Self {
            form: READ_FORM,
            request: json!(read.request),
        }
    }
}

fn first_form() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use serde_json::to_value;

    use super::*;

    fn watched(read: Value) -> Result<WatchedRead> {
        let mut request = json!({ "url": "https://shop.example/p/1" });
        request
            .as_object_mut()
            .unwrap()
            .extend(read.as_object().unwrap().clone());
        WatchedRead::new(from_value(request).unwrap())
    }

    fn refused_field(read: Value) -> String {
        match watched(read).unwrap_err() {
            DomainError::Validation { field, .. } => field,
            other => panic!("{other}"),
        }
    }

    #[test]
    fn a_watch_compares_the_text_unless_it_names_another_part() {
        assert_eq!(watched(json!({})).unwrap().compared(), ComparedPart::Text);
        let fields = watched(json!({ "select": { "fields": { "price": ".price" } } })).unwrap();
        assert_eq!(fields.compared(), ComparedPart::Fields);
        assert_eq!(
            to_value(watched(json!({})).unwrap().fresh_request().select).unwrap(),
            json!({ "text": true })
        );
    }

    #[test]
    fn a_watch_of_several_parts_or_of_one_that_cannot_be_compared_is_refused() {
        for select in [
            json!({ "text": true, "links": true }),
            json!({ "text": true, "http": true }),
            json!({ "http": true }),
            json!({ "file": true }),
            json!({ "screenshot": true }),
        ] {
            assert_eq!(refused_field(json!({ "select": select })), "read.select");
        }
    }

    #[test]
    fn a_watch_never_settles_for_an_earlier_answer() {
        assert_eq!(
            refused_field(json!({ "limits": { "max_age_seconds": 60 } })),
            "read.limits.max_age_seconds"
        );
        let fresh = watched(json!({})).unwrap().fresh_request();
        assert_eq!(fresh.limits.max_age_seconds, Some(0));
    }

    #[test]
    fn an_address_that_cannot_be_read_is_refused() {
        assert_eq!(
            refused_field(json!({ "url": "ftp://shop.example/" })),
            "url"
        );
    }

    #[test]
    fn a_stored_read_comes_back_the_same_and_is_checked_again() {
        let read = watched(json!({ "select": { "links": true } })).unwrap();
        let stored = to_value(&read).unwrap();
        let restored: WatchedRead = from_value(stored.clone()).unwrap();
        assert_eq!(restored.compared(), ComparedPart::Links);
        assert_eq!(to_value(restored).unwrap(), stored);
        let broken =
            json!({ "request": { "url": "https://shop.example/", "select": { "http": true } } });
        assert!(from_value::<WatchedRead>(broken).is_err());
    }

    #[test]
    fn a_watch_stored_in_the_first_form_opens_with_every_option_it_can_hold() {
        let stored = json!({
            "form": 1,
            "request": {
                "url": "https://shop.example/p/1",
                "request": {
                    "headers": { "accept-language": "es" },
                    "cookies": { "country": "ar" },
                    "ignore_robots": true,
                    "proxy": "eu"
                },
                "page": {
                    "render": true,
                    "wait_for": ".price",
                    "actions": [
                        { "do": "click", "selector": "#a" },
                        { "do": "fill", "selector": "#a", "value": "x" },
                        { "do": "type", "selector": "#a", "text": "x" },
                        { "do": "check", "selector": "#a" },
                        { "do": "uncheck", "selector": "#a" },
                        { "do": "press", "key": "Enter" },
                        { "do": "hover", "selector": "#a" },
                        { "do": "select", "selector": "#a", "value": "x" },
                        { "do": "scroll_to_bottom" },
                        { "do": "scroll_to", "selector": "#a" },
                        { "do": "wait_for", "selector": "#a" },
                        { "do": "wait_for_url", "contains": "/p" },
                        { "do": "wait_for_response", "contains": "/api" },
                        { "do": "upload", "selector": "#a", "file_name": "a.txt", "base64": "YQ==", "media_type": "text/plain" },
                        { "do": "go_back" },
                        { "do": "reload" },
                        { "do": "wait", "milliseconds": 10 }
                    ],
                    "viewport": { "width": 900, "height": 600 },
                    "profile": "shop",
                    "block": ["image", "font", "media", "stylesheet"],
                    "include_frames": true
                },
                "scope": { "include": "main", "exclude": ".ad" },
                "select": {},
                "limits": {
                    "snapshot_chars": 10,
                    "max_cost": 5,
                    "max_bytes": 1000,
                    "timeout_ms": 5000
                }
            }
        });
        for select in [
            json!({ "metadata": true }),
            json!({ "links": { "include": "nav", "exclude": ".ad" } }),
            json!({ "text": { "include": "main", "exclude": ".ad", "main_content": true, "max_chars": 9, "offset": 1 } }),
            json!({ "markdown": { "main_content": true } }),
            json!({ "html": { "include": "main", "exclude": ".ad", "max_chars": 9, "offset": 1 } }),
            json!({ "matches": { "query": "price", "main_content": true, "limit": 1, "max_chars": 9 } }),
            json!({ "matches": { "query": { "price": "price" } } }),
            json!({ "fields": {
                "name": "h1",
                "prices": [".price"],
                "offers": [{ "selector": ".offer", "fields": { "price": { "selector": ".price", "as": "number" } } }],
                "body": { "selector": "main", "as": "markdown", "exclude": ".ad", "max_chars": 9, "optional": true }
            } }),
        ] {
            let mut stored = stored.clone();
            stored["request"]["select"] = select;
            let restored: WatchedRead = from_value(stored.clone()).unwrap();
            assert_eq!(to_value(restored).unwrap(), stored);
        }
    }

    #[test]
    fn a_stored_watch_without_a_form_is_the_first_one_and_an_unknown_form_is_refused() {
        let request = json!({ "url": "https://shop.example/", "select": { "text": true } });
        assert!(from_value::<WatchedRead>(json!({ "request": request })).is_ok());
        assert!(from_value::<WatchedRead>(json!({ "form": 2, "request": request })).is_err());
    }
}
