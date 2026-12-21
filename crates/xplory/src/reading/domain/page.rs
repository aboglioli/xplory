use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use xplory_address::WebAddress;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataSource {
    OpenGraph,
    Twitter,
    Html,
    StructuredData,
    SiteResolver,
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
    pub address: WebAddress,
    pub text: String,
    pub rel: Vec<String>,
    pub kind: LinkKind,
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
    pub address: WebAddress,
    pub kind: ResourceKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageSignals {
    pub text_length: usize,
    pub script_count: usize,
    pub asks_for_scripting: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtractedParts {
    pub metadata: Option<PageMetadata>,
    pub text: Option<String>,
    pub markdown: Option<String>,
    pub html: Option<String>,
    pub links: Option<Vec<PageLink>>,
    pub structured: Option<StructuredData>,
    pub resources: Option<Vec<PageResource>>,
    pub excerpts: Option<Vec<String>>,
    pub signals: PageSignals,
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
