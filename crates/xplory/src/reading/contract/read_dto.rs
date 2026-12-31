use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::browsing::contract::AccessibleNode;
use crate::kernel::{DomainError, ErrorCode, InvalidReason, RetryAdvice};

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
    pub(in crate::reading) trail: Vec<String>,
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
    /// What decided to read the page this way before looking at it: `site_rules`, `signals` or a heuristic of the application. Absent
    /// when the ways were tried in their usual order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_by: Option<String>,
    /// What decided whether the page read this way was enough. Absent when nothing had to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged_by: Option<String>,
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
    /// How much of the part was kept with `limits.snapshot_chars`, from its start. When it is less than `total_chars`, what
    /// follows needs a new read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_chars: Option<usize>,
    /// Where the returned piece starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_chars: Option<usize>,
    /// The `offset` of the same part to read on from. Absent when the end was reached, of the part or, in a slice of a
    /// snapshot, of what was kept.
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
    pub(in crate::reading) base64: Option<String>,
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
    pub(in crate::reading) fn option(self) -> &'static str {
        match self {
            Self::Text => "select.text",
            Self::Markdown => "select.markdown",
            Self::Html => "select.html",
        }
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
