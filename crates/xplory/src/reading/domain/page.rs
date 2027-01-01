use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use xplory_address::WebAddress;

use super::passage_search::FoundPassages;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", from = "String")]
pub enum MetadataSource {
    OpenGraph,
    Twitter,
    Html,
    StructuredData,
    SiteResolver(String),
    Other(String),
}

const SITE_RESOLVER: &str = "site_resolver";

impl MetadataSource {
    pub fn site_resolver(name: &str) -> Self {
        Self::SiteResolver(name.to_owned())
    }
}

impl From<MetadataSource> for String {
    fn from(source: MetadataSource) -> Self {
        match source {
            MetadataSource::OpenGraph => "open_graph".to_owned(),
            MetadataSource::Twitter => "twitter".to_owned(),
            MetadataSource::Html => "html".to_owned(),
            MetadataSource::StructuredData => "structured_data".to_owned(),
            MetadataSource::SiteResolver(name) if name.is_empty() => SITE_RESOLVER.to_owned(),
            MetadataSource::SiteResolver(name) => format!("{SITE_RESOLVER}:{name}"),
            MetadataSource::Other(text) => text,
        }
    }
}

impl From<String> for MetadataSource {
    fn from(text: String) -> Self {
        match text.as_str() {
            "open_graph" => Self::OpenGraph,
            "twitter" => Self::Twitter,
            "html" => Self::Html,
            "structured_data" => Self::StructuredData,
            SITE_RESOLVER => Self::SiteResolver(String::new()),
            other => match other.strip_prefix("site_resolver:") {
                Some(name) => Self::SiteResolver(name.to_owned()),
                None => Self::Other(text),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sourced<T> {
    pub value: T,
    pub source: MetadataSource,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageMetadata {
    pub title: Option<Sourced<String>>,
    pub description: Option<Sourced<String>>,
    pub site_name: Option<Sourced<String>>,
    pub image: Option<Sourced<WebAddress>>,
    pub icon: Option<Sourced<WebAddress>>,
    pub author: Option<Sourced<String>>,
    pub language: Option<String>,
    pub canonical: Option<WebAddress>,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Anchor,
    Canonical,
    Alternate,
    Feed,
    Sitemap,
    Resource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageLink {
    #[serde(rename = "url")]
    pub address: WebAddress,
    pub text: String,
    pub rel: Vec<String>,
    pub kind: LinkKind,
    #[serde(rename = "same_site")]
    pub is_same_site: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StructuredData {
    pub linked_data: Vec<Value>,
    pub open_graph: BTreeMap<String, String>,
    pub twitter: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Stylesheet,
    Script,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageResource {
    #[serde(rename = "url")]
    pub address: WebAddress,
    pub kind: ResourceKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageSignals {
    pub text_length: usize,
    pub script_count: usize,
    pub asks_for_scripting: bool,
    pub has_empty_container: bool,
    #[serde(default)]
    pub has_empty_main: bool,
    #[serde(default)]
    pub main_text_length: usize,
    #[serde(default)]
    pub main_asks_for_scripting: bool,
    #[serde(default)]
    pub has_password_field: bool,
    #[serde(default)]
    pub has_consent_form: bool,
    pub is_plain_text: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionEvidence {
    pub has_unfilled_region: bool,
    pub has_matched_field: bool,
    pub has_unfilled_field: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtractedParts {
    pub metadata: Option<PageMetadata>,
    pub text: Option<String>,
    pub markdown: Option<String>,
    pub html: Option<String>,
    pub links: Option<Vec<PageLink>>,
    pub data: Option<StructuredData>,
    pub assets: Option<Vec<PageResource>>,
    pub matches: Option<FoundPassages>,
    pub fields: Option<serde_json::Value>,
    pub trail: Option<Vec<WebAddress>>,
    pub notes: Vec<SelectionNote>,
    pub evidence: SelectionEvidence,
    pub signals: Option<PageSignals>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionNote {
    pub option: String,
    pub gap: SelectionGap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectionGap {
    NoMatch,
    NotANumber,
    Placeholder,
    NoArticle,
    Cut,
    PageCut,
    NotMarkup,
    NotJson,
    Unavailable,
    Gated,
}

impl SelectionNote {
    pub fn new(option: impl Into<String>, gap: SelectionGap) -> Self {
        Self {
            option: option.into(),
            gap,
        }
    }
}

impl ExtractedParts {
    pub fn note_the_page_was_cut(&mut self) {
        self.notes
            .push(SelectionNote::new("page", SelectionGap::PageCut));
    }

    pub fn is_missing_a_selection(&self) -> bool {
        self.notes.iter().any(|note| {
            note.gap == SelectionGap::NoMatch
                && (note.option == "scope.include" || note.option.starts_with("select.fields."))
        })
    }
}

impl PageMetadata {
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.description.is_none() && self.image.is_none()
    }

    pub fn filled_from(mut self, other: PageMetadata) -> Self {
        self.title = self.title.or(other.title);
        self.description = self.description.or(other.description);
        self.site_name = self.site_name.or(other.site_name);
        self.image = self.image.or(other.image);
        self.icon = self.icon.or(other.icon);
        self.author = self.author.or(other.author);
        self.language = self.language.or(other.language);
        self.canonical = self.canonical.or(other.canonical);
        self.published_at = self.published_at.or(other.published_at);
        self
    }
}

impl<T> Sourced<T> {
    pub fn new(value: T, source: MetadataSource) -> Self {
        Self { value, source }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_reads_back_from_the_text_it_is_written_as() {
        for (source, text) in [
            (MetadataSource::OpenGraph, "open_graph"),
            (MetadataSource::Twitter, "twitter"),
            (MetadataSource::Html, "html"),
            (MetadataSource::StructuredData, "structured_data"),
            (
                MetadataSource::site_resolver("oembed"),
                "site_resolver:oembed",
            ),
            (MetadataSource::SiteResolver(String::new()), "site_resolver"),
        ] {
            let written = serde_json::to_string(&source).unwrap();
            assert_eq!(written, format!("\"{text}\""));
            assert_eq!(
                serde_json::from_str::<MetadataSource>(&written).unwrap(),
                source
            );
        }
    }
}
