use std::collections::HashSet;
use std::result::Result as StdResult;

use async_trait::async_trait;
use scraper::Html;
use serde_json::Value;
use tokio::task::spawn_blocking;
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    DataPicker, DocumentExtractor, DocumentKind, ExtractedParts, ExtractionRequest, FailureCode,
    FieldPlace, FieldRules, FieldValue, FoundPassages, PageDocument, PageMetadata, PageSignals,
    PageTrail, Part, Picked, ReadFailure, SelectionGap, SelectionNote, is_loading_text,
};

use super::field_extraction::{FieldElements, FieldExtraction, FieldScope, check_path};
use super::html_assets::assets;
use super::html_data::{embedded_data, structured, structured_from_text};
use super::html_links::{followed, links};
use super::html_markdown::markdown;
use super::html_metadata::metadata;
use super::html_region::{Selected, base_address, check_selector, main_content};
use super::html_signals::{is_busy_element, is_unfilled, signals};
use super::html_text::{clean_text, visible_text};

const READABLE_PARTS: [Part; 3] = [Part::Text, Part::Markdown, Part::Matches];

#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlDocumentExtractor;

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
        parts.assets = Some(assets(&roots, base));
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
