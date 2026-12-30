use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::browsing::contract::AccessibleNode;
use crate::kernel::{DomainError, ErrorCode, InvalidReason, RetryAdvice};
use crate::reading::domain::{
    ExtractedParts, FailureCode, FoundPassages, LinkKind, NetworkExchange, PageLink, PageMetadata,
    PageResource, Part, ReadOutcome, ReadRecord, ResourceKind, SelectionGap, SelectionNote,
    Shortfall, Sourced, StepReason, StructuredData, TextWindow, TraceOutcome, TraceStep,
};

use super::selection::TextWindows;

/// One part of a page, named like its key in `select` and in `content`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PartDto {
    Metadata,
    Text,
    Markdown,
    Html,
    Links,
    Data,
    Assets,
    Http,
    Matches,
    Fields,
    Screenshot,
    Network,
    Accessibility,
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
    /// `site:oembed`, `browser:cdp`.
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
    /// The parts asked for in `select`, under the same keys. Absent in history lists and when the read failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ReadContentDto>,
    /// What came back incomplete and why: a selector that matched nothing, a part that was cut. Absent when nothing did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ReadNoteDto>,
    #[serde(skip)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub(super) trail: Vec<String>,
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
    /// The fields of the request that were refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldErrorDto>,
}

/// One field of a request that was refused, and why.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldErrorDto {
    /// Where it is in the request, with dots and indexes: `select.fields.price`, `reads[2].url`.
    pub field: String,
    pub reason: InvalidReason,
    /// The option it does not go with, when `reason` is `conflict`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflicts_with: Option<String>,
    /// One sentence for a person.
    pub message: String,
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
    ActionFailed,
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
    /// Why this way did not give the answer. Absent when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StepReasonDto>,
    /// One sentence for a person.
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

/// What was missing when a step was `insufficient`, or the code of the failure when it `failed` or was `skipped`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StepReasonDto {
    Shortfall(ShortfallDto),
    Failure(FailureCodeDto),
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortfallDto {
    /// `scope` or a field that is not optional matched nothing, and the page runs scripts.
    MissingSelection,
    /// The page has no text yet: its scripts still have to write it.
    MissingText,
    /// The page has no title.
    MissingTitle,
    /// This way only describes the page, and more was asked for.
    MissingParts,
}

/// One key per part asked for in `select`; parts not asked for are absent.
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
    pub matches: Option<MatchesDto>,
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
    pub network: Option<NetworkDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<Vec<AccessibleNode>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileDto>,
}

/// The passages of `select.matches`, in the shape of its `query`: a list for one query, or a list under each name.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MatchesDto {
    One(Vec<String>),
    Named(BTreeMap<String, Vec<String>>),
}

/// Something an option asked for that came back incomplete.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadNoteDto {
    /// The option, with dots for nesting: `select.fields.offers.price`.
    pub option: String,
    pub code: ReadNoteCode,
    /// The length of the whole part, in characters, when a text was cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_chars: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_chars: Option<usize>,
    /// Where the returned piece starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_chars: Option<usize>,
    /// Repeat the request with this as the `offset` of the same part to read on. Absent when the end was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadNoteCode {
    /// Nothing on the page matches it.
    NoMatch,
    /// It matched, but at least one match has no number in it.
    NotANumber,
    /// The value looks like the text a page shows while it loads, such as `Loading...`, and not like the value itself.
    Placeholder,
    /// No article was found, so the content is that of the whole page.
    NoArticle,
    /// Too many or too long: the rest was left out.
    Cut,
    /// The page is longer than this server reads from a browser: its end was left out.
    PageCut,
    /// The document is not a web page: a PDF, a text or a JSON has no elements for a CSS selector.
    NotMarkup,
    /// The body of a request is not one whole JSON document, so nothing was taken from it.
    NotJson,
    /// It could not be had: the browser did not keep the body of a request or it is not text, or the page did not load and
    /// only the site's own description of it came back.
    Unavailable,
    /// The page looks like a sign-in or a consent page that stands before the content you asked for.
    Gated,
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
/// `select.screenshot.inline`.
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NetworkDto {
    Single(Vec<ExchangeDto>),
    Named(BTreeMap<String, Vec<ExchangeDto>>),
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Only with `select.network.body`: the text of the answer, or the values taken from its JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Value>))]
    pub body: Option<Value>,
    /// The end of `body` was left out. Absent when it is whole.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotPart {
    Text,
    Markdown,
    Html,
}

impl SnapshotPart {
    fn option(self) -> &'static str {
        match self {
            Self::Text => "select.text",
            Self::Markdown => "select.markdown",
            Self::Html => "select.html",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ReadAnswer {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    snapshots: BTreeMap<SnapshotPart, String>,
    pub(super) content: Option<ReadContentDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) notes: Vec<ReadNoteDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) trail: Vec<String>,
}

impl ReadDto {
    pub(super) fn new(record: &ReadRecord, answer: Option<ReadAnswer>) -> Self {
        let ReadAnswer {
            content,
            notes,
            trail,
            ..
        } = answer.unwrap_or_default();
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
                    errors: Vec::new(),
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
            content: record
                .content()
                .and(content)
                .map(|content| content.linking_what_is_stored_with(&id)),
            notes,
            trail,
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

impl ScreenshotDto {
    pub(super) fn png(image: impl AsRef<[u8]>) -> Self {
        let image = image.as_ref();
        Self {
            media_type: "image/png".to_owned(),
            bytes: image.len() as u64,
            url: None,
            base64: Some(STANDARD.encode(image)),
        }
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
            screenshot.base64 = None;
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
            errors: FieldErrorDto::of(error).into_iter().collect(),
        }
    }

    pub fn new(code: FailureCodeDto, detail: impl Into<String>, retry: RetryAdvice) -> Self {
        Self {
            code,
            detail: detail.into(),
            retry,
            retry_after_seconds: None,
            errors: Vec::new(),
        }
    }
}

impl FieldErrorDto {
    fn of(error: &DomainError) -> Option<Self> {
        let DomainError::Validation {
            field,
            message,
            reason,
            conflicts_with,
        } = error
        else {
            return None;
        };
        Some(Self {
            field: field.clone(),
            reason: *reason,
            conflicts_with: conflicts_with.clone(),
            message: message.clone(),
        })
    }
}

impl From<StepReason> for StepReasonDto {
    fn from(reason: StepReason) -> Self {
        match reason {
            StepReason::Shortfall(shortfall) => Self::Shortfall(match shortfall {
                Shortfall::Selection => ShortfallDto::MissingSelection,
                Shortfall::Text => ShortfallDto::MissingText,
                Shortfall::Title => ShortfallDto::MissingTitle,
                Shortfall::Parts => ShortfallDto::MissingParts,
            }),
            StepReason::Failure(code) => Self::Failure(code.into()),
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
            FailureCode::ActionFailed => Self::ActionFailed,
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
            reason: step.reason.map(StepReasonDto::from),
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

impl From<&NetworkExchange> for ExchangeDto {
    fn from(exchange: &NetworkExchange) -> Self {
        Self {
            url: exchange.address.clone(),
            method: exchange.method.clone(),
            status: exchange.status,
            resource_kind: exchange.resource_kind.clone(),
            content_type: exchange.content_type.clone(),
            body: None,
            truncated: false,
        }
    }
}

impl From<Part> for PartDto {
    fn from(part: Part) -> Self {
        match part {
            Part::Metadata => Self::Metadata,
            Part::Text => Self::Text,
            Part::Markdown => Self::Markdown,
            Part::Html => Self::Html,
            Part::Links => Self::Links,
            Part::Data => Self::Data,
            Part::Assets => Self::Assets,
            Part::Http => Self::Http,
            Part::Matches => Self::Matches,
            Part::Fields => Self::Fields,
            Part::Screenshot => Self::Screenshot,
            Part::Network => Self::Network,
            Part::Accessibility => Self::Accessibility,
            Part::File => Self::File,
        }
    }
}

impl From<FoundPassages> for MatchesDto {
    fn from(found: FoundPassages) -> Self {
        match found {
            FoundPassages::One(passages) => Self::One(passages),
            FoundPassages::Named(passages) => Self::Named(passages),
        }
    }
}

impl From<SelectionNote> for ReadNoteDto {
    fn from(note: SelectionNote) -> Self {
        Self {
            option: note.option,
            code: match note.gap {
                SelectionGap::NoMatch => ReadNoteCode::NoMatch,
                SelectionGap::NotANumber => ReadNoteCode::NotANumber,
                SelectionGap::Placeholder => ReadNoteCode::Placeholder,
                SelectionGap::NoArticle => ReadNoteCode::NoArticle,
                SelectionGap::Cut => ReadNoteCode::Cut,
                SelectionGap::PageCut => ReadNoteCode::PageCut,
                SelectionGap::NotMarkup => ReadNoteCode::NotMarkup,
                SelectionGap::NotJson => ReadNoteCode::NotJson,
                SelectionGap::Unavailable => ReadNoteCode::Unavailable,
                SelectionGap::Gated => ReadNoteCode::Gated,
            },
            total_chars: None,
            retained_chars: None,
            offset: None,
            returned_chars: None,
            next_offset: None,
        }
    }
}

impl ReadAnswer {
    pub(super) fn of(extracted: ExtractedParts, windows: &TextWindows) -> Self {
        let mut notes: Vec<ReadNoteDto> =
            extracted.notes.into_iter().map(ReadNoteDto::from).collect();
        let mut snapshots = BTreeMap::new();
        let mut shown = |part: SnapshotPart, whole: Option<String>, window: TextWindow| {
            whole.map(|text| {
                let retained = windows.snapshot_chars.map(|limit| {
                    snapshots.insert(part, text.chars().take(limit.get()).collect());
                    limit.get()
                });
                let (piece, note) = part.slice(window, text, retained);
                notes.extend(note);
                piece
            })
        };
        let text = shown(SnapshotPart::Text, extracted.text, windows.text);
        let markdown = shown(SnapshotPart::Markdown, extracted.markdown, windows.markdown);
        let html = shown(SnapshotPart::Html, extracted.html, windows.html);
        Self {
            snapshots,
            content: Some(ReadContentDto {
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
                matches: extracted.matches.map(MatchesDto::from),
                fields: extracted.fields,
                ..ReadContentDto::default()
            }),
            notes,
            trail: extracted
                .trail
                .unwrap_or_default()
                .iter()
                .map(ToString::to_string)
                .collect(),
        }
    }

    pub(super) fn snapshot(mut self, part: SnapshotPart, window: TextWindow) -> Option<Self> {
        let text = self.snapshots.remove(&part)?;
        let (piece, note) = part.slice(window, text, None);
        let mut content = ReadContentDto::default();
        match part {
            SnapshotPart::Text => content.text = Some(piece),
            SnapshotPart::Markdown => content.markdown = Some(piece),
            SnapshotPart::Html => content.html = Some(piece),
        }
        self.notes.retain(|note| {
            !note.option.starts_with("select.")
                || (note.option.starts_with(part.option()) && note.offset.is_none())
        });
        self.notes.extend(note);
        Some(Self {
            content: Some(content),
            notes: self.notes,
            ..Self::default()
        })
    }

    pub(super) fn note(&mut self, option: &str, gap: SelectionGap) {
        let note = ReadNoteDto::from(SelectionNote::new(option, gap));
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    pub(super) fn content_mut(&mut self) -> &mut ReadContentDto {
        self.content.get_or_insert_default()
    }
}

impl SnapshotPart {
    fn slice(
        self,
        window: TextWindow,
        text: String,
        retained: Option<usize>,
    ) -> (String, Option<ReadNoteDto>) {
        let (piece, cut) = window.cut(text);
        let note = cut.map(|cut| ReadNoteDto {
            option: self.option().to_owned(),
            code: ReadNoteCode::Cut,
            total_chars: Some(cut.total),
            retained_chars: retained.map(|limit| limit.min(cut.total)),
            offset: Some(cut.offset),
            returned_chars: Some(cut.returned),
            next_offset: cut.next,
        });
        (piece, note)
    }
}
