use std::collections::{BTreeMap, HashSet};

use async_trait::async_trait;
use dom_smoothie::Readability;
use ego_tree::iter::Edge;
use htmd::HtmlToMarkdown;
use scraper::node::Node;
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use tokio::task::spawn_blocking;
use xplory_address::WebAddress;

use crate::reading::domain::{
    ContentSelection, DocumentExtractor, DocumentKind, ExtractedParts, ExtractionRequest,
    FailureCode, FieldRule, FieldRules, LinkKind, MetadataSource, PageDocument, PageLink,
    PageMetadata, PageResource, PageSignals, Part, ReadFailure, ResourceKind, Sourced,
    StructuredData,
};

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
const MAX_LINKS: usize = 5000;
const MAX_LINKED_DATA_BLOCKS: usize = 100;
const MAX_LINK_TEXT: usize = 200;
const MAX_EXCERPTS: usize = 5;
const MAX_EXCERPT_LENGTH: usize = 600;
const MIN_PASSAGE_LENGTH: usize = 40;
const MAX_FIELD_ITEMS: usize = 1000;
const MAX_FIELD_CHARS: usize = 5000;
const ADDRESS_ATTRIBUTES: [&str; 4] = ["href", "src", "action", "poster"];

#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlDocumentExtractor;

struct HeadValues {
    open_graph: BTreeMap<String, String>,
    twitter: BTreeMap<String, String>,
    named: BTreeMap<String, String>,
}

#[async_trait]
impl DocumentExtractor for HtmlDocumentExtractor {
    async fn extract(
        &self,
        document: &PageDocument,
        request: &ExtractionRequest,
    ) -> Result<ExtractedParts, ReadFailure> {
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

fn extract_parts(
    document: &PageDocument,
    request: &ExtractionRequest,
) -> Result<ExtractedParts, ReadFailure> {
    if document.kind == DocumentKind::PlainText {
        return Ok(plain_text_parts(document, request));
    }
    let html = Html::parse_document(&document.content);
    let base = base_address(&html, &document.address);
    let wants = |part| request.parts.contains(part);
    let mut parts = ExtractedParts {
        signals: signals(&html),
        ..ExtractedParts::default()
    };
    if wants(Part::Metadata) {
        parts.metadata = Some(metadata(&html, &base, &document.address));
    }
    if wants(Part::Data) {
        parts.data = Some(structured(&html));
    }
    if wants(Part::Links) {
        parts.links = Some(links(&html, &base, &document.address));
    }
    if wants(Part::Assets) {
        parts.assets = Some(resources(&html, &base));
    }
    if wants(Part::Html) {
        parts.html = Some(document.content.clone());
    }
    if wants(Part::Fields)
        && let Some(rules) = &request.fields
    {
        parts.fields = Some(fields(html.root_element(), rules, &base)?);
    }
    if wants(Part::Text) || wants(Part::Markdown) || wants(Part::Matches) {
        let content = selected_content(document, &request.selection)?;
        let text = visible_text(Html::parse_document(&content).root_element());
        if wants(Part::Markdown) {
            parts.markdown = Some(markdown(&content));
        }
        if wants(Part::Matches) {
            parts.matches = Some(matching_passages(&text, request.query.as_deref()));
        }
        if wants(Part::Text) {
            parts.text = Some(text);
        }
    }
    Ok(parts)
}

fn plain_text_parts(document: &PageDocument, request: &ExtractionRequest) -> ExtractedParts {
    let text = clean_text(&document.content);
    let wants = |part| request.parts.contains(part);
    ExtractedParts {
        fields: None,
        signals: PageSignals {
            text_length: text.chars().count(),
            is_plain_text: true,
            ..PageSignals::default()
        },
        markdown: wants(Part::Markdown).then(|| text.clone()),
        html: wants(Part::Html).then(|| document.content.clone()),
        matches: wants(Part::Matches).then(|| matching_passages(&text, request.query.as_deref())),
        metadata: wants(Part::Metadata).then(PageMetadata::default),
        links: wants(Part::Links).then(Vec::new),
        assets: wants(Part::Assets).then(Vec::new),
        data: wants(Part::Data).then(|| structured_from_text(&document.content)),
        text: wants(Part::Text).then_some(text),
    }
}

fn structured_from_text(content: &str) -> StructuredData {
    StructuredData {
        linked_data: serde_json::from_str::<Value>(content).into_iter().collect(),
        ..StructuredData::default()
    }
}

fn selector(text: &str) -> Result<Selector, ReadFailure> {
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
        is_plain_text: false,
    }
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
    html.select(&fixed_selector("link[rel][href]"))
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
        open_graph: values.open_graph,
        twitter: values.twitter,
    }
}

fn links(html: &Html, base: &WebAddress, document_address: &WebAddress) -> Vec<PageLink> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for element in html.select(&fixed_selector("a[href], area[href], link[rel][href]")) {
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

fn resources(html: &Html, base: &WebAddress) -> Vec<PageResource> {
    let stylesheets = link_addresses(html, base, "stylesheet")
        .into_iter()
        .map(|address| PageResource {
            address,
            kind: ResourceKind::Stylesheet,
        });
    let script_selector = fixed_selector("script[src]");
    let scripts = html
        .select(&script_selector)
        .filter_map(|element| base.join(element.attr("src")?).ok())
        .map(|address| PageResource {
            address,
            kind: ResourceKind::Script,
        });
    stylesheets.chain(scripts).collect()
}

fn fields(
    scope: ElementRef<'_>,
    rules: &FieldRules,
    base: &WebAddress,
) -> Result<Value, ReadFailure> {
    let mut object = serde_json::Map::new();
    for (name, rule) in rules.iter() {
        let matched: Vec<ElementRef<'_>> = match rule.selector() {
            Some(text) => scope
                .select(&selector(text)?)
                .take(MAX_FIELD_ITEMS)
                .collect(),
            None => vec![scope],
        };
        let mut values = matched
            .into_iter()
            .map(|element| field_value(element, rule, base));
        let value = if rule.takes_all() {
            Value::Array(values.collect::<Result<Vec<_>, _>>()?)
        } else {
            values.next().transpose()?.unwrap_or(Value::Null)
        };
        object.insert(name.to_owned(), value);
    }
    Ok(Value::Object(object))
}

fn field_value(
    element: ElementRef<'_>,
    rule: &FieldRule,
    base: &WebAddress,
) -> Result<Value, ReadFailure> {
    if let Some(nested) = rule.fields() {
        return fields(element, nested, base);
    }
    let Some(attribute) = rule.attribute() else {
        let text: String = collapse(&visible_text(element))
            .chars()
            .take(MAX_FIELD_CHARS)
            .collect();
        return Ok(Value::String(text));
    };
    let Some(value) = element.attr(attribute) else {
        return Ok(Value::Null);
    };
    let value = if ADDRESS_ATTRIBUTES.contains(&attribute) {
        base.join(value)
            .map_or_else(|_| value.to_owned(), |address| address.as_str().to_owned())
    } else {
        value.to_owned()
    };
    Ok(Value::String(value.chars().take(MAX_FIELD_CHARS).collect()))
}

fn selected_content(
    document: &PageDocument,
    selection: &ContentSelection,
) -> Result<String, ReadFailure> {
    let mut content = document.content.clone();
    if selection.should_keep_main_content_only {
        content = main_content(&content, &document.address).unwrap_or(content);
    }
    if let Some(include) = &selection.include {
        let include = selector(include)?;
        content = Html::parse_document(&content)
            .select(&include)
            .map(|element| element.html())
            .collect::<Vec<_>>()
            .join("\n");
    }
    if let Some(exclude) = &selection.exclude {
        let exclude = selector(exclude)?;
        let mut html = Html::parse_document(&content);
        let excluded: Vec<_> = html.select(&exclude).map(|element| element.id()).collect();
        for id in excluded {
            if let Some(mut node) = html.tree.get_mut(id) {
                node.detach();
            }
        }
        content = html.html();
    }
    Ok(content)
}

fn main_content(content: &str, address: &WebAddress) -> Option<String> {
    let mut readability = Readability::new(content, Some(address.as_str()), None).ok()?;
    let article = readability.parse().ok()?;
    let main = article.content.to_string();
    (!main.trim().is_empty()).then_some(main)
}

fn markdown(content: &str) -> String {
    HtmlToMarkdown::builder()
        .skip_tags(SKIPPED_ELEMENTS.to_vec())
        .build()
        .convert(content)
        .map(|converted| clean_text(converted.trim()))
        .unwrap_or_default()
}

fn visible_text(root: ElementRef<'_>) -> String {
    let mut raw = String::new();
    let mut skipped_depth = 0_usize;
    for edge in root.traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Element(element) if SKIPPED_ELEMENTS.contains(&element.name()) => {
                    skipped_depth += 1
                }
                Node::Element(element)
                    if skipped_depth == 0 && BLOCK_ELEMENTS.contains(&element.name()) =>
                {
                    raw.push('\n');
                }
                Node::Text(text) if skipped_depth == 0 => raw.push_str(&text.text),
                _ => {}
            },
            Edge::Close(node) => match node.value() {
                Node::Element(element) if SKIPPED_ELEMENTS.contains(&element.name()) => {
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

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn matching_passages(text: &str, query: Option<&str>) -> Vec<String> {
    let passages: Vec<&str> = text
        .lines()
        .filter(|line| line.chars().count() >= MIN_PASSAGE_LENGTH)
        .collect();
    let terms: Vec<String> = query
        .unwrap_or_default()
        .to_lowercase()
        .split_whitespace()
        .filter(|term| term.chars().count() > 2)
        .map(str::to_owned)
        .collect();
    let truncated = |passage: &str| passage.chars().take(MAX_EXCERPT_LENGTH).collect::<String>();
    if terms.is_empty() {
        return passages
            .iter()
            .take(MAX_EXCERPTS)
            .map(|passage| truncated(passage))
            .collect();
    }
    let mut scored: Vec<(usize, usize, &str)> = passages
        .iter()
        .enumerate()
        .map(|(position, passage)| {
            let lowered = passage.to_lowercase();
            let score = terms
                .iter()
                .map(|term| lowered.matches(term.as_str()).count())
                .sum();
            (score, position, *passage)
        })
        .filter(|(score, _, _)| *score > 0)
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
    scored.truncate(MAX_EXCERPTS);
    scored.sort_by_key(|(_, position, _)| *position);
    scored
        .into_iter()
        .map(|(_, _, passage)| truncated(passage))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::RequestedParts;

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
        selection: ContentSelection,
        query: Option<&str>,
    ) -> ExtractedParts {
        HtmlDocumentExtractor
            .extract(
                &document(content),
                &ExtractionRequest {
                    parts: RequestedParts::new(parts.iter().copied()).unwrap(),
                    selection,
                    query: query.map(str::to_owned),
                    fields: None,
                },
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn open_graph_wins_over_twitter_and_html_for_the_title() {
        let parts = extract(PAGE, &[Part::Metadata], ContentSelection::default(), None).await;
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
            ContentSelection::default(),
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
        let metadata = extract(page, &[Part::Metadata], ContentSelection::default(), None)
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
        let text = extract(PAGE, &[Part::Text], ContentSelection::default(), None)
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
        let selection = ContentSelection {
            include: Some("main".to_owned()),
            exclude: Some(".ad, a".to_owned()),
            should_keep_main_content_only: false,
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

    #[tokio::test]
    async fn named_fields_are_taken_from_the_page_as_text_attributes_and_lists() {
        let page = r#"<html><head><base href="https://shop.example/catalog/"></head><body>
            <h1> Nova  X </h1><span class="price">$ 100</span>
            <ul><li class="offer"><a href="a?x=1">Store A</a><b>90</b></li>
                <li class="offer"><a href="/b">Store B</a><b>95</b><script>ignored()</script></li></ul>
            </body></html>"#;
        let text =
            |selector: &str| FieldRule::new(Some(selector.to_owned()), None, false, None).unwrap();
        let offer = FieldRules::new([
            ("store".to_owned(), text("a")),
            ("price".to_owned(), text("b")),
            (
                "url".to_owned(),
                FieldRule::new(Some("a".to_owned()), Some("href".to_owned()), false, None).unwrap(),
            ),
            (
                "kind".to_owned(),
                FieldRule::new(None, Some("class".to_owned()), false, None).unwrap(),
            ),
        ])
        .unwrap();
        let rules = FieldRules::new([
            ("title".to_owned(), text("h1")),
            ("price".to_owned(), text(".price")),
            ("missing".to_owned(), text(".nothing")),
            (
                "stores".to_owned(),
                FieldRule::new(Some("li a".to_owned()), None, true, None).unwrap(),
            ),
            (
                "offers".to_owned(),
                FieldRule::new(Some("li.offer".to_owned()), None, true, Some(offer)).unwrap(),
            ),
        ])
        .unwrap();
        let request = ExtractionRequest {
            parts: RequestedParts::only(Part::Fields),
            selection: ContentSelection::default(),
            query: None,
            fields: Some(rules),
        };
        let parts = HtmlDocumentExtractor
            .extract(&document(page), &request)
            .await
            .unwrap();
        assert_eq!(
            parts.fields.unwrap(),
            serde_json::json!({
                "title": "Nova X",
                "price": "$ 100",
                "missing": null,
                "stores": ["Store A", "Store B"],
                "offers": [
                    {"store": "Store A", "price": "90", "url": "https://shop.example/catalog/a?x=1", "kind": "offer"},
                    {"store": "Store B", "price": "95", "url": "https://shop.example/b", "kind": "offer"},
                ],
            })
        );

        let broken = ExtractionRequest {
            fields: Some(FieldRules::new([("bad".to_owned(), text("li[["))]).unwrap()),
            ..request
        };
        let failure = HtmlDocumentExtractor
            .extract(&document(page), &broken)
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::InvalidSelection);
    }

    #[tokio::test]
    async fn an_invalid_selector_is_reported() {
        let failure = HtmlDocumentExtractor
            .extract(
                &document(PAGE),
                &ExtractionRequest {
                    parts: RequestedParts::new([Part::Text]).unwrap(),
                    selection: ContentSelection {
                        include: Some("main[".to_owned()),
                        ..ContentSelection::default()
                    },
                    query: None,
                    fields: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::InvalidSelection);
    }

    #[tokio::test]
    async fn links_are_absolute_classified_and_without_duplicates_or_other_schemes() {
        let links = extract(PAGE, &[Part::Links], ContentSelection::default(), None)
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
        let structured = extract(PAGE, &[Part::Data], ContentSelection::default(), None)
            .await
            .data
            .unwrap();
        assert_eq!(structured.linked_data.len(), 1);
        assert_eq!(structured.linked_data[0]["offers"]["price"], "99000");
        assert_eq!(structured.open_graph["og:title"], "Auriculares Nova X");
        assert_eq!(structured.twitter["twitter:title"], "Nova en Twitter");
    }

    #[tokio::test]
    async fn matches_are_the_passages_that_match_the_query_in_page_order() {
        let matches = extract(
            PAGE,
            &[Part::Matches],
            ContentSelection::default(),
            Some("micrófono tienda"),
        )
        .await
        .matches
        .unwrap();
        assert_eq!(matches.len(), 2);
        assert!(matches[0].contains("micrófono"));
        assert!(matches[1].contains("tienda"));
    }

    #[tokio::test]
    async fn signals_count_scripts_and_notice_a_request_for_scripting() {
        let shell = "<html><body><div id=app></div><noscript>You need to enable JavaScript to run this app.</noscript><script src=a.js></script><script src=b.js></script></body></html>";
        let signals = extract(shell, &[Part::Text], ContentSelection::default(), None)
            .await
            .signals;
        assert_eq!(signals.script_count, 2);
        assert_eq!(signals.text_length, 0);
        assert!(signals.asks_for_scripting);
        assert!(signals.has_empty_container);
        let full = extract(PAGE, &[Part::Text], ContentSelection::default(), None)
            .await
            .signals;
        assert!(!full.asks_for_scripting);
        assert!(!full.has_empty_container);
        assert!(full.text_length > 100);
    }

    #[tokio::test]
    async fn direction_override_characters_are_removed_from_text() {
        let page = "<html><head><title>safe\u{202e}txt.exe</title></head><body><p>a\u{2066}b\u{0007}c</p></body></html>";
        let parts = extract(
            page,
            &[Part::Metadata, Part::Text],
            ContentSelection::default(),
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
                    selection: ContentSelection::default(),
                    query: None,
                    fields: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(parts.text.as_deref(), Some("{\"name\":\"Nova\"}"));
        assert_eq!(parts.data.unwrap().linked_data[0]["name"], "Nova");
        assert!(parts.links.unwrap().is_empty());
    }
}
