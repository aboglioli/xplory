use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::browsing::contract::AccessibleNode;
use crate::kernel::{DomainError, Result};
use crate::reading::contract::{
    AssetDto, AssetKindDto, DataDto, ExchangeDto, FileDto, HeaderDto, HttpDto, LinkDto,
    LinkKindDto, MatchesDto, MetadataDto, NetworkDto, ReadContentDto, ReadNoteCode, ReadNoteDto,
    ScreenshotDto, SnapshotPart,
};
use crate::reading::domain::RetainedText;

use super::read_dto::ReadAnswer;

pub(super) const ANSWER_FORM: u32 = 2;

trait Stored {
    type Shown;

    fn keep(shown: Self::Shown) -> Self;
    fn restore(self) -> Self::Shown;
}

macro_rules! stored_as_is {
    ($($kind:ty),+ $(,)?) => {
        $(impl Stored for $kind {
            type Shown = Self;

            fn keep(shown: Self) -> Self {
                shown
            }

            fn restore(self) -> Self {
                self
            }
        })+
    };
}

macro_rules! stored_struct {
    ($stored:ident of $shown:ident {
        $($(#[$meta:meta])* $field:ident: $kind:ty,)*
        $(; $($option:ident: $option_kind:ty,)+)?
    }) => {
        #[derive(Serialize, Deserialize)]
        struct $stored {
            $($(#[$meta])* $field: $kind,)*
            $($(
                #[serde(default, skip_serializing_if = "Option::is_none")]
                $option: Option<$option_kind>,
            )+)?
        }

        impl Stored for $stored {
            type Shown = $shown;

            fn keep(shown: $shown) -> Self {
                let $shown { $($field,)* $($($option,)+)? } = shown;
                Self {
                    $($field: Stored::keep($field),)*
                    $($($option: Stored::keep($option),)+)?
                }
            }

            fn restore(self) -> $shown {
                $shown {
                    $($field: self.$field.restore(),)*
                    $($($option: self.$option.restore(),)+)?
                }
            }
        }
    };
}

macro_rules! stored_enum {
    ($stored:ident of $shown:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum $stored {
            $($variant,)+
        }

        impl Stored for $stored {
            type Shown = $shown;

            fn keep(shown: $shown) -> Self {
                match shown {
                    $($shown::$variant => Self::$variant,)+
                }
            }

            fn restore(self) -> $shown {
                match self {
                    $(Self::$variant => $shown::$variant,)+
                }
            }
        }
    };
}

stored_as_is!(bool, u16, u32, u64, usize, String, Value);

impl<T: Stored> Stored for Option<T> {
    type Shown = Option<T::Shown>;

    fn keep(shown: Self::Shown) -> Self {
        shown.map(T::keep)
    }

    fn restore(self) -> Self::Shown {
        self.map(T::restore)
    }
}

impl<T: Stored> Stored for Vec<T> {
    type Shown = Vec<T::Shown>;

    fn keep(shown: Self::Shown) -> Self {
        shown.into_iter().map(T::keep).collect()
    }

    fn restore(self) -> Self::Shown {
        self.into_iter().map(T::restore).collect()
    }
}

impl<T: Stored> Stored for BTreeMap<String, T> {
    type Shown = BTreeMap<String, T::Shown>;

    fn keep(shown: Self::Shown) -> Self {
        shown
            .into_iter()
            .map(|(name, value)| (name, T::keep(value)))
            .collect()
    }

    fn restore(self) -> Self::Shown {
        self.into_iter()
            .map(|(name, value)| (name, value.restore()))
            .collect()
    }
}

#[derive(Serialize, Deserialize)]
struct StoredAnswer {
    #[serde(default)]
    form: u32,
    #[serde(default)]
    retained: StoredSnapshot,
    content: Option<StoredContentParts>,
    #[serde(default)]
    notes: Vec<StoredNote>,
    #[serde(default)]
    trail: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct StoredSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<RetainedText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    markdown: Option<RetainedText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    html: Option<RetainedText>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredGroup<T> {
    Single(Vec<T>),
    Named(BTreeMap<String, Vec<T>>),
}

stored_struct!(StoredContentParts of ReadContentDto {
    ;
    metadata: StoredMetadata,
    text: String,
    markdown: String,
    html: String,
    links: Vec<StoredLink>,
    data: StoredData,
    assets: Vec<StoredAsset>,
    matches: StoredMatches,
    fields: Value,
    http: StoredHttp,
    screenshot: StoredScreenshot,
    network: StoredNetwork,
    accessibility: Vec<StoredNode>,
    file: StoredFile,
});

stored_struct!(StoredMetadata of MetadataDto {
    #[serde(default)]
    sources: BTreeMap<String, String>,
    ;
    title: String,
    description: String,
    site_name: String,
    image: String,
    icon: String,
    author: String,
    language: String,
    canonical: String,
    published_at: String,
});

stored_struct!(StoredLink of LinkDto {
    url: String,
    text: String,
    rel: Vec<String>,
    kind: StoredLinkKind,
    same_site: bool,
});

stored_enum!(StoredLinkKind of LinkKindDto {
    Anchor, Canonical, Alternate, Feed, Sitemap, Resource,
});

stored_struct!(StoredData of DataDto {
    linked_data: Vec<Value>,
    open_graph: BTreeMap<String, String>,
    twitter: BTreeMap<String, String>,
});

stored_struct!(StoredAsset of AssetDto {
    url: String,
    kind: StoredAssetKind,
});

stored_enum!(StoredAssetKind of AssetKindDto { Stylesheet, Script });

stored_struct!(StoredHttp of HttpDto {
    headers: Vec<StoredHeader>,
    redirects: u32,
    elapsed_ms: u64,
    truncated: bool,
});

stored_struct!(StoredHeader of HeaderDto {
    name: String,
    value: String,
});

stored_struct!(StoredScreenshot of ScreenshotDto {
    media_type: String,
    bytes: u64,
    ;
    url: String,
    base64: String,
});

stored_struct!(StoredFile of FileDto {
    name: String,
    media_type: String,
    bytes: u64,
    ;
    url: String,
    base64: String,
});

stored_struct!(StoredExchange of ExchangeDto {
    url: String,
    method: String,
    resource_kind: String,
    #[serde(default)]
    truncated: bool,
    ;
    status: u16,
    content_type: String,
    body: Value,
});

stored_struct!(StoredNode of AccessibleNode {
    role: String,
    ;
    name: String,
    value: String,
});

stored_struct!(StoredNote of ReadNoteDto {
    option: String,
    code: StoredNoteCode,
    ;
    total_chars: usize,
    retained_chars: usize,
    offset: usize,
    returned_chars: usize,
    next_offset: usize,
});

stored_enum!(StoredNoteCode of ReadNoteCode {
    NoMatch, NotANumber, Placeholder, NoArticle, Cut, PageCut, NotMarkup, NotJson, Unavailable,
    Gated,
});

type StoredMatches = StoredGroup<String>;
type StoredNetwork = StoredGroup<StoredExchange>;

impl Stored for StoredMatches {
    type Shown = MatchesDto;

    fn keep(shown: MatchesDto) -> Self {
        match shown {
            MatchesDto::One(passages) => Self::Single(passages),
            MatchesDto::Named(passages) => Self::Named(passages),
        }
    }

    fn restore(self) -> MatchesDto {
        match self {
            Self::Single(passages) => MatchesDto::One(passages),
            Self::Named(passages) => MatchesDto::Named(passages),
        }
    }
}

impl Stored for StoredNetwork {
    type Shown = NetworkDto;

    fn keep(shown: NetworkDto) -> Self {
        match shown {
            NetworkDto::Single(exchanges) => Self::Single(Stored::keep(exchanges)),
            NetworkDto::Named(exchanges) => Self::Named(Stored::keep(exchanges)),
        }
    }

    fn restore(self) -> NetworkDto {
        match self {
            Self::Single(exchanges) => NetworkDto::Single(exchanges.restore()),
            Self::Named(exchanges) => NetworkDto::Named(exchanges.restore()),
        }
    }
}

impl Stored for StoredSnapshot {
    type Shown = BTreeMap<SnapshotPart, RetainedText>;

    fn keep(mut shown: Self::Shown) -> Self {
        Self {
            text: shown.remove(&SnapshotPart::Text),
            markdown: shown.remove(&SnapshotPart::Markdown),
            html: shown.remove(&SnapshotPart::Html),
        }
    }

    fn restore(self) -> Self::Shown {
        [
            (SnapshotPart::Text, self.text),
            (SnapshotPart::Markdown, self.markdown),
            (SnapshotPart::Html, self.html),
        ]
        .into_iter()
        .filter_map(|(part, retained)| Some((part, retained?)))
        .collect()
    }
}

pub(super) fn encoded(answer: &ReadAnswer) -> Result<Vec<u8>> {
    let ReadAnswer {
        retained,
        content,
        notes,
        trail,
    } = answer.clone();
    serde_json::to_vec(&StoredAnswer {
        form: ANSWER_FORM,
        retained: Stored::keep(retained),
        content: Stored::keep(content),
        notes: Stored::keep(notes),
        trail,
    })
    .map_err(|_| DomainError::unavailable("the read content could not be stored"))
}

pub(super) fn decoded(body: &[u8]) -> Result<ReadAnswer> {
    let stored: StoredAnswer = serde_json::from_slice(body)
        .map_err(|_| DomainError::unavailable("the stored content of this read is damaged"))?;
    if stored.form > ANSWER_FORM {
        return Err(DomainError::unavailable(
            "the stored content of this read was written by a newer version of this server",
        ));
    }
    Ok(ReadAnswer {
        retained: stored.retained.restore(),
        content: stored.content.restore(),
        notes: stored.notes.restore(),
        trail: stored.trail,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{from_slice, json, to_vec};

    use super::*;

    fn every_part() -> Value {
        json!({
            "form": ANSWER_FORM,
            "retained": {
                "text": { "text": "Nova", "total": 9 },
                "markdown": { "text": "# Nova", "total": 6 },
                "html": { "text": "<h1>", "total": 13 }
            },
            "content": {
                "metadata": {
                    "title": "Nova",
                    "description": "Headphones",
                    "site_name": "Shop",
                    "image": "https://shop.example/a.png",
                    "icon": "https://shop.example/i.png",
                    "author": "Ana",
                    "language": "en",
                    "canonical": "https://shop.example/p/1",
                    "published_at": "2026-01-02",
                    "sources": { "title": "open_graph" }
                },
                "text": "Nova",
                "markdown": "# Nova",
                "html": "<h1>Nova</h1>",
                "links": [
                    { "url": "https://shop.example/", "text": "Home", "rel": ["me"], "kind": "anchor", "same_site": true },
                    { "url": "https://shop.example/feed", "text": "", "rel": [], "kind": "feed", "same_site": true }
                ],
                "data": {
                    "linked_data": [{ "@type": "Product" }],
                    "open_graph": { "title": "Nova" },
                    "twitter": { "card": "summary" }
                },
                "assets": [
                    { "url": "https://shop.example/a.css", "kind": "stylesheet" },
                    { "url": "https://shop.example/a.js", "kind": "script" }
                ],
                "matches": { "price": ["99"] },
                "fields": { "price": 99.5, "offers": [{ "name": null }] },
                "http": {
                    "headers": [{ "name": "content-type", "value": "text/html" }],
                    "redirects": 1,
                    "elapsed_ms": 20,
                    "truncated": true
                },
                "screenshot": { "media_type": "image/png", "bytes": 3, "base64": "cG5n" },
                "network": [{
                    "url": "https://shop.example/api",
                    "method": "GET",
                    "resource_kind": "fetch",
                    "truncated": false,
                    "status": 200,
                    "content_type": "application/json",
                    "body": { "price": 99 }
                }],
                "accessibility": [{ "role": "button", "name": "Buy", "value": "1" }],
                "file": { "name": "a.pdf", "media_type": "application/pdf", "bytes": 3, "base64": "cGRm" }
            },
            "notes": [{
                "option": "select.text",
                "code": "cut",
                "total_chars": 9,
                "retained_chars": 4,
                "offset": 0,
                "returned_chars": 4,
                "next_offset": 4
            }],
            "trail": ["https://shop.example/p/2"]
        })
    }

    fn stored_again(stored: &Value) -> Value {
        let answer = decoded(&to_vec(stored).unwrap()).unwrap();
        from_slice(&encoded(&answer).unwrap()).unwrap()
    }

    #[test]
    fn a_stored_answer_keeps_its_exact_form() {
        assert_eq!(stored_again(&every_part()), every_part());
        let mut grouped = every_part();
        grouped["content"]["matches"] = json!(["99"]);
        grouped["content"]["network"] = json!({ "prices": [] });
        assert_eq!(stored_again(&grouped), grouped);
    }

    #[test]
    fn an_answer_stored_before_forms_were_numbered_still_opens() {
        let older = json!({ "content": { "text": "Nova" } });
        let answer = decoded(&to_vec(&older).unwrap()).unwrap();
        assert_eq!(answer.content.unwrap().text.as_deref(), Some("Nova"));
        assert!(answer.notes.is_empty() && answer.trail.is_empty());
    }

    #[test]
    fn an_answer_from_a_newer_version_is_refused_and_not_misread() {
        let newer = json!({ "form": ANSWER_FORM + 1, "content": { "text": "Nova" } });
        let refused = decoded(&to_vec(&newer).unwrap()).unwrap_err();
        assert!(refused.to_string().contains("newer version"), "{refused}");
        assert!(decoded(b"{").is_err());
    }
}
