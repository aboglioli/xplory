use serde::{Deserialize, Serialize};
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::reading::contract::{Asked, AskedWith, PartDto, ReadPageRequest};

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
    request: ReadPageRequest,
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
        Self::new(stored.request)
    }
}

impl From<WatchedRead> for StoredRead {
    fn from(read: WatchedRead) -> Self {
        Self {
            request: read.request,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, from_value, json, to_value};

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
}
