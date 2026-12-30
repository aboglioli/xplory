use std::collections::{BTreeMap, HashSet};
use std::result::Result as StdResult;

use async_trait::async_trait;
use dom_smoothie::Readability;
use ego_tree::NodeId;
use ego_tree::iter::Edge;
use htmd::HtmlToMarkdown;
use scraper::node::Node;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Value, json};
use tokio::task::spawn_blocking;
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    DataPicker, DocumentExtractor, DocumentKind, ExtractedParts, ExtractionRequest, FailureCode,
    FieldPlace, FieldRules, FieldValue, FoundPassages, LinkKind, MetadataSource, PageDocument,
    PageLink, PageMetadata, PageResource, PageScope, PageSignals, PageTrail, Part, Picked,
    ReadFailure, ResourceKind, SelectionGap, SelectionNote, Sourced, StructuredData,
    is_loading_text, may_be_loading,
};

use super::field_extraction::{FieldElements, FieldExtraction, FieldScope, check_path};

const MIN_MAIN_TEXT: usize = 20;
const PASSWORD_FIELD: &str = "input[type=password i]";
const CONSENT_FORM: &str = "form[action*=consent i]";
const BUSY_REGION: &str = "[aria-busy=true], [role=progressbar]";
const CONTENT_WITHOUT_TEXT: &str =
    "img, picture, video, audio, object, embed, iframe, input, select, textarea";
const SKIPPED_ELEMENTS: [&str; 8] = [
    "script", "style", "noscript", "template", "svg", "head", "iframe", "canvas",
];
const BLOCK_ELEMENTS: [&str; 30] = [
    "p",
    "div",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "aside",
    "nav",
    "li",
    "ul",
    "ol",
    "tr",
    "table",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "br",
    "hr",
    "pre",
    "blockquote",
    "dd",
    "dt",
    "dl",
    "figure",
    "form",
    "details",
];
const IMAGE_KEYS: [(&str, MetadataSource); 4] = [
    ("og:image:secure_url", MetadataSource::OpenGraph),
    ("og:image", MetadataSource::OpenGraph),
    ("twitter:image", MetadataSource::Twitter),
    ("twitter:image:src", MetadataSource::Twitter),
];
const READABLE_PARTS: [Part; 3] = [Part::Text, Part::Markdown, Part::Matches];
const MAX_LINKS: usize = 5000;
const MAX_LINKED_DATA_BLOCKS: usize = 100;
const MAX_LINK_TEXT: usize = 200;

#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlDocumentExtractor;

struct HeadValues {
    open_graph: BTreeMap<String, String>,
    twitter: BTreeMap<String, String>,
    named: BTreeMap<String, String>,
}

#[async_trait]
impl DocumentExtractor for HtmlDocumentExtractor {
    fn check(&self, request: &ExtractionRequest) -> Result<()> {
        let scope = &request.scope;
        for (option, selector) in [
            ("scope.include", &scope.include),
            ("scope.exclude", &scope.exclude),
        ] {
            if let Some(selector) = selector {
                check_selector(option, selector)?;
            }
        }
        for (part, scope) in &request.regions {
            for (name, selector) in [("include", &scope.include), ("exclude", &scope.exclude)] {
                if let Some(selector) = selector {
                    check_selector(&format!("select.{}.{name}", part.as_str()), selector)?;
                }
            }
        }
        if let Some(PageTrail::Next(selector)) = &request.trail {
            check_selector("follow.next", selector)?;
        }
        request
            .fields
            .as_ref()
            .map_or(Ok(()), |rules| check_fields("select.fields", rules))
    }

    async fn extract(
        &self,
        document: &PageDocument,
        request: &ExtractionRequest,
    ) -> StdResult<ExtractedParts, ReadFailure> {
        let document = document.clone();
        let request = request.clone();
        spawn_blocking(move || extract_parts(&document, &request))
            .await
            .map_err(|_| {
                ReadFailure::new(
                    FailureCode::UnsupportedContent,
                    "the document could not be parsed",
                )
            })?
    }
}

#[async_trait]
impl DataPicker for HtmlDocumentExtractor {
    fn check_rules(&self, option: &str, rules: &FieldRules) -> Result<()> {
        if rules.reads_elements() {
            return Err(DomainError::validation(
                option,
                "takes only paths that start with $: the body is JSON, not markup",
            ));
        }
        check_fields(option, rules)
    }

    async fn pick(&self, documents: Vec<String>, rules: &FieldRules, option: &str) -> Vec<Picked> {
        let count = documents.len();
        let rules = rules.clone();
        let option = option.to_owned();
        spawn_blocking(move || {
            documents
                .iter()
                .map(|document| picked(document, &rules, &option))
                .collect()
        })
        .await
        .unwrap_or_else(|_| vec![Picked::NotData; count])
    }
}

fn picked(document: &str, rules: &FieldRules, option: &str) -> Picked {
    let Ok(data) = serde_json::from_str::<Value>(document) else {
        return Picked::NotData;
    };
    let scope = FieldScope {
        elements: FieldElements::NotMarkup,
        data: Some(&data),
    };
    let (values, notes, _) = FieldExtraction::of(scope, rules, None, option);
    Picked::Values(values, notes)
}

struct Selected {
    html: Html,
    markup: String,
    included: Option<Vec<NodeId>>,
    notes: Vec<SelectionNote>,
}

fn extract_parts(
    document: &PageDocument,
    request: &ExtractionRequest,
) -> StdResult<ExtractedParts, ReadFailure> {
    if document.kind == DocumentKind::PlainText {
        return Ok(plain_text_parts(document, request));
    }
    let page = Html::parse_document(&document.content);
    let base = base_address(&page, &document.address);
    let wants = |part| request.parts.contains(part);
    let mut parts = ExtractedParts {
        signals: signals(&page),
        ..ExtractedParts::default()
    };
    if wants(Part::Metadata) {
        parts.metadata = Some(metadata(&page, &base, &document.address));
    }
    if wants(Part::Data) {
        parts.data = Some(structured(&page));
    }
    let data = request
        .fields
        .as_ref()
        .filter(|rules| rules.reads_data())
        .map(|_| embedded_data(&page));
    parts.trail = request
        .trail
        .as_ref()
        .map(|trail| followed(trail, &page, &base, &document.address))
        .transpose()?;
    let whole = Selected {
        html: page,
        markup: document.content.clone(),
        included: None,
        notes: Vec::new(),
    };
    let mut selected = whole.narrowed(&request.scope)?;
    parts.notes.append(&mut selected.notes);
    parts.signals.has_unfilled_scope =
        request.scope.include.is_some() && is_unfilled(selected.html.root_element(), &[], 1);
    if wants(Part::Fields)
        && let Some(rules) = &request.fields
    {
        let roots = selected.roots();
        let scope = FieldScope {
            elements: match selected.included {
                Some(_) => FieldElements::Included(&roots),
                None => FieldElements::Inside(selected.html.root_element()),
            },
            data: data.as_ref(),
        };
        let (fields, notes, evidence) = FieldExtraction::of(
            scope,
            rules,
            Some((&base, &document.address)),
            "select.fields",
        );
        parts.signals.has_matched_field = evidence.has_match;
        parts.signals.has_unfilled_field = evidence.has_placeholder;
        parts.fields = Some(fields);
        parts.notes.extend(notes);
    }
    let shared = |part| wants(part) && !request.regions.iter().any(|(p, _)| *p == part);
    project(
        &selected,
        request,
        shared,
        &base,
        &document.address,
        &mut parts,
    );
    let mut seen = HashSet::new();
    for (_, scope) in &request.regions {
        if !seen.insert(scope) {
            continue;
        }
        let local = selected.copied().narrowed(scope)?;
        let group = |part| {
            request
                .regions
                .iter()
                .any(|(p, s)| *p == part && scope == s)
        };
        if !local.notes.is_empty() {
            for part in request.parts.iter().filter(|p| group(*p)) {
                parts.notes.push(SelectionNote::new(
                    format!("select.{}.include", part.as_str()),
                    SelectionGap::NoMatch,
                ));
            }
        }
        parts.signals.has_unfilled_scope |=
            scope.include.is_some() && is_unfilled(local.html.root_element(), &[], 1);
        project(&local, request, group, &base, &document.address, &mut parts);
    }
    Ok(parts)
}

fn project(
    selected: &Selected,
    request: &ExtractionRequest,
    wants: impl Fn(Part) -> bool + Copy,
    base: &WebAddress,
    address: &WebAddress,
    parts: &mut ExtractedParts,
) {
    let roots = selected.roots();
    if wants(Part::Links) {
        parts.links = Some(links(&roots, base, address));
    }
    if wants(Part::Assets) {
        parts.assets = Some(resources(&roots, base));
    }
    if READABLE_PARTS.into_iter().any(wants) {
        let whole = &selected.markup;
        let reads_the_article = |part: Part| wants(part) && request.article_parts.contains(&part);
        let article = READABLE_PARTS
            .into_iter()
            .any(reads_the_article)
            .then(|| main_content(whole, address))
            .flatten();
        if article.is_none() {
            parts.notes.extend(
                request
                    .article_parts
                    .iter()
                    .filter(|part| wants(**part))
                    .map(|part| {
                        SelectionNote::new(
                            format!("select.{}.main_content", part.as_str()),
                            SelectionGap::NoArticle,
                        )
                    }),
            );
        }
        let article_for = |part| article.as_deref().filter(|_| reads_the_article(part));
        let article_text = article
            .as_deref()
            .map(|article| visible_text(Html::parse_document(article).root_element()));
        let page_text = visible_text(selected.html.root_element());
        let text_for = |part| {
            article_text
                .as_ref()
                .filter(|_| reads_the_article(part))
                .unwrap_or(&page_text)
        };
        for part in [Part::Text, Part::Markdown]
            .into_iter()
            .filter(|part| wants(*part))
        {
            let text = text_for(part);
            let is_busy = article_for(part).is_none()
                && matches!(roots.as_slice(), [root] if is_busy_element(*root));
            if is_loading_text(text, is_busy) {
                parts.notes.push(SelectionNote::new(
                    format!("select.{}", part.as_str()),
                    SelectionGap::Placeholder,
                ));
            }
        }
        if wants(Part::Markdown) {
            parts.markdown = Some(markdown(article_for(Part::Markdown).unwrap_or(whole)));
        }
        if wants(Part::Matches)
            && let Some(passages) = &request.passages
        {
            let found = passages.find_in(text_for(Part::Matches));
            parts.notes.extend(unanswered(&found));
            parts.matches = Some(found);
        }
        if wants(Part::Text) {
            parts.text = Some(text_for(Part::Text).clone());
        }
    }
    if wants(Part::Html) {
        parts.html = Some(selected.markup.clone());
    }
}

fn plain_text_parts(document: &PageDocument, request: &ExtractionRequest) -> ExtractedParts {
    let text = clean_text(&document.content);
    let wants = |part| request.parts.contains(part);
    let matches = request
        .passages
        .as_ref()
        .map(|passages| passages.find_in(&text));
    let mut notes: Vec<SelectionNote> = [
        ("scope.include", request.scope.include.is_some()),
        ("scope.exclude", request.scope.exclude.is_some()),
    ]
    .into_iter()
    .filter(|(_, is_given)| *is_given)
    .map(|(option, _)| SelectionNote::new(option, SelectionGap::NotMarkup))
    .chain(article_notes(request, SelectionGap::NotMarkup))
    .collect();
    for (part, scope) in &request.regions {
        for (name, selector) in [("include", &scope.include), ("exclude", &scope.exclude)] {
            if selector.is_some() {
                notes.push(SelectionNote::new(
                    format!("select.{}.{name}", part.as_str()),
                    SelectionGap::NotMarkup,
                ));
            }
        }
    }
    let fields = request.fields.as_ref().map(|rules| {
        let data: Option<Value> = serde_json::from_str(&document.content).ok();
        let scope = FieldScope {
            elements: FieldElements::NotMarkup,
            data: data.as_ref(),
        };
        let (fields, gaps, _) = FieldExtraction::of(
            scope,
            rules,
            Some((&document.address, &document.address)),
            "select.fields",
        );
        notes.extend(gaps);
        fields
    });
    notes.extend(matches.iter().flat_map(unanswered));
    ExtractedParts {
        fields,
        trail: request.trail.as_ref().map(|_| Vec::new()),
        notes,
        signals: PageSignals {
            text_length: text.chars().count(),
            is_plain_text: true,
            ..PageSignals::default()
        },
        markdown: wants(Part::Markdown).then(|| text.clone()),
        html: wants(Part::Html).then(|| document.content.clone()),
        matches,
        metadata: wants(Part::Metadata).then(PageMetadata::default),
        links: wants(Part::Links).then(Vec::new),
        assets: wants(Part::Assets).then(Vec::new),
        data: wants(Part::Data).then(|| structured_from_text(&document.content)),
        text: wants(Part::Text).then_some(text),
    }
}

fn article_notes(
    request: &ExtractionRequest,
    gap: SelectionGap,
) -> impl Iterator<Item = SelectionNote> + '_ {
    request
        .article_parts
        .iter()
        .map(move |part| SelectionNote::new(format!("select.{}.main_content", part.as_str()), gap))
}

fn unanswered(found: &FoundPassages) -> Vec<SelectionNote> {
    found
        .unanswered()
        .into_iter()
        .map(|query| SelectionNote::new(format!("select.matches.{query}"), SelectionGap::NoMatch))
        .collect()
}

fn check_selector(option: &str, selector: &str) -> Result<()> {
    Selector::parse(selector).map(|_| ()).map_err(|_| {
        DomainError::validation(option, format!("is not a valid CSS selector: {selector}"))
    })
}

fn check_fields(path: &str, rules: &FieldRules) -> Result<()> {
    rules.iter().try_for_each(|(name, rule)| {
        let path = format!("{path}.{name}");
        match rule.place() {
            FieldPlace::Element {
                selector: Some(selector),
                ..
            } => check_selector(&path, selector)?,
            FieldPlace::Current | FieldPlace::Element { selector: None, .. } => {}
            FieldPlace::Data(place) => check_path(place)
                .map_err(|reason| DomainError::validation(&path, format!("{reason}: {place}")))?,
        }
        if let Some(exclude) = rule.exclude() {
            check_selector(&path, exclude)?;
        }
        match rule.value() {
            FieldValue::Object(rules) => check_fields(&path, rules),
            _ => Ok(()),
        }
    })
}

fn followed(
    trail: &PageTrail,
    page: &Html,
    base: &WebAddress,
    document_address: &WebAddress,
) -> StdResult<Vec<WebAddress>, ReadFailure> {
    Ok(match trail {
        PageTrail::Links => links(&[page.root_element()], base, document_address)
            .into_iter()
            .map(|link| link.address)
            .collect(),
        PageTrail::Next(next) => page
            .select(&selector(next)?)
            .next()
            .and_then(|element| base.join(element.attr("href")?).ok())
            .into_iter()
            .collect(),
    })
}

fn structured_from_text(content: &str) -> StructuredData {
    StructuredData {
        linked_data: serde_json::from_str::<Value>(content).into_iter().collect(),
        ..StructuredData::default()
    }
}

fn selector(text: &str) -> StdResult<Selector, ReadFailure> {
    Selector::parse(text).map_err(|_| {
        ReadFailure::new(
            FailureCode::InvalidSelection,
            format!("{text} is not a valid selector"),
        )
    })
}

fn fixed_selector(text: &'static str) -> Selector {
    Selector::parse(text).unwrap_or_else(|_| unreachable!("the selector {text} is a constant"))
}

fn base_address(html: &Html, document_address: &WebAddress) -> WebAddress {
    html.select(&fixed_selector("base[href]"))
        .filter_map(|element| element.attr("href"))
        .find_map(|href| document_address.join(href).ok())
        .unwrap_or_else(|| document_address.clone())
}

fn signals(html: &Html) -> PageSignals {
    let text = visible_text(html.root_element());
    let lowered = text.to_lowercase();
    let noscript: String = html
        .select(&fixed_selector("noscript"))
        .flat_map(|element| element.text())
        .collect::<String>()
        .to_lowercase();
    let asks_for_scripting = noscript.contains("javascript")
        || [
            "enable javascript",
            "requires javascript",
            "habilita javascript",
            "activa javascript",
        ]
        .iter()
        .any(|phrase| lowered.contains(phrase));
    let has = |wanted: &'static str| html.select(&fixed_selector(wanted)).next().is_some();
    PageSignals {
        text_length: text.chars().count(),
        script_count: html
            .select(&fixed_selector("script"))
            .filter(|script| {
                script
                    .attr("type")
                    .is_none_or(|kind| kind == "module" || kind.contains("javascript"))
            })
            .count(),
        asks_for_scripting,
        has_empty_container: html
            .select(&fixed_selector("body > div, body > main, body > section"))
            .any(|element| {
                element.child_elements().next().is_none()
                    && element.text().all(|text| text.trim().is_empty())
            }),
        has_empty_main: has_empty_main(html),
        has_unfilled_scope: false,
        has_matched_field: false,
        has_unfilled_field: false,
        has_password_field: has(PASSWORD_FIELD),
        has_consent_form: has(CONSENT_FORM),
        is_plain_text: false,
    }
}

fn has_empty_main(html: &Html) -> bool {
    let main: Vec<ElementRef<'_>> = html.select(&fixed_selector("main, [role=main]")).collect();
    let is_marked = !main.is_empty();
    if !is_marked
        && html
            .select(&fixed_selector("body header, body nav, body footer"))
            .next()
            .is_none()
    {
        return false;
    }
    let (regions, around): (_, &[&str]) = match is_marked {
        true => (main, &["nav", "aside"]),
        false => (
            html.select(&fixed_selector("body")).collect(),
            &["header", "nav", "aside", "footer"],
        ),
    };
    regions
        .iter()
        .all(|region| is_unfilled(*region, around, MIN_MAIN_TEXT))
}

fn is_unfilled(region: ElementRef<'_>, around: &[&str], least_text: usize) -> bool {
    let has = |wanted: &'static str| region.select(&fixed_selector(wanted)).next().is_some();
    if has(CONTENT_WITHOUT_TEXT) {
        return false;
    }
    let text = visible_text_outside(region, around);
    text.chars().count() < least_text || may_be_loading(&text, has(BUSY_REGION))
}

pub(super) fn is_waiting(element: ElementRef<'_>, text: &str) -> bool {
    is_loading_text(text, is_busy_element(element))
}

fn is_busy_element(element: ElementRef<'_>) -> bool {
    element.attr("aria-busy") == Some("true") || element.attr("role") == Some("progressbar")
}

fn head_values(html: &Html) -> HeadValues {
    let mut values = HeadValues {
        open_graph: BTreeMap::new(),
        twitter: BTreeMap::new(),
        named: BTreeMap::new(),
    };
    for element in html.select(&fixed_selector("meta[content]")) {
        let content = collapse(&clean_text(element.attr("content").unwrap_or_default()));
        if content.is_empty() {
            continue;
        }
        let key = element
            .attr("property")
            .or_else(|| element.attr("name"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let target = if key.starts_with("og:") || key.starts_with("article:") {
            &mut values.open_graph
        } else if key.starts_with("twitter:") {
            &mut values.twitter
        } else {
            &mut values.named
        };
        if !key.is_empty() {
            target.entry(key).or_insert(content);
        }
    }
    values
}

fn metadata(html: &Html, base: &WebAddress, document_address: &WebAddress) -> PageMetadata {
    let values = head_values(html);
    let sourced = |map: &BTreeMap<String, String>, key: &str, source| {
        map.get(key)
            .map(|value| Sourced::new(value.clone(), source))
    };
    let html_title = html
        .select(&fixed_selector("title"))
        .map(|element| collapse(&clean_text(&element.text().collect::<String>())))
        .find(|title| !title.is_empty())
        .map(|title| Sourced::new(title, MetadataSource::Html));
    let image = IMAGE_KEYS
        .iter()
        .find_map(|(key, source)| {
            let map = if *source == MetadataSource::OpenGraph {
                &values.open_graph
            } else {
                &values.twitter
            };
            let address = base.join(map.get(*key)?).ok()?;
            Some(Sourced::new(address, source.clone()))
        })
        .or_else(|| {
            link_addresses(html, base, "image_src")
                .into_iter()
                .next()
                .map(|address| Sourced::new(address, MetadataSource::Html))
        });
    let icon = link_addresses(html, base, "icon")
        .into_iter()
        .next()
        .or_else(|| document_address.join("/favicon.ico").ok())
        .map(|address| Sourced::new(address, MetadataSource::Html));
    PageMetadata {
        title: sourced(&values.open_graph, "og:title", MetadataSource::OpenGraph)
            .or_else(|| sourced(&values.twitter, "twitter:title", MetadataSource::Twitter))
            .or(html_title),
        description: sourced(
            &values.open_graph,
            "og:description",
            MetadataSource::OpenGraph,
        )
        .or_else(|| {
            sourced(
                &values.twitter,
                "twitter:description",
                MetadataSource::Twitter,
            )
        })
        .or_else(|| sourced(&values.named, "description", MetadataSource::Html)),
        site_name: sourced(
            &values.open_graph,
            "og:site_name",
            MetadataSource::OpenGraph,
        )
        .or_else(|| sourced(&values.named, "application-name", MetadataSource::Html)),
        image,
        icon,
        author: sourced(&values.named, "author", MetadataSource::Html),
        language: html
            .root_element()
            .attr("lang")
            .map(|language| language.trim().to_owned())
            .filter(|language| !language.is_empty()),
        canonical: link_addresses(html, base, "canonical").into_iter().next(),
        published_at: values
            .open_graph
            .get("article:published_time")
            .or_else(|| values.named.get("date"))
            .cloned(),
    }
}

fn link_addresses(html: &Html, base: &WebAddress, rel: &str) -> Vec<WebAddress> {
    html.root_element()
        .select(&fixed_selector("link[rel][href]"))
        .filter(|element| rel_tokens(element).iter().any(|token| token == rel))
        .filter_map(|element| base.join(element.attr("href")?).ok())
        .collect()
}

fn rel_tokens(element: &ElementRef<'_>) -> Vec<String> {
    element
        .attr("rel")
        .unwrap_or_default()
        .split_ascii_whitespace()
        .map(str::to_ascii_lowercase)
        .collect()
}

fn structured(html: &Html) -> StructuredData {
    let values = head_values(html);
    let linked_data = html
        .select(&fixed_selector("script[type=\"application/ld+json\"]"))
        .take(MAX_LINKED_DATA_BLOCKS)
        .filter_map(|element| {
            serde_json::from_str::<Value>(&element.text().collect::<String>()).ok()
        })
        .collect();
    StructuredData {
        linked_data,
        open_graph: without_prefix(values.open_graph, "og:"),
        twitter: without_prefix(values.twitter, "twitter:"),
    }
}

fn without_prefix(values: BTreeMap<String, String>, prefix: &str) -> BTreeMap<String, String> {
    values
        .into_iter()
        .map(|(key, value)| (key.strip_prefix(prefix).unwrap_or(&key).to_owned(), value))
        .collect()
}

fn json_shown_by_a_browser(html: &Html) -> Option<Value> {
    let children = fixed_selector("body > *");
    let mut shown = html
        .select(&children)
        .filter(|element| element.attr("class") != Some("json-formatter-container"));
    let only = shown
        .next()
        .filter(|element| element.value().name() == "pre")?;
    if shown.next().is_some() {
        return None;
    }
    serde_json::from_str::<Value>(&only.text().collect::<String>())
        .ok()
        .filter(|document| document.is_object() || document.is_array())
}

fn embedded_data(html: &Html) -> Value {
    if let Some(document) = json_shown_by_a_browser(html) {
        return document;
    }
    let data = structured(html);
    json!({
        "linked_data": data.linked_data,
        "open_graph": data.open_graph,
        "twitter": data.twitter,
    })
}

pub(super) fn matches_in<'a, 's>(
    roots: &'s [ElementRef<'a>],
    selector: &'s Selector,
) -> impl Iterator<Item = ElementRef<'a>> + 's
where
    'a: 's,
{
    roots.iter().copied().flat_map(move |root| {
        Some(root)
            .filter(|node| selector.matches(node))
            .into_iter()
            .chain(root.select(selector))
    })
}

pub(super) fn links(
    roots: &[ElementRef<'_>],
    base: &WebAddress,
    document_address: &WebAddress,
) -> Vec<PageLink> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let wanted = fixed_selector("a[href], area[href], link[rel][href]");
    for element in matches_in(roots, &wanted) {
        if found.len() >= MAX_LINKS {
            break;
        }
        let rel = rel_tokens(&element);
        let Some(kind) = link_kind(&element, &rel) else {
            continue;
        };
        let Some(address) = element.attr("href").and_then(|href| base.join(href).ok()) else {
            continue;
        };
        if !seen.insert((address.as_str().to_owned(), kind as u8)) {
            continue;
        }
        let text: String = collapse(&clean_text(&element.text().collect::<String>()))
            .chars()
            .take(MAX_LINK_TEXT)
            .collect();
        found.push(PageLink {
            is_same_site: address.is_same_site(document_address),
            address,
            text,
            rel,
            kind,
        });
    }
    found
}

fn link_kind(element: &ElementRef<'_>, rel: &[String]) -> Option<LinkKind> {
    if element.value().name() != "link" {
        return Some(LinkKind::Anchor);
    }
    let has = |token: &str| rel.iter().any(|candidate| candidate == token);
    let media_type = element
        .attr("type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if has("canonical") {
        return Some(LinkKind::Canonical);
    }
    if has("sitemap") {
        return Some(LinkKind::Sitemap);
    }
    if has("alternate")
        && (media_type.contains("rss")
            || media_type.contains("atom")
            || media_type.contains("feed"))
    {
        return Some(LinkKind::Feed);
    }
    if has("alternate") {
        return Some(LinkKind::Alternate);
    }
    None
}

pub(super) fn resources(roots: &[ElementRef<'_>], base: &WebAddress) -> Vec<PageResource> {
    let style_selector = fixed_selector("link[rel][href]");
    let stylesheets = matches_in(roots, &style_selector)
        .filter(|element| {
            rel_tokens(element)
                .iter()
                .any(|token| token == "stylesheet")
        })
        .filter_map(|element| base.join(element.attr("href")?).ok())
        .map(|address| PageResource {
            address,
            kind: ResourceKind::Stylesheet,
        });
    let script_selector = fixed_selector("script[src]");
    let scripts = matches_in(roots, &script_selector)
        .filter_map(|element| base.join(element.attr("src")?).ok())
        .map(|address| PageResource {
            address,
            kind: ResourceKind::Script,
        });
    stylesheets.chain(scripts).collect()
}

impl Selected {
    fn empty(notes: Vec<SelectionNote>) -> Self {
        Self {
            html: Html::parse_document(""),
            markup: String::new(),
            included: Some(Vec::new()),
            notes,
        }
    }

    fn copied(&self) -> Self {
        Self {
            html: self.html.clone(),
            markup: String::new(),
            included: self.included.clone(),
            notes: Vec::new(),
        }
    }

    fn roots(&self) -> Vec<ElementRef<'_>> {
        match &self.included {
            None => vec![self.html.root_element()],
            Some(ids) => ids
                .iter()
                .filter_map(|id| self.html.tree.get(*id).and_then(ElementRef::wrap))
                .collect(),
        }
    }

    fn narrowed(self, scope: &PageScope) -> StdResult<Self, ReadFailure> {
        if scope.is_whole_page() {
            return Ok(self);
        }
        let roots = self.roots();
        let excluded = match &scope.exclude {
            Some(exclude) => matches_in(&roots, &selector(exclude)?)
                .map(|e| e.id())
                .collect(),
            None => Vec::new(),
        };
        let included = match &scope.include {
            Some(include) => {
                let matched = outermost(&roots, &selector(include)?);
                if matched.is_empty() {
                    return Ok(Self::empty(vec![SelectionNote::new(
                        "scope.include",
                        SelectionGap::NoMatch,
                    )]));
                }
                Some(matched)
            }
            None => self.included,
        };
        Ok(select_region(self.html, included, excluded))
    }
}

fn select_region(
    mut html: Html,
    mut included: Option<Vec<NodeId>>,
    excluded: Vec<NodeId>,
) -> Selected {
    let beside = included
        .as_ref()
        .map(|included| outside_of(&html, included))
        .unwrap_or_default();
    for id in excluded.into_iter().chain(beside) {
        if let Some(mut node) = html.tree.get_mut(id) {
            node.detach();
        }
    }
    let has_root = html
        .tree
        .root()
        .children()
        .any(|node| node.value().is_element());
    if !has_root {
        return Selected::empty(Vec::new());
    }
    let markup = match &mut included {
        None => html.html(),
        Some(included) => {
            let root = html.tree.root().id();
            included.retain(|id| {
                html.tree
                    .get(*id)
                    .and_then(|node| node.ancestors().last())
                    .is_some_and(|top| top.id() == root)
            });
            included
                .iter()
                .filter_map(|id| html.tree.get(*id))
                .filter_map(ElementRef::wrap)
                .map(|element| element.html())
                .collect::<Vec<_>>()
                .join("\n")
        }
    };
    Selected {
        html,
        markup,
        included,
        notes: Vec::new(),
    }
}

fn outermost(roots: &[ElementRef<'_>], selector: &Selector) -> Vec<NodeId> {
    let matched: Vec<_> = matches_in(roots, selector).collect();
    let ids: HashSet<NodeId> = matched.iter().map(|element| element.id()).collect();
    matched
        .iter()
        .filter(|element| !element.ancestors().any(|above| ids.contains(&above.id())))
        .map(|element| element.id())
        .collect()
}

fn outside_of(html: &Html, included: &[NodeId]) -> Vec<NodeId> {
    let kept: HashSet<NodeId> = included.iter().copied().collect();
    let above: HashSet<NodeId> = included
        .iter()
        .filter_map(|id| html.tree.get(*id))
        .flat_map(|node| node.ancestors().map(|above| above.id()))
        .collect();
    above
        .iter()
        .filter_map(|id| html.tree.get(*id))
        .flat_map(|node| node.children())
        .map(|node| node.id())
        .filter(|id| !kept.contains(id) && !above.contains(id))
        .collect()
}

fn main_content(content: &str, address: &WebAddress) -> Option<String> {
    let mut readability = Readability::new(content, Some(address.as_str()), None).ok()?;
    let article = readability.parse().ok()?;
    let main = article.content.to_string();
    (!main.trim().is_empty()).then_some(main)
}

pub(super) fn markdown(content: &str) -> String {
    HtmlToMarkdown::builder()
        .skip_tags(SKIPPED_ELEMENTS.to_vec())
        .build()
        .convert(content)
        .map(|converted| clean_text(converted.trim()))
        .unwrap_or_default()
}

pub(super) fn visible_text(root: ElementRef<'_>) -> String {
    visible_text_outside(root, &[])
}

fn visible_text_outside(root: ElementRef<'_>, left_out: &[&str]) -> String {
    let is_skipped = |name: &str| SKIPPED_ELEMENTS.contains(&name) || left_out.contains(&name);
    let mut raw = String::new();
    let mut skipped_depth = 0_usize;
    for edge in root.traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Element(element) if is_skipped(element.name()) => skipped_depth += 1,
                Node::Element(element)
                    if skipped_depth == 0 && BLOCK_ELEMENTS.contains(&element.name()) =>
                {
                    raw.push('\n');
                }
                Node::Text(text) if skipped_depth == 0 => raw.push_str(&text.text),
                _ => {}
            },
            Edge::Close(node) => match node.value() {
                Node::Element(element) if is_skipped(element.name()) => {
                    skipped_depth = skipped_depth.saturating_sub(1);
                }
                Node::Element(element)
                    if skipped_depth == 0 && BLOCK_ELEMENTS.contains(&element.name()) =>
                {
                    raw.push('\n');
                }
                _ => {}
            },
        }
    }
    clean_text(&raw)
        .lines()
        .map(collapse)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| !is_dangerous_character(*c))
        .collect()
}

fn is_dangerous_character(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

pub(super) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::{
        FieldRule, PassageQueries, PassageQuery, PassageSearch, RequestedParts,
    };

    use super::*;

    const PAGE: &str = r##"<!doctype html>
<html lang="es-AR">
<head>
  <base href="https://cdn.example.com/assets/">
  <title>  Auriculares   Nova </title>
  <meta name="description" content="Descripción simple">
  <meta property="og:title" content="Auriculares Nova X">
  <meta property="og:description" content="Los mejores auriculares">
  <meta property="og:image" content="/img/nova.png">
  <meta property="og:site_name" content="Tienda">
  <meta name="twitter:title" content="Nova en Twitter">
  <meta name="author" content="Ana">
  <meta property="article:published_time" content="2026-01-02T03:04:05Z">
  <link rel="canonical" href="https://shop.example.com/p/nova">
  <link rel="icon" href="icon.png">
  <link rel="alternate" type="application/rss+xml" href="https://shop.example.com/feed.xml">
  <link rel="stylesheet" href="site.css">
  <script src="app.js"></script>
  <script type="application/ld+json">{"@type":"Product","name":"Nova","offers":{"price":"99000"}}</script>
  <script type="application/ld+json">{ not json }</script>
</head>
<body>
  <nav><a href="https://shop.example.com/">Inicio</a></nav>
  <main>
    <h1>Auriculares Nova X</h1>
    <p>Sonido envolvente con micrófono desmontable y cancelación de ruido activa.</p>
    <p class="ad">Publicidad: compre ahora con un descuento que no existe en ningún lado.</p>
    <a href="/p/nova?color=blue#reviews" rel="nofollow NoOpener">Ver  opiniones</a>
    <a href="https://other.example.org/x">Externo</a>
    <a href="javascript:void(0)">Nada</a>
    <a href="mailto:a@example.com">Correo</a>
  </main>
  <script>var hidden = "no debe aparecer";</script>
  <style>.x { color: red }</style>
  <footer><p>Pie de página con datos de contacto de la tienda y enlaces legales.</p></footer>
</body>
</html>"##;

    fn document(content: &str) -> PageDocument {
        PageDocument {
            address: WebAddress::new("https://shop.example.com/p/nova").unwrap(),
            content: content.to_owned(),
            kind: DocumentKind::Markup,
        }
    }

    async fn extract(
        content: &str,
        parts: &[Part],
        scope: PageScope,
        query: Option<&str>,
    ) -> ExtractedParts {
        HtmlDocumentExtractor
            .extract(
                &document(content),
                &ExtractionRequest {
                    parts: RequestedParts::new(parts.iter().copied()).unwrap(),
                    scope,
                    regions: Vec::new(),
                    article_parts: Vec::new(),
                    passages: query.map(|text| {
                        let query = PassageQueries::One(PassageQuery::new(text).unwrap());
                        PassageSearch::new(query, None, None).unwrap()
                    }),
                    fields: None,
                    trail: None,
                },
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn open_graph_wins_over_twitter_and_html_for_the_title() {
        let parts = extract(PAGE, &[Part::Metadata], PageScope::default(), None).await;
        let metadata = parts.metadata.unwrap();
        let title = metadata.title.unwrap();
        assert_eq!(title.value, "Auriculares Nova X");
        assert_eq!(title.source, MetadataSource::OpenGraph);
        assert_eq!(
            metadata.description.unwrap().value,
            "Los mejores auriculares"
        );
        assert_eq!(metadata.site_name.unwrap().value, "Tienda");
        assert_eq!(metadata.author.unwrap().value, "Ana");
        assert_eq!(metadata.language.as_deref(), Some("es-AR"));
        assert_eq!(
            metadata.published_at.as_deref(),
            Some("2026-01-02T03:04:05Z")
        );
        assert_eq!(
            metadata.canonical.unwrap().as_str(),
            "https://shop.example.com/p/nova"
        );
    }

    #[tokio::test]
    async fn relative_references_resolve_against_the_base_element() {
        let parts = extract(
            PAGE,
            &[Part::Metadata, Part::Assets],
            PageScope::default(),
            None,
        )
        .await;
        let metadata = parts.metadata.unwrap();
        assert_eq!(
            metadata.image.unwrap().value.as_str(),
            "https://cdn.example.com/img/nova.png"
        );
        assert_eq!(
            metadata.icon.unwrap().value.as_str(),
            "https://cdn.example.com/assets/icon.png"
        );
        let resources = parts.assets.unwrap();
        assert_eq!(
            resources[0].address.as_str(),
            "https://cdn.example.com/assets/site.css"
        );
        assert_eq!(resources[0].kind, ResourceKind::Stylesheet);
        assert_eq!(
            resources[1].address.as_str(),
            "https://cdn.example.com/assets/app.js"
        );
        assert_eq!(resources[1].kind, ResourceKind::Script);
    }

    #[tokio::test]
    async fn the_html_title_and_the_default_icon_are_the_fallbacks() {
        let page = "<html><head><title> Plain   title </title></head><body></body></html>";
        let metadata = extract(page, &[Part::Metadata], PageScope::default(), None)
            .await
            .metadata
            .unwrap();
        let title = metadata.title.unwrap();
        assert_eq!(title.value, "Plain title");
        assert_eq!(title.source, MetadataSource::Html);
        assert_eq!(
            metadata.icon.unwrap().value.as_str(),
            "https://shop.example.com/favicon.ico"
        );
        assert!(metadata.description.is_none());
    }

    #[tokio::test]
    async fn text_leaves_out_scripts_styles_and_the_head() {
        let text = extract(PAGE, &[Part::Text], PageScope::default(), None)
            .await
            .text
            .unwrap();
        assert!(text.contains("Sonido envolvente"));
        assert!(text.contains("Inicio"));
        assert!(!text.contains("no debe aparecer"));
        assert!(!text.contains("color: red"));
        assert!(!text.contains("Descripción simple"));
        assert!(
            text.lines()
                .all(|line| line == line.trim() && !line.is_empty())
        );
    }

    #[tokio::test]
    async fn a_selection_keeps_the_included_part_and_drops_the_excluded_one() {
        let selection = PageScope {
            include: Some("main".to_owned()),
            exclude: Some(".ad, a".to_owned()),
        };
        let parts = extract(PAGE, &[Part::Text, Part::Markdown], selection, None).await;
        let text = parts.text.unwrap();
        assert!(text.contains("Sonido envolvente"));
        assert!(!text.contains("Publicidad"));
        assert!(!text.contains("Inicio"));
        assert!(!text.contains("Pie de página"));
        let markdown = parts.markdown.unwrap();
        assert!(markdown.starts_with("# Auriculares Nova X"), "{markdown}");
        assert!(!markdown.contains("Publicidad"));
    }

    async fn select(
        content: &str,
        parts: &[Part],
        scope: PageScope,
        fields: Option<FieldRules>,
        trail: Option<PageTrail>,
    ) -> ExtractedParts {
        let request = ExtractionRequest {
            parts: RequestedParts::new(parts.iter().copied()).unwrap(),
            scope,
            regions: Vec::new(),
            article_parts: Vec::new(),
            passages: None,
            fields,
            trail,
        };
        HtmlDocumentExtractor.check(&request).unwrap();
        HtmlDocumentExtractor
            .extract(&document(content), &request)
            .await
            .unwrap()
    }

    fn within(include: Option<&str>, exclude: Option<&str>) -> PageScope {
        PageScope {
            include: include.map(str::to_owned),
            exclude: exclude.map(str::to_owned),
        }
    }

    fn one(place: &str) -> FieldRule {
        FieldRule::new(place, FieldValue::Text).unwrap()
    }

    fn every(place: &str) -> FieldRule {
        one(place).every_match().unwrap()
    }

    fn a(value: FieldValue, place: &str) -> FieldRule {
        FieldRule::new(place, value).unwrap()
    }

    fn rules<const N: usize>(fields: [(&str, FieldRule); N]) -> FieldRules {
        FieldRules::new(fields.map(|(name, rule)| (name.to_owned(), rule))).unwrap()
    }

    fn gaps(parts: &ExtractedParts) -> Vec<(&str, SelectionGap)> {
        parts
            .notes
            .iter()
            .map(|note| (note.option.as_str(), note.gap))
            .collect()
    }

    const CATALOG: &str = r#"<html lang="en"><head><base href="https://shop.example/catalog/"></head><body>
        <h1> Nova  X </h1><span class="price" data-cents="10050">$ 1.100,50</span>
        <aside><li class="offer"><a href="/ad">Ad</a><b>1</b></li></aside>
        <table><tr class="row"><td>Weight</td><td>300 g</td></tr><tr class="row"><td>Colour</td><td>red</td></tr></table>
        <ul class="offers"><li class="offer"><a href="a?x=1">Store A</a><b>90</b><i>new</i></li>
            <li class="offer used"><a href="/b">Store B</a><b>soon</b><script>ignored()</script></li></ul>
        <a rel="next" href="?page=2">More</a>
        </body></html>"#;

    #[tokio::test]
    async fn fields_come_back_in_the_shape_they_are_written_in() {
        let offer = rules([
            ("store", one("a")),
            ("price", a(FieldValue::Number, "b")),
            ("url", one("a@href")),
            ("kind", one("@class")),
            ("state", one("i")),
            ("words", one(":scope")),
            ("first", one(":scope > a")),
        ]);
        let fields = rules([
            ("title", one("h1")),
            ("price", a(FieldValue::Number, ".price")),
            ("cents", a(FieldValue::Number, ".price@data-cents")),
            ("missing", one(".nothing")),
            ("untitled", one("h1@title")),
            ("language", one("@lang")),
            ("stores", every(".offers a")),
            ("markup", a(FieldValue::Html, "h1")),
            ("link", a(FieldValue::Markdown, ".offers li")),
            (
                "offers",
                a(FieldValue::Object(offer), ".offers .offer")
                    .every_match()
                    .unwrap(),
            ),
        ]);
        let parts = select(
            CATALOG,
            &[Part::Fields],
            PageScope::default(),
            Some(fields),
            None,
        )
        .await;
        let found = parts.fields.as_ref().unwrap();
        assert_eq!(found["title"], "Nova X");
        assert_eq!(found["price"], 1100.5);
        assert_eq!(found["cents"].to_string(), "10050");
        assert_eq!(found["missing"], Value::Null);
        assert_eq!(found["untitled"], Value::Null);
        assert_eq!(found["language"], "en");
        assert_eq!(found["stores"], serde_json::json!(["Store A", "Store B"]));
        assert_eq!(found["markup"], "<h1> Nova  X </h1>");
        assert!(found["link"].as_str().unwrap().contains("[Store A]("));
        assert_eq!(
            found["offers"],
            serde_json::json!([
                {"store": "Store A", "price": 90, "url": "https://shop.example/catalog/a?x=1", "kind": "offer", "state": "new", "words": "Store A90new", "first": "Store A"},
                {"store": "Store B", "price": null, "url": "https://shop.example/b", "kind": "offer used", "state": null, "words": "Store Bsoon", "first": "Store B"},
            ])
        );
        assert_eq!(
            gaps(&parts),
            [
                ("select.fields.missing", SelectionGap::NoMatch),
                ("select.fields.offers.price", SelectionGap::NotANumber),
                ("select.fields.untitled", SelectionGap::NoMatch),
            ]
        );
    }

    #[tokio::test]
    async fn an_element_can_leave_out_what_does_not_belong_to_its_value() {
        let offer = rules([("store", one("a")), ("state", one("i"))]);
        let fields = rules([
            ("words", one(".offers li").without("b, i").unwrap()),
            (
                "markup",
                a(FieldValue::Html, ".offers li").without("i").unwrap(),
            ),
            (
                "offers",
                a(FieldValue::Object(offer), ".offers li")
                    .without("i")
                    .unwrap()
                    .every_match()
                    .unwrap(),
            ),
            ("same", one("h1").without(".nothing").unwrap()),
            ("outer", one("li:has(i)").without("ul li i").unwrap()),
        ]);
        let parts = select(
            CATALOG,
            &[Part::Fields],
            PageScope::default(),
            Some(fields),
            None,
        )
        .await;
        assert_eq!(
            parts.fields.clone().unwrap(),
            json!({
                "words": "Store A",
                "markup": "<li class=\"offer\"><a href=\"a?x=1\">Store A</a><b>90</b></li>",
                "offers": [
                    { "store": "Store A", "state": null },
                    { "store": "Store B", "state": null }
                ],
                "same": "Nova X",
                "outer": "Store A90",
            })
        );
        assert_eq!(
            gaps(&parts),
            [("select.fields.offers.state", SelectionGap::NoMatch)]
        );
    }

    const PRODUCT: &str = r#"<html><head><meta property="og:title" content="Nova">
        <script type="application/ld+json">{"@graph":[
            {"@type":"Organization","name":"Shop"},
            {"@type":"Product","name":"Nova X","sku":7,"offers":[{"price":"1.100,50","seller":{"name":"A"}},{"price":90,"seller":null}]}
        ]}</script></head><body><h1>Nova X headphones</h1>
        <script id="state" type="application/json">{"stock":{"units":3,"sizes":["S","M"]}}</script>
        <script id="broken" type="application/json">{"stock":</script></body></html>"#;

    #[tokio::test]
    async fn a_path_takes_values_from_the_data_beside_selectors_that_take_them_from_the_page() {
        let offer = rules([
            ("price", a(FieldValue::Number, "$.price")),
            ("seller", one("$.seller.name")),
        ]);
        let stock = |place: &str| {
            a(
                FieldValue::Object(rules([
                    ("units", one("$.stock.units")),
                    ("sizes", every("$..sizes[*]")),
                    ("tag", one("@id")),
                ])),
                place,
            )
        };
        let fields = rules([
            ("heading", one("h1")),
            ("name", one("$..[?@['@type'] == 'Product'].name")),
            ("sku", one("$..sku")),
            ("prices", every("$..price")),
            (
                "offers",
                a(FieldValue::Object(offer), "$..offers[*]")
                    .every_match()
                    .unwrap(),
            ),
            ("raw", one("$..offers[1]")),
            ("social", one("$.open_graph.title")),
            ("missing", one("$..colour")),
            ("none", every("$..colour")),
            ("unread", a(FieldValue::Number, "$..sku.x")),
            ("words", a(FieldValue::Number, "$..name")),
            ("state", stock("script#state")),
            ("broken", stock("script#broken")),
        ]);
        let parts = select(
            PRODUCT,
            &[Part::Fields],
            PageScope::default(),
            Some(fields),
            None,
        )
        .await;
        assert_eq!(
            parts.fields.clone().unwrap(),
            json!({
                "heading": "Nova X headphones",
                "name": "Nova X",
                "sku": 7,
                "prices": ["1.100,50", 90],
                "offers": [{ "price": 1100.5, "seller": "A" }, { "price": 90, "seller": null }],
                "raw": { "price": 90, "seller": null },
                "social": "Nova",
                "missing": null,
                "none": [],
                "unread": null,
                "words": null,
                "state": { "units": 3, "sizes": ["S", "M"], "tag": "state" },
                "broken": { "units": null, "sizes": [], "tag": "broken" },
            })
        );
        assert_eq!(
            gaps(&parts),
            [
                ("select.fields.broken.sizes", SelectionGap::NoMatch),
                ("select.fields.broken.units", SelectionGap::NoMatch),
                ("select.fields.missing", SelectionGap::NoMatch),
                ("select.fields.none", SelectionGap::NoMatch),
                ("select.fields.unread", SelectionGap::NoMatch),
                ("select.fields.words", SelectionGap::NotANumber),
            ]
        );
    }

    #[test]
    fn a_path_that_is_not_valid_or_could_cost_too_much_is_refused_by_its_name() {
        let check = |place: &str| {
            HtmlDocumentExtractor.check(&ExtractionRequest {
                parts: RequestedParts::only(Part::Fields),
                scope: PageScope::default(),
                regions: Vec::new(),
                article_parts: Vec::new(),
                passages: None,
                fields: Some(rules([("value", one(place))])),
                trail: None,
            })
        };
        for place in ["$", "$..a..b", "$['a..b..c..$']", "$[?@.price < 10].name"] {
            assert!(check(place).is_ok(), "{place}");
        }
        for place in ["$.", "$..a..b..c", "$[?$.a == 1]", "$[", "$..[?@..a..b]"] {
            let error = check(place).unwrap_err().to_string();
            assert!(error.starts_with("select.fields.value"), "{error}");
        }
    }

    #[tokio::test]
    async fn data_nested_too_deep_to_search_twice_is_cut_instead_of_searched() {
        let deep = format!(
            "{}{}{}",
            "[".repeat(100),
            vec!["0"; 60_000].join(","),
            "]".repeat(100)
        );
        let page = format!("<script type='application/ld+json'>{deep}</script>");
        let parts = select(
            &page,
            &[Part::Fields],
            PageScope::default(),
            Some(rules([("twice", one("$..*..*")), ("once", one("$..zero"))])),
            None,
        )
        .await;
        assert_eq!(
            gaps(&parts),
            [
                ("select.fields.once", SelectionGap::NoMatch),
                ("select.fields.twice", SelectionGap::Cut),
            ]
        );
    }

    #[tokio::test]
    async fn a_json_document_answers_paths_and_says_selectors_have_nothing_to_select() {
        let request = ExtractionRequest {
            parts: RequestedParts::only(Part::Fields),
            scope: within(Some("main"), None),
            regions: Vec::new(),
            article_parts: Vec::new(),
            passages: None,
            fields: Some(rules([
                ("ids", every("$.items[*].id")),
                ("total", one("$.total")),
                ("title", one("h1")),
                ("rows", every("li")),
            ])),
            trail: None,
        };
        let json = PageDocument {
            address: WebAddress::new("https://example.com/api").unwrap(),
            content: r#"{"items":[{"id":1},{"id":2}],"total":2}"#.to_owned(),
            kind: DocumentKind::PlainText,
        };
        let parts = HtmlDocumentExtractor
            .extract(&json, &request)
            .await
            .unwrap();
        assert_eq!(
            parts.fields.clone().unwrap(),
            json!({ "ids": [1, 2], "total": 2, "title": null, "rows": [] })
        );
        assert_eq!(
            gaps(&parts),
            [
                ("scope.include", SelectionGap::NotMarkup),
                ("select.fields.rows", SelectionGap::NotMarkup),
                ("select.fields.title", SelectionGap::NotMarkup),
            ]
        );
    }

    #[tokio::test]
    async fn an_area_bounds_every_part_taken_from_the_content() {
        let parts = select(
            CATALOG,
            &[
                Part::Fields,
                Part::Links,
                Part::Html,
                Part::Text,
                Part::Metadata,
            ],
            within(Some(".offers, .offers li"), Some("i, .used")),
            Some(rules([
                ("first", one("li a")),
                ("price", one("body .price")),
                ("stores", every("li a")),
            ])),
            None,
        )
        .await;
        let found = parts.fields.as_ref().unwrap();
        assert_eq!(found["first"], "Store A");
        assert_eq!(found["price"], Value::Null);
        assert_eq!(found["stores"], serde_json::json!(["Store A"]));
        let links = parts.links.as_ref().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0].address.as_str(),
            "https://shop.example/catalog/a?x=1"
        );
        let html = parts.html.as_ref().unwrap();
        assert!(html.starts_with("<ul class=\"offers\">"), "{html}");
        assert!(!html.contains("<i>") && !html.contains("Store B"));
        assert_eq!(html.matches("Store A").count(), 1);
        assert_eq!(parts.text.as_deref(), Some("Store A90"));
        assert!(parts.metadata.is_some());
    }

    #[tokio::test]
    async fn an_area_may_be_the_rows_of_a_table() {
        let row = rules([
            ("name", one("td:first-child")),
            ("value", one("td:last-child")),
        ]);
        let fields = rules([(
            "rows",
            a(FieldValue::Object(row), "tr").every_match().unwrap(),
        )]);
        let parts = select(
            CATALOG,
            &[Part::Fields],
            within(Some("tr.row"), None),
            Some(fields),
            None,
        )
        .await;
        assert_eq!(
            parts.fields.unwrap()["rows"],
            serde_json::json!([
                {"name": "Weight", "value": "300 g"},
                {"name": "Colour", "value": "red"},
            ])
        );
    }

    #[tokio::test]
    async fn an_area_that_is_not_there_leaves_nothing_and_says_so() {
        let nowhere = select(
            CATALOG,
            &[Part::Text, Part::Html, Part::Links],
            within(Some(".nowhere"), None),
            None,
            None,
        )
        .await;
        assert_eq!(nowhere.text.as_deref(), Some(""));
        assert_eq!(nowhere.html.as_deref(), Some(""));
        assert!(nowhere.links.as_ref().unwrap().is_empty());
        assert_eq!(gaps(&nowhere), [("scope.include", SelectionGap::NoMatch)]);
        let nothing_left = select(
            CATALOG,
            &[Part::Text, Part::Html],
            within(Some(".price"), Some("html")),
            None,
            None,
        )
        .await;
        assert_eq!(nothing_left.text.as_deref(), Some(""));
        assert_eq!(nothing_left.html.as_deref(), Some(""));
    }

    #[tokio::test]
    async fn the_way_to_other_pages_is_looked_for_outside_the_area() {
        let area = || within(Some("h1"), None);
        let next = Some(PageTrail::Next("a[rel=next]".to_owned()));
        let list = select(CATALOG, &[Part::Links], area(), None, next).await;
        let trail: Vec<String> = list
            .trail
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(trail, ["https://shop.example/catalog/?page=2"]);
        assert!(list.links.unwrap().is_empty());
        let site = select(CATALOG, &[Part::Text], area(), None, Some(PageTrail::Links)).await;
        assert_eq!(site.trail.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn a_page_without_an_article_is_kept_whole_and_says_so() {
        let read = async |page: &str| {
            let request = ExtractionRequest {
                parts: RequestedParts::new([Part::Text, Part::Markdown]).unwrap(),
                scope: PageScope::default(),
                regions: Vec::new(),
                article_parts: vec![Part::Text],
                passages: None,
                fields: None,
                trail: None,
            };
            HtmlDocumentExtractor
                .extract(&document(page), &request)
                .await
                .unwrap()
        };
        let bare = read("<html><body></body></html>").await;
        assert_eq!(
            gaps(&bare),
            [("select.text.main_content", SelectionGap::NoArticle)]
        );
        let paragraph = "The reader keeps this long sentence, with commas, because it is prose. ";
        let page = format!(
            "<html><body><nav><a href=/a>Menu</a></nav><article><h1>Title</h1><p>{0}</p><p>{0}</p></article></body></html>",
            paragraph.repeat(10)
        );
        let article = read(&page).await;
        assert!(gaps(&article).is_empty());
        let text = article.text.unwrap();
        assert!(text.contains("long sentence") && !text.contains("Menu"));
        assert!(article.markdown.unwrap().contains("Menu"));
    }

    #[tokio::test]
    async fn values_that_are_too_long_or_too_many_are_cut_and_say_so() {
        let page = format!(
            "<html><body><p>{}</p><ul>{}</ul></body></html>",
            "x".repeat(30_000),
            "<li>a</li>".repeat(1200)
        );
        let fields = rules([("text", one("p")), ("items", every("li"))]);
        let parts = select(
            &page,
            &[Part::Fields],
            PageScope::default(),
            Some(fields),
            None,
        )
        .await;
        let found = parts.fields.as_ref().unwrap();
        assert_eq!(found["text"].as_str().unwrap().len(), 20_000);
        assert_eq!(found["items"].as_array().unwrap().len(), 1000);
        assert_eq!(
            gaps(&parts),
            [
                ("select.fields.items", SelectionGap::Cut),
                ("select.fields.text", SelectionGap::Cut),
            ]
        );
    }

    #[test]
    fn a_selector_that_is_not_css_is_refused_by_its_name() {
        let request = |include: &str, next: &str, inner: &str| ExtractionRequest {
            parts: RequestedParts::only(Part::Fields),
            scope: within(Some(include), None),
            regions: Vec::new(),
            article_parts: Vec::new(),
            passages: None,
            fields: Some(rules([(
                "items",
                a(FieldValue::Object(rules([("name", one(inner))])), "li"),
            )])),
            trail: Some(PageTrail::Next(next.to_owned())),
        };
        let check = |request| HtmlDocumentExtractor.check(&request);
        assert!(check(request("main", "a", "b")).is_ok());
        for (broken, option) in [
            (request("main[", "a", "b"), "scope.include"),
            (request("main", "a[[", "b"), "follow.next"),
            (request("main", "a", "b[["), "select.fields.items.name"),
        ] {
            let error = check(broken).unwrap_err().to_string();
            assert!(error.starts_with(option), "{error}");
        }
    }

    #[tokio::test]
    async fn links_are_absolute_classified_and_without_duplicates_or_other_schemes() {
        let links = extract(PAGE, &[Part::Links], PageScope::default(), None)
            .await
            .links
            .unwrap();
        let by_address = |address: &str| {
            links
                .iter()
                .find(|link| link.address.as_str() == address)
                .unwrap()
        };
        let reviews = by_address("https://cdn.example.com/p/nova?color=blue#reviews");
        assert_eq!(reviews.text, "Ver opiniones");
        assert_eq!(reviews.rel, vec!["nofollow", "noopener"]);
        assert_eq!(reviews.kind, LinkKind::Anchor);
        assert!(reviews.is_same_site);
        assert!(!by_address("https://other.example.org/x").is_same_site);
        assert_eq!(
            by_address("https://shop.example.com/p/nova").kind,
            LinkKind::Canonical
        );
        assert_eq!(
            by_address("https://shop.example.com/feed.xml").kind,
            LinkKind::Feed
        );
        assert!(
            links
                .iter()
                .all(|link| link.address.scheme().starts_with("http"))
        );
        assert!(
            !links
                .iter()
                .any(|link| link.address.as_str().ends_with("site.css"))
        );
    }

    #[tokio::test]
    async fn linked_data_blocks_are_parsed_and_invalid_ones_skipped() {
        let structured = extract(PAGE, &[Part::Data], PageScope::default(), None)
            .await
            .data
            .unwrap();
        assert_eq!(structured.linked_data.len(), 1);
        assert_eq!(structured.linked_data[0]["offers"]["price"], "99000");
        assert_eq!(structured.open_graph["title"], "Auriculares Nova X");
        assert_eq!(structured.twitter["title"], "Nova en Twitter");
    }

    #[tokio::test]
    async fn matches_are_the_passages_that_match_the_query_in_page_order() {
        let matches = extract(
            PAGE,
            &[Part::Matches],
            PageScope::default(),
            Some("micrófono tienda"),
        )
        .await
        .matches
        .unwrap();
        let FoundPassages::One(matches) = matches else {
            panic!("{matches:?}");
        };
        assert_eq!(matches.len(), 2);
        assert!(matches[0].contains("micrófono"));
        assert!(matches[1].contains("tienda"));
        let page = "<p>Price: $ 10</p><p>Size: XL</p>";
        for (query, found) in [
            ("price", vec!["Price: $ 10"]),
            ("xl", vec!["Size: XL"]),
            ("blue", vec![]),
        ] {
            let parts = extract(page, &[Part::Matches], PageScope::default(), Some(query)).await;
            let expected = found.iter().map(|text| (*text).to_owned()).collect();
            assert_eq!(parts.matches, Some(FoundPassages::One(expected)));
            assert_eq!(gaps(&parts).is_empty(), !found.is_empty());
        }
    }

    #[tokio::test]
    async fn signals_count_scripts_and_notice_a_request_for_scripting() {
        let shell = "<html><body><div id=app></div><noscript>You need to enable JavaScript to run this app.</noscript><script src=a.js></script><script src=b.js></script></body></html>";
        let signals = extract(shell, &[Part::Text], PageScope::default(), None)
            .await
            .signals;
        assert_eq!(signals.script_count, 2);
        assert_eq!(signals.text_length, 0);
        assert!(signals.asks_for_scripting);
        assert!(signals.has_empty_container);
        let full = extract(PAGE, &[Part::Text], PageScope::default(), None)
            .await
            .signals;
        assert!(!full.asks_for_scripting);
        assert!(!full.has_empty_container);
        assert!(full.text_length > 100);
    }

    #[tokio::test]
    async fn an_empty_main_part_is_noticed_behind_a_long_menu() {
        let menu = "<li><a href=/a>A category of the shop</a></li>".repeat(40);
        let page = |body: &str| {
            format!(
                "<html><body><header><nav><ul>{menu}</ul></nav></header>{body}<script src=a.js></script></body></html>"
            )
        };
        for (body, is_empty) in [
            ("<main></main>", true),
            ("<main><div class=spinner>Loading…</div></main>", true),
            (
                "<div role=main><nav>Home / Shop / Sale / Shoes</nav></div>",
                true,
            ),
            ("<div id=listing></div>", true),
            ("<main><p>No products match your search.</p></main>", false),
            ("<main><img src=/map.png></main>", false),
            (
                "<div id=listing><p>Forty products in this list.</p></div>",
                false,
            ),
        ] {
            let signals = extract(&page(body), &[Part::Text], PageScope::default(), None)
                .await
                .signals;
            assert!(signals.text_length > 200, "{body}");
            assert_eq!(signals.has_empty_main, is_empty, "{body}");
        }
        let bare = extract(
            "<html><body><p>Hi</p><script></script></body></html>",
            &[Part::Text],
            PageScope::default(),
            None,
        )
        .await;
        assert!(!bare.signals.has_empty_main);
    }

    #[tokio::test]
    async fn direction_override_characters_are_removed_from_text() {
        let page = "<html><head><title>safe\u{202e}txt.exe</title></head><body><p>a\u{2066}b\u{0007}c</p></body></html>";
        let parts = extract(
            page,
            &[Part::Metadata, Part::Text],
            PageScope::default(),
            None,
        )
        .await;
        assert_eq!(parts.metadata.unwrap().title.unwrap().value, "safetxt.exe");
        assert_eq!(parts.text.unwrap(), "abc");
    }

    #[tokio::test]
    async fn a_plain_text_document_is_returned_as_text() {
        let plain = PageDocument {
            address: WebAddress::new("https://example.com/data.json").unwrap(),
            content: "{\"name\":\"Nova\"}".to_owned(),
            kind: DocumentKind::PlainText,
        };
        let parts = HtmlDocumentExtractor
            .extract(
                &plain,
                &ExtractionRequest {
                    parts: RequestedParts::new([Part::Text, Part::Data, Part::Links]).unwrap(),
                    scope: PageScope::default(),
                    regions: Vec::new(),
                    article_parts: Vec::new(),
                    passages: None,
                    fields: None,
                    trail: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(parts.text.as_deref(), Some("{\"name\":\"Nova\"}"));
        assert_eq!(parts.data.unwrap().linked_data[0]["name"], "Nova");
        assert!(parts.links.unwrap().is_empty());
    }
}
