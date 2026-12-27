use std::collections::BTreeMap;
use std::fmt;
use std::result::Result as StdResult;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::time::{Instant, timeout_at};
use tracing::warn;
use xplory_address::WebAddress;

use crate::access::contract::{Budget, Caller, Capability, Cost, CostHold};
use crate::browsing::contract::{BlockedResource, PageAction, Viewport};
use crate::kernel::{Clock, DomainError, IdGenerator, OriginScope, Result};
use crate::reading::domain::{
    BodyStore, BrowserUse, ContentSelection, DocumentDecoder, DocumentExtent, DocumentExtractor,
    DocumentFetcher, DocumentKind, DocumentRequest, ExtractedParts, ExtractionRequest, FailureCode,
    FetchedDocument, FieldRule, FieldRules, FieldValue, OpenPageReader, PageDocument, PageMetadata,
    PageRenderer, PageTrail, Part, ProgramAnswer, ProgramReader, ReadEffort, ReadFailure,
    ReadIntent, ReadNeeds, ReadPlan, ReadRecord, ReadRecordRepository, ReadStep, ReadVia, ReadWay,
    RenderRequest, RequestCookie, RequestFingerprinter, RequestHash, RequestHeader, RequestedParts,
    Reuse, RobotsRule, SiteMetadataResolver, StoredContent, TraceOutcome, TraceStep, is_sufficient,
};

use super::content_archive::{ContentArchive, KeptContent};
use super::read_dto::{
    ExchangeDto, FileDto, HeaderDto, HttpDto, MetadataDto, ReadContentDto, ReadDto, ScreenshotDto,
    WantedPart,
};
use super::read_settings::ReadSettings;

#[derive(Debug, Clone)]
pub struct ReadPageCommand {
    pub caller: Caller,
    pub url: String,
    pub want: Vec<WantedPart>,
    pub via: String,
    pub headers: Vec<(String, String)>,
    pub cookies: Vec<(String, String)>,
    pub home: Option<WebAddress>,
    pub timeout_ms: Option<u64>,
    pub max_bytes: Option<u64>,
    pub should_ignore_robots: bool,
    pub include: Option<String>,
    pub exclude: Option<String>,
    pub should_keep_main_content_only: bool,
    pub query: Option<String>,
    pub max_age_seconds: Option<u64>,
    pub max_cost: Option<u64>,
    pub max_chars: Option<usize>,
    pub offset: usize,
    pub fields: Option<BTreeMap<String, FieldSpec>>,
    pub trail: Option<PageTrail>,
    pub wait_for: Option<String>,
    pub actions: Vec<PageAction>,
    pub viewport: Option<Viewport>,
    pub profile: Option<String>,
    pub should_capture_full_page: bool,
    pub should_inline_screenshot: bool,
    pub blocked: Vec<BlockedResource>,
    pub captures: Vec<String>,
    pub should_include_frames: bool,
    pub proxy: Option<String>,
}

const MAX_QUERY_CHARS: usize = 500;
const MAX_CAPTURES: usize = 10;
const MAX_CAPTURE_CHARS: usize = 200;

/// One read: an address, the parts wanted from it and, optionally, how to get them.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPageRequest {
    /// An absolute `http` or `https` address.
    #[cfg_attr(feature = "openapi", schema(example = "https://example.com/article"))]
    pub url: String,
    /// The parts to return, besides those an option already names: `select.fields`, `select.query`, `page.capture`,
    /// `page.full_page` and `page.inline_screenshot`. Without it, only those come back; without any of them,
    /// `metadata` and `markdown`.
    #[serde(default)]
    pub want: Vec<WantedPart>,
    /// The way to read the page: `auto` (the default: the cheapest way that can answer
    /// everything asked), `partial` (only the start of the page, enough for metadata), `fetch`
    /// (one plain request), `browser` (a real browser) or `program:<name>` (a stored program).
    /// `GET /v1/capabilities` lists what each way can do. A way that cannot do what was asked is
    /// refused with 422.
    #[serde(default)]
    #[cfg_attr(
        feature = "openapi",
        schema(
            pattern = "^(auto|partial|fetch|browser|program:[a-z0-9_-]+)$",
            example = "auto"
        )
    )]
    pub via: Option<String>,
    /// How the site is asked. Applies to every way.
    #[serde(default)]
    pub request: RequestOptions,
    /// A live page to drive. Any option of it means the read needs a browser.
    #[serde(default)]
    pub page: Option<PageOptions>,
    /// Which content of the page to keep. Applies to every way that reads the body.
    #[serde(default)]
    pub select: SelectOptions,
    #[serde(default)]
    pub limits: LimitOptions,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RequestOptions {
    /// Sent to the origin of the address (its scheme, host and port). Other origins, reached by a redirect, loaded by the
    /// page or found by a crawl, receive only `accept`, `accept-language` and `user-agent`.
    pub headers: BTreeMap<String, String>,
    /// Cookies by name, sent only to the origin of the address.
    pub cookies: BTreeMap<String, String>,
    /// Read the page even when the site's robots.txt forbids it. Needs the `ignore_robots`
    /// capability, and matters only on a server that obeys robots.txt.
    pub ignore_robots: bool,
    /// Leave through one of the proxies of this server, by name; `GET /v1/capabilities` lists them.
    pub proxy: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PageOptions {
    /// A selector that must appear before the page is read: CSS, `text=<visible text>` or
    /// `role=<role>[name="<name>"]`.
    pub wait_for: Option<String>,
    /// Steps performed on the page, in order, before it is read.
    pub actions: Vec<PageAction>,
    pub viewport: Option<Viewport>,
    /// A stored browser profile whose cookies the page starts with. Needs the `profile`
    /// capability.
    pub profile: Option<String>,
    /// Return a screenshot of the whole page, not only the viewport.
    pub full_page: bool,
    /// Return the screenshot inside the answer too, as `content.screenshot.base64`.
    pub inline_screenshot: bool,
    /// Kinds of resources the page does not load: `image`, `font`, `media`, `stylesheet`. Faster and lighter.
    pub block: Vec<BlockedResource>,
    /// Parts of addresses. Responses the page receives from an address containing one come back, with their
    /// body, as `captured`: the way to read the data a page loads instead of its markup.
    pub capture: Vec<String>,
    /// Read the frames of the page too, each in the place of its `iframe`. Only frames of the same site can be
    /// read; read any other frame by its own address.
    pub include_frames: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SelectOptions {
    /// Work only on what this CSS selector matches; `main, .comments` takes several. Applies to `text`, `markdown`, `html`, `links`, `assets`,
    /// `matches` and `fields`; `metadata` and `data` always describe the whole page.
    pub include: Option<String>,
    /// Leave out what this CSS selector matches, from the same parts as `include`.
    pub exclude: Option<String>,
    /// Keep the article and drop menus, sidebars and footers, as the reader view of a browser does. Applies to
    /// `text`, `markdown` and `matches`, after `include` and `exclude`.
    pub main_content: bool,
    /// Free text to look for. Adds `matches`: the passages where its words appear most, five at most.
    pub query: Option<String>,
    /// The values to take, by the name you give each one; they come back as `content.fields`, in the same shape.
    /// `"h1"` is the text of the first match, `"a@href"` an attribute, `[".tag"]` every match as a list, and
    /// `{"selector", "fields"}` or `{"selector", "as"}` an object or another kind of value. A place that starts
    /// with `$` is a JSONPath into data instead of a CSS selector: `"$..price"`.
    pub fields: Option<BTreeMap<String, FieldSpec>>,
    /// The most characters of `text`, `markdown` and `html` to return, each.
    pub max_chars: Option<usize>,
    /// Characters of `text`, `markdown` and `html` to skip. To read on, send the `next_offset` of the answer
    /// before.
    pub offset: usize,
}

/// Where one value is, written in the shape the value comes back in: a text, a list or an object.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum FieldSpec {
    /// A CSS selector: the text of its first match. `selector@attribute` takes an attribute instead, and
    /// `@attribute` one of the element the field is read in, which is also `:scope`. Addresses in `href`, `src`, `action` and `poster`
    /// come back absolute.
    ///
    /// Text that starts with `$` is a JSONPath (RFC 9535): the first value it finds, as it is. `$` is the `data` part of a
    /// page (`$.linked_data`, `$.open_graph`, `$.twitter`), the whole document when the address answers JSON, and
    /// inside `fields` the value found or the JSON written in the element.
    #[cfg_attr(feature = "openapi", schema(example = "a@href"))]
    First(String),
    /// Exactly one field: what it describes is taken from every match, as a list.
    #[cfg_attr(feature = "openapi", schema(no_recursion))]
    Every(Vec<FieldSpec>),
    Rule(FieldRuleSpec),
}

/// A field that is an object, a value that is not plain text or one a page may lack. It takes `fields` or `as`, never both.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRuleSpec {
    /// A CSS selector, with `@attribute` when wanted, or a JSONPath that starts with `$`. `:scope` is the element
    /// the field is read in, and `$` the value.
    pub selector: String,
    /// Fields read inside the match; the value becomes an object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(no_recursion))]
    pub fields: Option<BTreeMap<String, FieldSpec>>,
    /// The kind of value.
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FieldKind>,
    /// The page may lack it: when nothing matches, it is `null` without a note, and `auto` does not open a browser to
    /// look for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// The first number written in it: `$ 1.234,56` is `1234.56`.
    Number,
    Html,
    Markdown,
}

struct FieldSpecVisitor;

impl<'de> Deserialize<'de> for FieldSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> StdResult<Self, D::Error> {
        deserializer.deserialize_any(FieldSpecVisitor)
    }
}

impl<'de> Visitor<'de> for FieldSpecVisitor {
    type Value = FieldSpec;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "a CSS selector or a JSONPath, a list with one field, or an object with `selector` and `fields`, `as` or `optional`",
        )
    }

    fn visit_str<E: de::Error>(self, text: &str) -> StdResult<FieldSpec, E> {
        Ok(FieldSpec::First(text.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, items: A) -> StdResult<FieldSpec, A::Error> {
        Vec::deserialize(SeqAccessDeserializer::new(items)).map(FieldSpec::Every)
    }

    fn visit_map<A: MapAccess<'de>>(self, entries: A) -> StdResult<FieldSpec, A::Error> {
        FieldRuleSpec::deserialize(MapAccessDeserializer::new(entries)).map(FieldSpec::Rule)
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimitOptions {
    /// Accept an answer to the same request this old. 0 always asks the site again.
    pub max_age_seconds: Option<u64>,
    /// The most cost units this read may spend; ways costing more are skipped.
    pub max_cost: Option<u64>,
    /// The most bytes of the page to read.
    pub max_bytes: Option<u64>,
    /// How long the read may take, with every way it tries.
    pub timeout_ms: Option<u64>,
}

impl ReadPageRequest {
    pub fn into_command(self, caller: Caller) -> ReadPageCommand {
        let page = self.page.unwrap_or_default();
        ReadPageCommand {
            caller,
            url: self.url,
            want: self.want,
            via: self.via.unwrap_or_else(|| "auto".to_owned()),
            headers: self.request.headers.into_iter().collect(),
            cookies: self.request.cookies.into_iter().collect(),
            home: None,
            timeout_ms: self.limits.timeout_ms,
            max_bytes: self.limits.max_bytes,
            should_ignore_robots: self.request.ignore_robots,
            include: self.select.include,
            exclude: self.select.exclude,
            should_keep_main_content_only: self.select.main_content,
            query: self.select.query,
            fields: self.select.fields,
            trail: None,
            max_age_seconds: self.limits.max_age_seconds,
            max_cost: self.limits.max_cost,
            max_chars: self.select.max_chars,
            offset: self.select.offset,
            wait_for: page.wait_for,
            actions: page.actions,
            viewport: page.viewport,
            profile: page.profile,
            should_capture_full_page: page.full_page,
            should_inline_screenshot: page.inline_screenshot,
            blocked: page.block,
            captures: page.capture,
            should_include_frames: page.include_frames,
            proxy: self.request.proxy,
        }
    }
}

pub(super) fn requested_parts(
    want: &[WantedPart],
    named: &[(Part, &'static str)],
) -> Result<RequestedParts> {
    let named = named.iter().map(|(part, _)| *part);
    let parts: Vec<Part> = want.iter().copied().map(Part::from).chain(named).collect();
    if parts.is_empty() {
        return Ok(RequestedParts::default_parts());
    }
    RequestedParts::new(parts)
}

pub(super) fn field_rules(specs: &BTreeMap<String, FieldSpec>) -> Result<FieldRules> {
    nested_rules("select.fields", specs)
}

fn nested_rules(path: &str, specs: &BTreeMap<String, FieldSpec>) -> Result<FieldRules> {
    let rules = specs
        .iter()
        .map(|(name, spec)| Ok((name.clone(), field_rule(&format!("{path}.{name}"), spec)?)))
        .collect::<Result<Vec<_>>>()?;
    FieldRules::new(rules).map_err(|error| error.at(path))
}

fn field_rule(path: &str, spec: &FieldSpec) -> Result<FieldRule> {
    let refuse = |message: &str| DomainError::validation(path, message);
    let rule = match spec {
        FieldSpec::First(place) => FieldRule::new(place, FieldValue::Text),
        FieldSpec::Every(specs) => {
            let [spec] = specs.as_slice() else {
                return Err(refuse(
                    "a list holds exactly one field, taken from every match",
                ));
            };
            field_rule(path, spec)?.every_match()
        }
        FieldSpec::Rule(rule) => {
            let value = match (&rule.fields, rule.kind) {
                (Some(_), Some(_)) => {
                    return Err(refuse("takes `fields` or `as`, not both"));
                }
                (None, None) if !rule.optional => {
                    return Err(refuse(
                        "needs `fields`, `as` or `optional`; for its text, write the selector alone",
                    ));
                }
                (None, None) => FieldValue::Text,
                (Some(fields), None) => FieldValue::Object(nested_rules(path, fields)?),
                (None, Some(FieldKind::Number)) => FieldValue::Number,
                (None, Some(FieldKind::Html)) => FieldValue::Html,
                (None, Some(FieldKind::Markdown)) => FieldValue::Markdown,
            };
            FieldRule::new(&rule.selector, value)
                .map(|read| if rule.optional { read.optional() } else { read })
        }
    };
    rule.map_err(|error| error.at(path))
}

pub(super) fn check_selection(
    parts: &RequestedParts,
    selection: &ContentSelection,
    fields: Option<&FieldRules>,
    query: Option<&str>,
    max_chars: Option<usize>,
    offset: usize,
) -> Result<()> {
    let readable = [Part::Text, Part::Markdown, Part::Matches];
    let measured = [Part::Text, Part::Markdown, Part::Html];
    if selection.should_keep_main_content_only && !parts.contains_any(&readable) {
        return Err(DomainError::validation(
            "select.main_content",
            "applies to text, markdown and matches, and none of them was asked for",
        ));
    }
    if !selection.is_whole_page()
        && !parts.contains_any(&readable)
        && !parts.contains_any(&[Part::Html, Part::Links, Part::Assets])
        && !fields.is_some_and(FieldRules::reads_elements)
    {
        let option = if selection.include.is_some() {
            "select.include"
        } else {
            "select.exclude"
        };
        return Err(DomainError::validation(
            option,
            "applies to text, markdown, html, links, assets, matches and the fields taken with a CSS selector, and none of them was asked for",
        ));
    }
    for (option, is_given) in [
        ("select.max_chars", max_chars.is_some()),
        ("select.offset", offset > 0),
    ] {
        if is_given && !parts.contains_any(&measured) {
            return Err(DomainError::validation(
                option,
                "applies to text, markdown and html, and none of them was asked for",
            ));
        }
    }
    if max_chars == Some(0) {
        return Err(DomainError::validation(
            "select.max_chars",
            "must be at least 1",
        ));
    }
    if query.is_some_and(|query| query.trim().is_empty() || query.chars().count() > MAX_QUERY_CHARS)
    {
        return Err(DomainError::validation(
            "select.query",
            format!("must have between 1 and {MAX_QUERY_CHARS} characters"),
        ));
    }
    Ok(())
}

fn given(options: &[(&'static str, bool)]) -> Option<&'static str> {
    options
        .iter()
        .find(|(_, is_given)| *is_given)
        .map(|(option, _)| *option)
}

pub(super) fn parts_named_by_the_selection(
    fields: Option<&FieldRules>,
    query: Option<&str>,
) -> Vec<(Part, &'static str)> {
    let fields = fields.map(|_| (Part::Fields, "select.fields"));
    let query = query.map(|_| (Part::Matches, "select.query"));
    fields.into_iter().chain(query).collect()
}

impl ReadPageCommand {
    fn check_program(&self) -> Result<()> {
        if self.trail.is_some() {
            return Err(DomainError::validation(
                "via",
                "a crawl cannot read through a program: it needs the links of each page",
            ));
        }
        let others = [
            ("want", !self.want.is_empty()),
            ("request.headers", !self.headers.is_empty()),
            ("request.cookies", !self.cookies.is_empty()),
            ("request.ignore_robots", self.should_ignore_robots),
            ("request.proxy", self.proxy.is_some()),
            ("select.include", self.include.is_some()),
            ("select.exclude", self.exclude.is_some()),
            ("select.main_content", self.should_keep_main_content_only),
            ("select.query", self.query.is_some()),
            ("select.fields", self.fields.is_some()),
            ("select.max_chars", self.max_chars.is_some()),
            ("select.offset", self.offset > 0),
            ("limits.max_bytes", self.max_bytes.is_some()),
            ("limits.timeout_ms", self.timeout_ms.is_some()),
            ("limits.max_cost", self.max_cost.is_some()),
        ];
        let option = self
            .page_option()
            .or_else(|| {
                self.parts_named_by_the_page()
                    .first()
                    .map(|(_, option)| *option)
            })
            .or_else(|| given(&others));
        match option {
            Some(option) => Err(DomainError::validation(
                option,
                "does not reach a program: it decides what to read and answers what it returns",
            )),
            None => Ok(()),
        }
    }

    fn page_option(&self) -> Option<&'static str> {
        given(&[
            ("page.wait_for", self.wait_for.is_some()),
            ("page.actions", !self.actions.is_empty()),
            ("page.viewport", self.viewport.is_some()),
            ("page.profile", self.profile.is_some()),
            ("page.block", !self.blocked.is_empty()),
            ("page.include_frames", self.should_include_frames),
        ])
    }

    fn body_option(&self) -> Option<&'static str> {
        given(&[
            ("via", self.trail.is_some()),
            ("select.include", self.include.is_some()),
            ("select.exclude", self.exclude.is_some()),
            ("select.main_content", self.should_keep_main_content_only),
        ])
    }

    fn parts_named_by_the_page(&self) -> Vec<(Part, &'static str)> {
        [
            (Part::Captured, "page.capture", !self.captures.is_empty()),
            (
                Part::Screenshot,
                "page.full_page",
                self.should_capture_full_page,
            ),
            (
                Part::Screenshot,
                "page.inline_screenshot",
                self.should_inline_screenshot,
            ),
        ]
        .into_iter()
        .filter(|(_, _, is_given)| *is_given)
        .map(|(part, option, _)| (part, option))
        .collect()
    }
}

pub struct ReadPageDeps {
    pub fetcher: Arc<dyn DocumentFetcher>,
    pub decoder: Arc<dyn DocumentDecoder>,
    pub extractor: Arc<dyn DocumentExtractor>,
    pub renderer: Arc<dyn PageRenderer>,
    pub programs: Arc<dyn ProgramReader>,
    pub budget: Budget,
    pub site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
    pub records: Arc<dyn ReadRecordRepository>,
    pub bodies: Arc<dyn BodyStore>,
    pub fingerprinter: Arc<dyn RequestFingerprinter>,
    pub open_pages: Arc<dyn OpenPageReader>,
    pub ids: Arc<dyn IdGenerator>,
    pub clock: Arc<dyn Clock>,
    pub settings: ReadSettings,
}

pub struct ReadPage {
    archive: ContentArchive,
    deps: ReadPageDeps,
}

struct ParsedRead {
    caller: Caller,
    address: WebAddress,
    scope: OriginScope,
    parts: RequestedParts,
    needs: ReadNeeds,
    via: ReadVia,
    plan: ReadPlan,
    can_render: bool,
    headers: Vec<RequestHeader>,
    cookies: Vec<RequestCookie>,
    timeout: Option<Duration>,
    max_bytes: Option<u64>,
    robots: RobotsRule,
    extraction: ExtractionRequest,
    max_age: Duration,
    max_cost: Option<Cost>,
    max_chars: usize,
    offset: usize,
    wait_for: Option<String>,
    actions: Vec<PageAction>,
    viewport: Viewport,
    profile: Option<String>,
    should_capture_full_page: bool,
    should_inline_screenshot: bool,
    blocked: Vec<BlockedResource>,
    captures: Vec<String>,
    should_include_frames: bool,
    proxy: Option<String>,
}

struct RequestHashes {
    for_anyone: RequestHash,
    for_the_same_caller: RequestHash,
}

#[derive(Clone, Copy)]
enum Skipped {
    TooExpensive,
    OutOfTime,
}

struct Progress {
    trace: Vec<TraceStep>,
    hold: CostHold,
    program_cost: Cost,
    deadline: Option<Instant>,
    answer: Option<(ReadWay, StepAnswer)>,
    failure: Option<ReadFailure>,
    site_metadata: Option<PageMetadata>,
}

struct StepAnswer {
    final_address: WebAddress,
    status: u16,
    metadata: Option<PageMetadata>,
    content: ReadContentDto,
    reuse: Reuse,
    is_sufficient: bool,
}

impl ParsedRead {
    fn is_cacheable(&self) -> bool {
        self.headers.iter().all(|header| !header.is_credential())
            && self.cookies.is_empty()
            && self.profile.is_none()
            && self.actions.is_empty()
            && self.via.program().is_none()
            && !self.max_age.is_zero()
    }

    fn carries_credentials(&self) -> bool {
        !self.cookies.is_empty()
            || self.headers.iter().any(RequestHeader::is_credential)
            || self.profile.is_some()
    }

    fn shown_headers(&self, received: &[(String, String)]) -> Vec<HeaderDto> {
        received
            .iter()
            .map(|(name, value)| {
                let is_secret =
                    name.eq_ignore_ascii_case("set-cookie") && self.carries_credentials();
                let shown = if is_secret { "[redacted]" } else { value };
                HeaderDto {
                    name: name.to_ascii_lowercase(),
                    value: shown.to_owned(),
                }
            })
            .collect()
    }

    fn canonical(&self) -> String {
        json!({
            "address": self.address.as_str(),
            "can_render": self.can_render,
            "max_bytes": self.max_bytes,
            "parts": self.parts.iter().map(|part| part.as_str()).collect::<Vec<_>>(),
            "via": self.via.to_string(),
            "headers": self.headers.iter().map(|header| (header.name(), header.value())).collect::<Vec<_>>(),
            "include": self.extraction.selection.include,
            "exclude": self.extraction.selection.exclude,
            "main": self.extraction.selection.should_keep_main_content_only,
            "query": self.extraction.query,
            "fields": self.extraction.fields.as_ref().map(FieldRules::canonical),
            "robots": self.robots == RobotsRule::Obey,
            "max_chars": self.max_chars,
            "offset": self.offset,
            "trail": self.extraction.trail.as_ref().map(|trail| match trail {
                PageTrail::Links => "",
                PageTrail::Next(selector) => selector,
            }),
            "page": self.needs.needs_a_page(),
            "wait_for": self.wait_for,
            "viewport": [self.viewport.width, self.viewport.height],
            "full_page": self.should_capture_full_page,
            "block": self.blocked.iter().map(BlockedResource::as_str).collect::<Vec<_>>(),
            "capture": self.captures,
            "frames": self.should_include_frames,
            "proxy": self.proxy,
        })
        .to_string()
    }
}

impl ReadPage {
    pub fn new(deps: ReadPageDeps) -> Self {
        Self {
            archive: ContentArchive::new(Arc::clone(&deps.bodies), Arc::clone(&deps.clock)),
            deps,
        }
    }

    pub async fn execute(&self, command: ReadPageCommand) -> Result<ReadDto> {
        let read = self.parse(command)?;
        let deadline = read.timeout.map(|allowed| Instant::now() + allowed);
        let hashes = read.is_cacheable().then(|| self.hashes_of(&read));
        let mut intent = ReadIntent {
            key_id: read.caller.key_id(),
            address: read.address.clone(),
            parts: read.parts.clone(),
            via: read.via.clone(),
            request_hash: hashes.as_ref().map(|hashes| hashes.for_anyone.clone()),
        };
        if let Some(hashes) = &hashes
            && let Some(served) = self
                .serve_from_cache(&intent, hashes, read.max_age, read.should_inline_screenshot)
                .await?
        {
            return Ok(served);
        }
        let hold = self.hold_the_cost_of(&read).await?;
        let started = self.deps.clock.now();
        let mut progress = Progress {
            trace: Vec::new(),
            hold,
            program_cost: Cost::FREE,
            deadline,
            answer: None,
            failure: None,
            site_metadata: None,
        };
        if let Some(program) = read.via.program() {
            self.run_program(&read, program, &mut progress).await;
        } else if read.parts.contains(Part::Metadata) {
            self.ask_the_site(&read, &mut progress).await;
        }
        for step in read.plan.steps() {
            if progress
                .answer
                .as_ref()
                .is_some_and(|(_, answer)| answer.is_sufficient)
            {
                break;
            }
            if !self.take_step(&read, *step, &mut progress).await {
                break;
            }
        }
        let elapsed_ms =
            u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
        let effort = ReadEffort {
            cost: progress.hold.settle().await + progress.program_cost,
            elapsed_ms,
            trace: progress.trace,
        };
        let Some((step, mut answer)) = progress.answer else {
            let failure = progress.failure.unwrap_or_else(|| {
                ReadFailure::new(FailureCode::Unreachable, "no step could answer")
            });
            let mut record =
                ReadRecord::fail(intent, failure, effort, &*self.deps.ids, &*self.deps.clock)?;
            self.deps.records.save(&mut record).await?;
            return Ok(ReadDto::new(&record, None));
        };
        answer.content.metadata = answer.metadata.take().map(MetadataDto::from);
        let inlined = answer
            .content
            .inlined_screenshot()
            .filter(|_| read.should_inline_screenshot);
        intent.request_hash = hashes.and_then(|hashes| match answer.reuse {
            Reuse::Anyone => Some(hashes.for_anyone),
            Reuse::SameCaller => Some(hashes.for_the_same_caller),
            Reuse::Nobody => None,
        });
        let KeptContent { digest, bytes } = self.archive.keep(&answer.content).await?;
        let mut record = ReadRecord::resolve(
            intent,
            step,
            StoredContent {
                final_address: answer.final_address,
                status: answer.status,
                digest,
                bytes,
            },
            effort,
            &*self.deps.ids,
            &*self.deps.clock,
        )?;
        self.deps.records.save(&mut record).await?;
        Ok(ReadDto::new(&record, Some(answer.content)).inlining_the_screenshot(inlined))
    }

    fn hashes_of(&self, read: &ParsedRead) -> RequestHashes {
        let canonical = read.canonical();
        let owned = format!("{}:{canonical}", read.caller.key_id());
        RequestHashes {
            for_anyone: self.deps.fingerprinter.fingerprint(&canonical),
            for_the_same_caller: self.deps.fingerprinter.fingerprint(&owned),
        }
    }

    async fn hold_the_cost_of(&self, read: &ParsedRead) -> Result<CostHold> {
        let may_ask_the_site = read.via.program().is_none()
            && read.parts.contains(Part::Metadata)
            && !self.deps.site_resolvers.is_empty();
        let steps = may_ask_the_site
            .then_some(ReadStep::Site)
            .into_iter()
            .chain(read.plan.steps().iter().copied());
        let costs: Vec<Cost> = steps.map(|step| self.deps.settings.cost_of(step)).collect();
        let cheapest = costs.iter().copied().min().unwrap_or(Cost::FREE);
        let every_way = costs
            .into_iter()
            .fold(Cost::FREE, |total, cost| total + cost);
        let most = read.max_cost.map_or(every_way, |max| every_way.min(max));
        self.deps.budget.hold(&read.caller, cheapest, most).await
    }

    fn parse(&self, command: ReadPageCommand) -> Result<ParsedRead> {
        let caller = command.caller.clone();
        caller.require(Capability::Read)?;
        let address = WebAddress::new(&command.url)
            .map_err(|error| DomainError::validation("url", error.to_string()))?;
        let scope = OriginScope::new(command.home.clone().unwrap_or_else(|| address.clone()));
        let fields = command.fields.as_ref().map(field_rules).transpose()?;
        let via = ReadVia::from_str(&command.via)?;
        if via.program().is_some() {
            command.check_program()?;
        }
        for (option, limit) in [
            ("limits.max_bytes", command.max_bytes),
            ("limits.timeout_ms", command.timeout_ms),
        ] {
            if limit == Some(0) {
                return Err(DomainError::validation(option, "must be at least 1"));
            }
        }
        let mut named = parts_named_by_the_selection(fields.as_ref(), command.query.as_deref());
        named.extend(command.parts_named_by_the_page());
        let parts = requested_parts(&command.want, &named)?;
        named.retain(|(part, _)| !command.want.iter().any(|want| Part::from(*want) == *part));
        let page_option = command.page_option();
        let body_option = command.body_option();
        if command.captures.len() > MAX_CAPTURES
            || command
                .captures
                .iter()
                .any(|part| part.trim().is_empty() || part.len() > MAX_CAPTURE_CHARS)
        {
            return Err(DomainError::validation(
                "page.capture",
                format!("takes at most {MAX_CAPTURES} non-empty parts of an address"),
            ));
        }
        let selection = ContentSelection {
            include: command.include,
            exclude: command.exclude,
            should_keep_main_content_only: command.should_keep_main_content_only,
        };
        check_selection(
            &parts,
            &selection,
            fields.as_ref(),
            command.query.as_deref(),
            command.max_chars,
            command.offset,
        )?;
        let extraction = ExtractionRequest {
            parts: parts.clone(),
            selection,
            query: command.query,
            fields,
            trail: command.trail,
        };
        self.deps.extractor.check(&extraction)?;
        let needs = ReadNeeds::new(parts.clone(), page_option, body_option).asked_by(named);
        let site = self.deps.settings.sites.for_host(address.host());
        let proxy = command
            .proxy
            .or_else(|| site.and_then(|site| site.proxy.clone()));
        if let Some(name) = &proxy
            && !self.deps.settings.proxies.contains(name)
        {
            return Err(DomainError::validation(
                "request.proxy",
                format!("this server has no proxy named {name}"),
            ));
        }
        let can_render = self.deps.renderer.can_render() && caller.can(Capability::Render);
        let browser = BrowserUse::of(&address, can_render);
        let via = match site.and_then(|site| site.via.clone()) {
            Some(preferred)
                if via == ReadVia::Auto
                    && (preferred != ReadVia::Browser || caller.can(Capability::Render))
                    && ReadPlan::new(&preferred, &needs, browser).is_ok() =>
            {
                preferred
            }
            _ => via,
        };
        let plan = ReadPlan::new(&via, &needs, browser)?;
        let address = if plan.only_drives_a_page() {
            address
        } else {
            address.without_fragment()
        };
        if command.actions.len() > 50 {
            return Err(DomainError::validation(
                "page.actions",
                "must be at most 50 actions",
            ));
        }
        if via == ReadVia::Browser || parts.needs_browser() || needs.needs_a_page() {
            caller.require(Capability::Render)?;
        }
        if via.program().is_some() {
            caller.require(Capability::Run)?;
        }
        if command.should_ignore_robots {
            caller.require(Capability::IgnoreRobots)?;
        }
        if let Some(profile) = &command.profile {
            caller.require_profile(profile)?;
        }
        let headers = command
            .headers
            .iter()
            .map(|(name, value)| RequestHeader::new(name, value))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|header| scope.admits_header(header.name(), &address))
            .collect();
        let cookies = command
            .cookies
            .iter()
            .map(|(name, value)| RequestCookie::new(name, value))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|_| scope.is_home(&address))
            .collect();
        Ok(ParsedRead {
            address,
            scope,
            plan,
            can_render,
            parts: parts.clone(),
            needs,
            via,
            headers,
            cookies,
            timeout: command.timeout_ms.map(Duration::from_millis),
            max_bytes: command.max_bytes,
            robots: if command.should_ignore_robots {
                RobotsRule::Ignore
            } else {
                RobotsRule::Obey
            },
            extraction,
            max_age: command
                .max_age_seconds
                .map_or(self.deps.settings.default_max_age, Duration::from_secs),
            max_cost: command.max_cost.map(Cost::new),
            max_chars: command
                .max_chars
                .unwrap_or(self.deps.settings.max_part_chars)
                .min(self.deps.settings.max_part_chars),
            offset: command.offset,
            wait_for: command.wait_for,
            actions: command.actions,
            viewport: command.viewport.unwrap_or(Viewport::DESKTOP),
            profile: command.profile,
            should_capture_full_page: command.should_capture_full_page,
            should_inline_screenshot: command.should_inline_screenshot,
            blocked: command.blocked,
            captures: command.captures,
            should_include_frames: command.should_include_frames,
            proxy,
            caller,
        })
    }

    async fn serve_from_cache(
        &self,
        intent: &ReadIntent,
        hashes: &RequestHashes,
        max_age: Duration,
        should_inline_screenshot: bool,
    ) -> Result<Option<ReadDto>> {
        let not_before = self.deps.clock.before_now(max_age);
        let records = &self.deps.records;
        let found = match records
            .find_fresh(&hashes.for_the_same_caller, not_before)
            .await?
        {
            Some(own) => Some(own),
            None => records.find_fresh(&hashes.for_anyone, not_before).await?,
        };
        let Some(source) = found else {
            return Ok(None);
        };
        let Some(stored) = source.content() else {
            return Ok(None);
        };
        let content = match self.archive.reuse(stored).await {
            Ok(content) => content,
            Err(error) => {
                warn!(%error, read = %source.id(), "a stored answer cannot be reused");
                return Ok(None);
            }
        };
        let mut record = ReadRecord::serve_from_cache(
            intent.clone(),
            &source,
            &*self.deps.ids,
            &*self.deps.clock,
        )?;
        self.deps.records.save(&mut record).await?;
        let inlined = content
            .inlined_screenshot()
            .filter(|_| should_inline_screenshot);
        Ok(Some(
            ReadDto::new(&record, Some(content))
                .served_from(&source)
                .inlining_the_screenshot(inlined),
        ))
    }

    async fn run_program(&self, read: &ParsedRead, program: &str, progress: &mut Progress) {
        let step_name = format!("program:{program}");
        let started = self.deps.clock.now();
        let ProgramAnswer { outcome, cost } = self
            .deps
            .programs
            .read(program, &read.address, &read.caller)
            .await;
        let elapsed_ms =
            u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
        progress.program_cost = cost;
        match outcome {
            Ok(value) => {
                progress.trace.push(TraceStep {
                    step: step_name,
                    outcome: TraceOutcome::Answered,
                    detail: "the program returned a value".to_owned(),
                    elapsed_ms,
                    cost,
                });
                progress.answer = Some((
                    ReadStep::Fetch.into(),
                    StepAnswer {
                        final_address: read.address.clone(),
                        status: 200,
                        metadata: None,
                        content: ReadContentDto {
                            program: Some(value),
                            ..ReadContentDto::default()
                        },
                        reuse: Reuse::Nobody,
                        is_sufficient: true,
                    },
                ));
            }
            Err(failure) => {
                progress.trace.push(TraceStep {
                    step: step_name,
                    outcome: TraceOutcome::Failed,
                    detail: failure.to_string(),
                    elapsed_ms,
                    cost,
                });
                progress.failure = Some(failure);
            }
        }
    }

    async fn ask_the_site(&self, read: &ParsedRead, progress: &mut Progress) {
        let cost = self.deps.settings.cost_of(ReadStep::Site);
        if !progress.hold.can_spend(cost) {
            return;
        }
        progress.hold.spend(cost);
        for resolver in &self.deps.site_resolvers {
            let way = ReadWay::by(ReadStep::Site, Some(resolver.name()));
            let started = self.deps.clock.now();
            let outcome = within(progress.deadline, resolver.resolve(&read.address)).await;
            let elapsed_ms =
                u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
            let metadata = match outcome {
                Ok(None) => continue,
                Ok(Some(metadata)) => metadata,
                Err(failure) => {
                    progress.trace.push(TraceStep {
                        step: way.to_string(),
                        outcome: TraceOutcome::Failed,
                        detail: failure.to_string(),
                        elapsed_ms,
                        cost,
                    });
                    return;
                }
            };
            let is_sufficient = read.via == ReadVia::Auto
                && read.needs.is_met_by_a_description()
                && metadata.title.is_some();
            progress.trace.push(TraceStep {
                step: way.to_string(),
                outcome: if is_sufficient {
                    TraceOutcome::Answered
                } else {
                    TraceOutcome::Insufficient
                },
                detail: "the site described the address".to_owned(),
                elapsed_ms,
                cost,
            });
            progress.site_metadata = Some(metadata.clone());
            progress.answer = Some((
                way,
                StepAnswer {
                    final_address: read.address.clone(),
                    status: 200,
                    metadata: Some(metadata),
                    content: ReadContentDto::default(),
                    reuse: Reuse::Anyone,
                    is_sufficient,
                },
            ));
            return;
        }
        progress.hold.take_back(cost);
    }

    fn skip(progress: &mut Progress, step: ReadStep, reason: Skipped) {
        let step = step.as_str();
        let (code, detail) = match reason {
            Skipped::TooExpensive => (
                FailureCode::BudgetExceeded,
                format!("the {step} step costs more than this read may still spend"),
            ),
            Skipped::OutOfTime => (
                FailureCode::Timeout,
                format!("no time was left for the {step} step"),
            ),
        };
        progress.trace.push(TraceStep {
            step: step.to_owned(),
            outcome: TraceOutcome::Skipped,
            detail: detail.clone(),
            elapsed_ms: 0,
            cost: Cost::FREE,
        });
        if progress.answer.is_none() {
            progress.failure = Some(ReadFailure::new(code, detail));
        }
    }

    async fn take_step(&self, read: &ParsedRead, step: ReadStep, progress: &mut Progress) -> bool {
        let cost = self.deps.settings.cost_of(step);
        if !progress.hold.can_spend(cost) {
            Self::skip(progress, step, Skipped::TooExpensive);
            return false;
        }
        let time_left = progress
            .deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if time_left.is_some_and(|left| left.is_zero()) {
            Self::skip(progress, step, Skipped::OutOfTime);
            return false;
        }
        progress.hold.spend(cost);
        let way = match step {
            ReadStep::Browser => ReadWay::by(step, self.deps.renderer.name().as_deref()),
            _ => step.into(),
        };
        let started = self.deps.clock.now();
        let outcome = match step {
            ReadStep::Site => return true,
            ReadStep::Partial | ReadStep::Fetch => {
                within(progress.deadline, self.fetch(read, step, time_left)).await
            }
            ReadStep::Browser => within(progress.deadline, self.render(read, time_left)).await,
        };
        let elapsed_ms =
            u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
        match outcome {
            Ok(mut answer) => {
                if let Some(described) = progress.site_metadata.clone() {
                    answer.metadata = answer
                        .metadata
                        .take()
                        .map(|read| described.filled_from(read));
                }
                progress.trace.push(TraceStep {
                    step: way.to_string(),
                    outcome: if answer.is_sufficient {
                        TraceOutcome::Answered
                    } else {
                        TraceOutcome::Insufficient
                    },
                    detail: format!("status {}", answer.status),
                    elapsed_ms,
                    cost,
                });
                progress.answer = Some((way, answer));
                true
            }
            Err(failure) => {
                let is_final = failure.is_final();
                progress.trace.push(TraceStep {
                    step: way.to_string(),
                    outcome: TraceOutcome::Failed,
                    detail: failure.to_string(),
                    elapsed_ms,
                    cost,
                });
                let says_less = !failure.names_a_status()
                    && progress
                        .failure
                        .as_ref()
                        .is_some_and(ReadFailure::names_a_status);
                let has_read_the_page = progress
                    .answer
                    .as_ref()
                    .is_some_and(|(way, _)| way.step() != ReadStep::Site);
                if has_read_the_page {
                    return !is_final;
                }
                if is_final || (progress.answer.is_none() && !says_less) {
                    progress.failure = Some(failure);
                }
                if is_final {
                    progress.answer = None;
                }
                !is_final
            }
        }
    }

    async fn fetch(
        &self,
        read: &ParsedRead,
        step: ReadStep,
        time_left: Option<Duration>,
    ) -> StdResult<StepAnswer, ReadFailure> {
        let fetched = self
            .deps
            .fetcher
            .fetch(&DocumentRequest {
                address: read.address.clone(),
                scope: read.scope.clone(),
                extent: if step == ReadStep::Partial {
                    DocumentExtent::Partial
                } else {
                    DocumentExtent::Whole
                },
                headers: read.headers.clone(),
                cookies: read.cookies.clone(),
                timeout: time_left,
                max_bytes: read.max_bytes,
                robots: read.robots,
                proxy: read.proxy.clone(),
            })
            .await?;
        if !fetched.is_success() {
            return Err(ReadFailure::refused_with_status(fetched.status));
        }
        let response = HttpDto {
            headers: read.shown_headers(&fetched.headers),
            redirects: fetched.redirects,
            elapsed_ms: u64::try_from(fetched.elapsed.as_millis()).unwrap_or(u64::MAX),
            truncated: fetched.is_truncated,
        };
        let file = read.parts.contains(Part::File).then(|| file_of(&fetched));
        let extracted = if read.parts.is_answered_without_reading_the_page() {
            ExtractedParts::default()
        } else {
            let document = self.deps.decoder.decode(&fetched).await?;
            self.extract(read, &document).await?
        };
        let mut answer = self.answer(
            read,
            fetched.final_address,
            fetched.status,
            extracted,
            Some(response),
            fetched.reuse,
        );
        answer.content.file = file;
        Ok(answer)
    }

    async fn render(
        &self,
        read: &ParsedRead,
        time_left: Option<Duration>,
    ) -> StdResult<StepAnswer, ReadFailure> {
        let rendered = self
            .deps
            .renderer
            .render(&RenderRequest {
                address: read.address.clone(),
                scope: read.scope.clone(),
                headers: read.headers.clone(),
                cookies: read.cookies.clone(),
                timeout: time_left.unwrap_or(self.deps.settings.render_timeout),
                wait_for: read.wait_for.clone(),
                actions: read.actions.clone(),
                viewport: read.viewport,
                profile: read.profile.clone(),
                blocked: read.blocked.clone(),
                captures: read.captures.clone(),
                should_include_frames: read.should_include_frames,
                proxy: read.proxy.clone(),
                should_obey_robots: read.robots == RobotsRule::Obey,
                should_capture_screenshot: read.parts.contains(Part::Screenshot),
                should_capture_full_page: read.should_capture_full_page,
                should_record_network: read.parts.contains(Part::Network),
                should_capture_accessibility: read.parts.contains(Part::Accessibility),
            })
            .await?;
        if rendered.status >= 400 {
            return Err(ReadFailure::refused_with_status(rendered.status));
        }
        if read
            .max_bytes
            .is_some_and(|limit| rendered.content.len() as u64 > limit)
        {
            return Err(ReadFailure::new(
                FailureCode::TooLarge,
                "the rendered page is larger than the limit of this read",
            ));
        }
        let document = PageDocument {
            address: rendered.final_address.clone(),
            content: rendered.content,
            kind: DocumentKind::Markup,
        };
        let mut extracted = self.extract(read, &document).await?;
        if rendered.is_truncated {
            extracted.note_the_page_was_cut();
        }
        let response = read.parts.contains(Part::Http).then(|| HttpDto {
            headers: read.shown_headers(&rendered.headers),
            redirects: rendered.redirects,
            elapsed_ms: u64::try_from(rendered.elapsed.as_millis()).unwrap_or(u64::MAX),
            truncated: rendered.is_truncated,
        });
        let mut answer = self.answer(
            read,
            rendered.final_address,
            rendered.status,
            extracted,
            response,
            rendered.reuse,
        );
        answer.is_sufficient = true;
        answer.content.screenshot = rendered.screenshot.map(|image| ScreenshotDto {
            media_type: "image/png".to_owned(),
            bytes: 0,
            url: None,
            base64: Some(STANDARD.encode(image)),
        });
        let exchanges = |seen: Vec<_>| -> Vec<ExchangeDto> {
            seen.into_iter().map(ExchangeDto::from).collect()
        };
        answer.content.network = rendered.network.map(exchanges);
        answer.content.captured = rendered.captured.map(exchanges);
        answer.content.accessibility = rendered.accessibility;
        Ok(answer)
    }

    async fn extract(
        &self,
        read: &ParsedRead,
        document: &PageDocument,
    ) -> StdResult<ExtractedParts, ReadFailure> {
        self.deps
            .extractor
            .extract(document, &read.extraction)
            .await
    }

    fn answer(
        &self,
        read: &ParsedRead,
        final_address: WebAddress,
        status: u16,
        extracted: ExtractedParts,
        response: Option<HttpDto>,
        reuse: Reuse,
    ) -> StepAnswer {
        let is_enough = is_sufficient(&read.parts, &extracted);
        let mut extracted = extracted;
        let metadata = extracted.metadata.take();
        StepAnswer {
            final_address,
            status,
            metadata,
            content: ReadContentDto {
                http: response.filter(|_| read.parts.contains(Part::Http)),
                ..ReadContentDto::of(extracted, read.offset, read.max_chars)
            },
            reuse,
            is_sufficient: is_enough,
        }
    }
}

async fn within<T>(
    deadline: Option<Instant>,
    work: impl Future<Output = StdResult<T, ReadFailure>>,
) -> StdResult<T, ReadFailure> {
    let Some(deadline) = deadline else {
        return work.await;
    };
    timeout_at(deadline, work).await.unwrap_or_else(|_| {
        Err(ReadFailure::new(
            FailureCode::Timeout,
            "the site did not answer in the time this read may take",
        ))
    })
}

fn file_of(fetched: &FetchedDocument) -> FileDto {
    let header = |wanted: &str| {
        fetched
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.as_str())
    };
    let given = header("content-disposition")
        .and_then(|value| {
            value
                .split(';')
                .find_map(|part| part.trim().strip_prefix("filename="))
        })
        .map(|name| name.trim_matches('"').to_owned());
    let ending = || {
        fetched
            .final_address
            .path()
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let name: String = given
        .unwrap_or_else(ending)
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"'))
        .take(120)
        .collect();
    FileDto {
        name: if name.is_empty() {
            "file".to_owned()
        } else {
            name
        },
        media_type: header("content-type")
            .and_then(|value| value.split(';').next())
            .map(|kind| kind.trim().to_ascii_lowercase())
            .filter(|kind| kind.contains('/'))
            .unwrap_or_else(|| "application/octet-stream".to_owned()),
        bytes: fetched.body.len() as u64,
        url: None,
        base64: Some(STANDARD.encode(&fetched.body)),
    }
}
