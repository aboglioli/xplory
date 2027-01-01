use serde_json::{Value, json};
use xplory_address::WebAddress;

use crate::reading::domain::{
    DocumentExtractor, DocumentKind, ExtractedParts, ExtractionRequest, FieldRule, FieldRules,
    FieldValue, FoundPassages, LinkKind, MetadataSource, PageDocument, PageScope, PageTrail, Part,
    PassageQueries, PassageQuery, PassageSearch, RequestedParts, ResourceKind, SelectionGap,
};

use super::html_document_extractor::HtmlDocumentExtractor;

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
        .signals
        .unwrap();
    assert_eq!(signals.script_count, 2);
    assert_eq!(signals.text_length, 0);
    assert!(signals.asks_for_scripting);
    assert!(signals.has_empty_container);
    let full = extract(PAGE, &[Part::Text], PageScope::default(), None)
        .await
        .signals
        .unwrap();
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
            .signals
            .unwrap();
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
    assert!(!bare.signals.unwrap().has_empty_main);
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

#[tokio::test]
async fn everything_asked_of_a_document_is_given_whatever_its_kind() {
    let request = ExtractionRequest {
        parts: RequestedParts::new([
            Part::Metadata,
            Part::Text,
            Part::Markdown,
            Part::Html,
            Part::Links,
            Part::Data,
            Part::Assets,
            Part::Matches,
            Part::Fields,
        ])
        .unwrap(),
        scope: PageScope::default(),
        regions: Vec::new(),
        article_parts: Vec::new(),
        passages: Some(
            PassageSearch::new(
                PassageQueries::One(PassageQuery::new("nova").unwrap()),
                None,
                None,
            )
            .unwrap(),
        ),
        fields: Some(rules([("title", one("h1"))])),
        trail: Some(PageTrail::Links),
    };
    for kind in [DocumentKind::Markup, DocumentKind::PlainText] {
        for content in [PAGE, ""] {
            let given = HtmlDocumentExtractor
                .extract(
                    &PageDocument {
                        kind,
                        ..document(content)
                    },
                    &request,
                )
                .await
                .unwrap();
            assert!(request.admit(given).is_ok(), "{kind:?} {content:?}");
        }
    }
}
