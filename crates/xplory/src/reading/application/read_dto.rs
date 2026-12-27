use std::collections::BTreeMap;
use std::result::Result as StdResult;

use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::browsing::contract::AccessibleNode;
use crate::kernel::{DomainError, ErrorCode, RetryAdvice};
use crate::reading::domain::{
    ExtractedParts, FailureCode, LinkKind, NetworkExchange, PageLink, PageMetadata, PageResource,
    Part, ReadOutcome, ReadRecord, ResourceKind, SelectionGap, SelectionNote, Sourced,
    StructuredData, TraceOutcome, TraceStep,
};

/// One part of a page. `screenshot`, `network` and `accessibility` need a browser. The parts an option names are
/// asked for with that option alone: `fields` with `select.fields`, `matches` with `select.query`, `captured` with
/// `page.capture`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WantedPart {
    /// Title, description, image, icon and the like.
    Metadata,
    /// The visible text, without markup.
    Text,
    /// The content with its structure kept: headings, lists, links, tables.
    Markdown,
    /// The markup of the page, after `select`.
    Html,
    /// The links of the page.
    Links,
    /// The data the site embeds for machines: JSON-LD, OpenGraph, Twitter cards.
    Data,
    /// The stylesheets and scripts the page references.
    Assets,
    /// The HTTP facts of the answer: headers, redirects, time.
    Http,
    /// A PNG of the page.
    Screenshot,
    /// The requests the page made.
    Network,
    /// The accessibility tree of the page.
    Accessibility,
    /// The answer of the site as it was sent, whatever it is: an image, a PDF, an archive.
    File,
}

/// A read of one page. `ok` says whether the page was read; when it was not, `failure` says why
/// and the HTTP status of this answer is still 200.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadDto {
    /// The id of this read in your history: `GET /v1/reads/{id}`.
    pub id: String,
    pub ok: bool,
    /// The address asked for.
    pub url: String,
    /// The address that answered, after redirects. Absent when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    /// The HTTP status of the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// How the page was read, as `kind` or `kind:implementation`: `fetch`, `partial`,
    /// `site:oembed`, `browser:cdp`, `program:<name>`.
    #[cfg_attr(feature = "openapi", schema(example = "browser:cdp"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// Whether this answer was served from an earlier read instead of asking the site again.
    pub cached: bool,
    /// The read this answer was served from, when `cached`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_from: Option<String>,
    /// When the read this answer was served from was made, as RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_at: Option<String>,
    /// Cost units charged for this read. A cached answer costs 0.
    pub cost: u64,
    pub elapsed_ms: u64,
    /// RFC 3339.
    pub recorded_at: String,
    /// Present when `ok` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureDto>,
    /// The parts asked for in `want`. Absent in history lists and when the read failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ReadContentDto>,
    /// Every way that was tried, in order.
    pub trace: Vec<TraceStepDto>,
}

/// Why something could not be done, in the same shape wherever it is reported.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureDto {
    pub code: FailureCodeDto,
    /// One sentence for a person.
    pub detail: String,
    /// What to do next.
    pub retry: RetryAdvice,
    /// How long to wait before trying again, when the server knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCodeDto {
    /// The address is private, local or otherwise not allowed.
    BlockedAddress,
    /// The site's robots.txt forbids it and this server obeys it.
    RobotsDisallowed,
    Timeout,
    /// The page is larger than the limit.
    TooLarge,
    /// The site answered with an error status.
    HttpError,
    /// The site could not be reached.
    Unreachable,
    /// The content is not something this server reads.
    UnsupportedContent,
    /// A selector matched nothing or is not valid.
    InvalidSelection,
    /// The next step costs more than `limits.max_cost` allows.
    BudgetExceeded,
    /// No browser is available.
    RenderUnavailable,
    ProgramFailed,
    /// The profile is in use by another page.
    ProfileBusy,
    /// The request is not valid.
    Validation,
    NotFound,
    Conflict,
    Forbidden,
    Unauthorized,
    /// A rate or cost limit was reached.
    Limited,
    Unavailable,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceStepDto {
    /// The way tried, named like `via`.
    pub step: String,
    pub outcome: StepOutcomeDto,
    pub detail: String,
    pub elapsed_ms: u64,
    pub cost: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcomeDto {
    /// This way gave the answer.
    Answered,
    /// This way read the page but not enough of it; the next way was tried.
    Insufficient,
    Failed,
    /// Not tried: it costs more than the budget of the read.
    Skipped,
}

/// One key per part asked for in `want`; parts not asked for are absent.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadContentDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<MetadataDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<LinkDto>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<DataDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<Vec<AssetDto>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matches: Option<Vec<String>>,
    /// The values named in `select.fields`, in the shape they were asked for. What was not found is `null`, or an
    /// empty list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub fields: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<HttpDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<ScreenshotDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Vec<ExchangeDto>>,
    /// The responses the page received from the addresses in `page.capture`, with their bodies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured: Option<Vec<ExchangeDto>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<Vec<AccessibleNode>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileDto>,
    /// What a program returned, when the read went through one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Value>))]
    pub program: Option<Value>,
    /// The parts that are not whole. While one has a `next_offset`, there is more of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub truncated: Vec<TruncatedPartDto>,
    /// What an option of `select` could not do: a selector that matched nothing, an article that was not found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<SelectionNoteDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub(super) trail: Option<Vec<String>>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionNoteDto {
    /// The option, with dots for nesting: `select.fields.offers.price`.
    pub option: String,
    pub code: SelectionGapDto,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionGapDto {
    /// Nothing on the page matches it.
    NoMatch,
    /// It matched, but at least one match has no number in it.
    NotANumber,
    /// No article was found, so the content is that of the whole page.
    NoArticle,
    /// Too many or too long: the rest was left out.
    Cut,
    /// The page is longer than this server reads from a browser: its end was left out.
    PageCut,
    /// The document is not a web page: a PDF, a text or a JSON has no elements for a CSS selector.
    NotMarkup,
}

/// What the page or its site says about itself. What is not known is absent.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_name: Option<String>,
    /// The address of the image that represents the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The address of the icon of the site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// BCP 47.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Where `title`, `description`, `site_name`, `image`, `icon` and `author` were found, by name: `open_graph`,
    /// `twitter`, `html`, `structured_data` or `site_resolver:<name>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkDto {
    pub url: String,
    pub text: String,
    pub rel: Vec<String>,
    pub kind: LinkKindDto,
    pub same_site: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKindDto {
    Anchor,
    Canonical,
    Alternate,
    Feed,
    Sitemap,
    Resource,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DataDto {
    /// The JSON-LD blocks of the page, as written by the site.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<Value>))]
    pub linked_data: Vec<Value>,
    /// OpenGraph properties by name, without the `og:` prefix.
    pub open_graph: BTreeMap<String, String>,
    /// Twitter card properties by name, without the `twitter:` prefix.
    pub twitter: BTreeMap<String, String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetDto {
    pub url: String,
    pub kind: AssetKindDto,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKindDto {
    Stylesheet,
    Script,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpDto {
    /// As received. `set-cookie` is redacted when the read carried credentials.
    pub headers: Vec<HeaderDto>,
    pub redirects: u32,
    pub elapsed_ms: u64,
    /// Whether the body was cut at the size limit.
    pub truncated: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderDto {
    /// Lowercase.
    pub name: String,
    pub value: String,
}

/// A screenshot is fetched from `url`; it is also inlined as `base64` when the read asked for
/// `page.inline_screenshot`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotDto {
    pub media_type: String,
    pub bytes: u64,
    /// A path on this server that answers the image to the key that made the read. Absent in a
    /// session read, whose image comes only as `base64`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
}

/// The bytes the site sent, kept on this server for as long as the read.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDto {
    /// The name the site gave it, or the end of its address.
    pub name: String,
    pub media_type: String,
    pub bytes: u64,
    /// A path on this server that answers the file to the key that made the read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub(super) base64: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeDto {
    pub url: String,
    pub method: String,
    /// Absent when no answer came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// What the browser asked for: `document`, `xhr`, `fetch`, `script`, `image` and the like.
    pub resource_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Only on captured responses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub truncated: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruncatedPartDto {
    pub part: WantedPart,
    /// The length of the whole part, in characters.
    pub total_chars: usize,
    /// Where the returned piece starts.
    pub offset: usize,
    pub returned_chars: usize,
    /// Repeat the request with this as `select.offset` to read on. Absent when the end was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

impl WantedPart {
    pub const ALL: [Self; 12] = [
        Self::Metadata,
        Self::Text,
        Self::Markdown,
        Self::Html,
        Self::Links,
        Self::Data,
        Self::Assets,
        Self::Http,
        Self::Screenshot,
        Self::Network,
        Self::Accessibility,
        Self::File,
    ];
}

impl ReadDto {
    pub fn new(record: &ReadRecord, content: Option<ReadContentDto>) -> Self {
        let (via, failure, cached_from) = match record.outcome() {
            ReadOutcome::Resolved { way, .. } => (Some(way.to_string()), None, None),
            ReadOutcome::ServedFromCache { source, .. } => (None, None, Some(source.to_string())),
            ReadOutcome::Failed(failure) => (
                None,
                Some(FailureDto {
                    code: failure.code().into(),
                    detail: failure.detail().to_owned(),
                    retry: record.retry().unwrap_or(RetryAdvice::Never),
                    retry_after_seconds: None,
                }),
                None,
            ),
        };
        let id = record.id().to_string();
        Self {
            ok: failure.is_none(),
            url: record.intent().address.as_str().to_owned(),
            final_url: record
                .content()
                .map(|content| content.final_address.as_str().to_owned()),
            status: record.content().map(|content| content.status),
            via,
            cached: cached_from.is_some(),
            cached_from,
            cached_at: None,
            cost: record.effort().cost.units(),
            elapsed_ms: record.effort().elapsed_ms,
            recorded_at: record.recorded_at().to_rfc3339(),
            failure,
            content: content.map(|content| content.linking_what_is_stored_with(&id)),
            trace: record
                .effort()
                .trace
                .iter()
                .map(TraceStepDto::from)
                .collect(),
            id,
        }
    }

    pub fn served_from(mut self, source: &ReadRecord) -> Self {
        if let ReadOutcome::Resolved { way, .. } = source.outcome() {
            self.via = Some(way.to_string());
        }
        self.cached_at = Some(source.recorded_at().to_rfc3339());
        self
    }

    pub fn inlining_the_screenshot(mut self, inlined: Option<String>) -> Self {
        if let Some(screenshot) = self
            .content
            .as_mut()
            .and_then(|content| content.screenshot.as_mut())
        {
            screenshot.base64 = inlined;
        }
        self
    }
}

impl ReadContentDto {
    pub fn inlined_screenshot(&self) -> Option<String> {
        self.screenshot
            .as_ref()
            .and_then(|screenshot| screenshot.base64.clone())
    }

    fn linking_what_is_stored_with(mut self, read_id: &str) -> Self {
        if let Some(file) = self.file.as_mut() {
            file.base64 = None;
            file.url = Some(format!("/v1/reads/{read_id}/file"));
        }
        if let Some(screenshot) = self.screenshot.as_mut() {
            if let Some(encoded) = screenshot.base64.take() {
                let padding = encoded
                    .bytes()
                    .rev()
                    .take_while(|byte| *byte == b'=')
                    .count();
                screenshot.bytes = (encoded.len() / 4 * 3).saturating_sub(padding) as u64;
            }
            screenshot.url = Some(format!("/v1/reads/{read_id}/screenshot"));
        }
        self
    }
}

impl FailureDto {
    pub fn of(error: &DomainError) -> Self {
        Self {
            code: error.code().into(),
            detail: error.to_string(),
            retry: error.retry(),
            retry_after_seconds: error.retry_after().map(|wait| wait.as_secs().max(1)),
        }
    }

    pub fn new(code: FailureCodeDto, detail: impl Into<String>, retry: RetryAdvice) -> Self {
        Self {
            code,
            detail: detail.into(),
            retry,
            retry_after_seconds: None,
        }
    }
}

impl From<FailureCode> for FailureCodeDto {
    fn from(code: FailureCode) -> Self {
        match code {
            FailureCode::BlockedAddress => Self::BlockedAddress,
            FailureCode::RobotsDisallowed => Self::RobotsDisallowed,
            FailureCode::Timeout => Self::Timeout,
            FailureCode::TooLarge => Self::TooLarge,
            FailureCode::HttpError => Self::HttpError,
            FailureCode::Unreachable => Self::Unreachable,
            FailureCode::UnsupportedContent => Self::UnsupportedContent,
            FailureCode::InvalidSelection => Self::InvalidSelection,
            FailureCode::BudgetExceeded => Self::BudgetExceeded,
            FailureCode::RenderUnavailable => Self::RenderUnavailable,
            FailureCode::ProgramFailed => Self::ProgramFailed,
            FailureCode::ProfileBusy => Self::ProfileBusy,
        }
    }
}

impl From<ErrorCode> for FailureCodeDto {
    fn from(code: ErrorCode) -> Self {
        match code {
            ErrorCode::Validation => Self::Validation,
            ErrorCode::NotFound => Self::NotFound,
            ErrorCode::Conflict => Self::Conflict,
            ErrorCode::Forbidden => Self::Forbidden,
            ErrorCode::Unauthorized => Self::Unauthorized,
            ErrorCode::Limited => Self::Limited,
            ErrorCode::Unavailable => Self::Unavailable,
        }
    }
}

impl From<&TraceStep> for TraceStepDto {
    fn from(step: &TraceStep) -> Self {
        Self {
            step: step.step.clone(),
            outcome: match step.outcome {
                TraceOutcome::Answered => StepOutcomeDto::Answered,
                TraceOutcome::Insufficient => StepOutcomeDto::Insufficient,
                TraceOutcome::Failed => StepOutcomeDto::Failed,
                TraceOutcome::Skipped => StepOutcomeDto::Skipped,
            },
            detail: step.detail.clone(),
            elapsed_ms: step.elapsed_ms,
            cost: step.cost.units(),
        }
    }
}

impl From<PageMetadata> for MetadataDto {
    fn from(metadata: PageMetadata) -> Self {
        let mut sources = BTreeMap::new();
        Self {
            title: told(&mut sources, "title", metadata.title),
            description: told(&mut sources, "description", metadata.description),
            site_name: told(&mut sources, "site_name", metadata.site_name),
            image: told(&mut sources, "image", metadata.image),
            icon: told(&mut sources, "icon", metadata.icon),
            author: told(&mut sources, "author", metadata.author),
            language: metadata.language,
            canonical: metadata
                .canonical
                .map(|address| address.as_str().to_owned()),
            published_at: metadata.published_at,
            sources,
        }
    }
}

fn told<T: ToString>(
    sources: &mut BTreeMap<String, String>,
    name: &str,
    sourced: Option<Sourced<T>>,
) -> Option<String> {
    let sourced = sourced?;
    sources.insert(name.to_owned(), sourced.source.into());
    Some(sourced.value.to_string())
}

impl From<PageLink> for LinkDto {
    fn from(link: PageLink) -> Self {
        Self {
            url: link.address.as_str().to_owned(),
            text: link.text,
            rel: link.rel,
            kind: match link.kind {
                LinkKind::Anchor => LinkKindDto::Anchor,
                LinkKind::Canonical => LinkKindDto::Canonical,
                LinkKind::Alternate => LinkKindDto::Alternate,
                LinkKind::Feed => LinkKindDto::Feed,
                LinkKind::Sitemap => LinkKindDto::Sitemap,
                LinkKind::Resource => LinkKindDto::Resource,
            },
            same_site: link.is_same_site,
        }
    }
}

impl From<StructuredData> for DataDto {
    fn from(data: StructuredData) -> Self {
        Self {
            linked_data: data.linked_data,
            open_graph: data.open_graph,
            twitter: data.twitter,
        }
    }
}

impl From<PageResource> for AssetDto {
    fn from(resource: PageResource) -> Self {
        Self {
            url: resource.address.as_str().to_owned(),
            kind: match resource.kind {
                ResourceKind::Stylesheet => AssetKindDto::Stylesheet,
                ResourceKind::Script => AssetKindDto::Script,
            },
        }
    }
}

impl From<NetworkExchange> for ExchangeDto {
    fn from(exchange: NetworkExchange) -> Self {
        Self {
            url: exchange.address,
            method: exchange.method,
            status: exchange.status,
            resource_kind: exchange.resource_kind,
            content_type: exchange.content_type,
            body: exchange.body,
            truncated: exchange.is_truncated,
        }
    }
}

impl<'de> Deserialize<'de> for WantedPart {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> StdResult<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        if let Some(part) = Self::ALL
            .into_iter()
            .find(|part| Part::from(*part).as_str() == name)
        {
            return Ok(part);
        }
        let option = match name.as_str() {
            "fields" => "select.fields",
            "matches" => "select.query",
            "captured" => "page.capture",
            _ => {
                let known = Self::ALL.map(|part| Part::from(part).as_str()).join(", ");
                return Err(D::Error::custom(format!(
                    "there is no part {name}; ask for any of {known}"
                )));
            }
        };
        Err(D::Error::custom(format!(
            "{name} is not asked for in want: send {option} and it comes back"
        )))
    }
}

impl From<WantedPart> for Part {
    fn from(part: WantedPart) -> Self {
        match part {
            WantedPart::Metadata => Self::Metadata,
            WantedPart::Text => Self::Text,
            WantedPart::Markdown => Self::Markdown,
            WantedPart::Html => Self::Html,
            WantedPart::Links => Self::Links,
            WantedPart::Data => Self::Data,
            WantedPart::Assets => Self::Assets,
            WantedPart::Http => Self::Http,
            WantedPart::Screenshot => Self::Screenshot,
            WantedPart::Network => Self::Network,
            WantedPart::Accessibility => Self::Accessibility,
            WantedPart::File => Self::File,
        }
    }
}

impl From<SelectionNote> for SelectionNoteDto {
    fn from(note: SelectionNote) -> Self {
        Self {
            option: note.option,
            code: match note.gap {
                SelectionGap::NoMatch => SelectionGapDto::NoMatch,
                SelectionGap::NotANumber => SelectionGapDto::NotANumber,
                SelectionGap::NoArticle => SelectionGapDto::NoArticle,
                SelectionGap::Cut => SelectionGapDto::Cut,
                SelectionGap::PageCut => SelectionGapDto::PageCut,
                SelectionGap::NotMarkup => SelectionGapDto::NotMarkup,
            },
        }
    }
}

impl ReadContentDto {
    pub(super) fn of(extracted: ExtractedParts, offset: usize, max_chars: usize) -> Self {
        let mut truncated = Vec::new();
        let mut bounded = |part: WantedPart, whole: Option<String>| {
            whole.map(|text| {
                let total_chars = text.chars().count();
                if offset == 0 && total_chars <= max_chars {
                    return text;
                }
                let offset = offset.min(total_chars);
                let returned_chars = max_chars.min(total_chars - offset);
                let end = offset + returned_chars;
                let piece: String = text.chars().skip(offset).take(returned_chars).collect();
                truncated.push(TruncatedPartDto {
                    part,
                    total_chars,
                    offset,
                    returned_chars,
                    next_offset: (end < total_chars).then_some(end),
                });
                piece
            })
        };
        let text = bounded(WantedPart::Text, extracted.text);
        let markdown = bounded(WantedPart::Markdown, extracted.markdown);
        let html = bounded(WantedPart::Html, extracted.html);
        Self {
            metadata: extracted.metadata.map(MetadataDto::from),
            text,
            markdown,
            html,
            links: extracted
                .links
                .map(|links| links.into_iter().map(LinkDto::from).collect()),
            data: extracted.data.map(DataDto::from),
            assets: extracted
                .assets
                .map(|assets| assets.into_iter().map(AssetDto::from).collect()),
            matches: extracted.matches,
            fields: extracted.fields,
            truncated,
            notes: extracted
                .notes
                .into_iter()
                .map(SelectionNoteDto::from)
                .collect(),
            trail: extracted
                .trail
                .map(|trail| trail.iter().map(ToString::to_string).collect()),
            ..Self::default()
        }
    }
}
