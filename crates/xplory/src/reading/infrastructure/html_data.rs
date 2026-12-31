use std::collections::BTreeMap;

use scraper::Html;
use serde_json::{Value, json};

use crate::reading::domain::StructuredData;

use super::html_metadata::head_values;
use super::html_region::fixed_selector;

const MAX_LINKED_DATA_BLOCKS: usize = 100;

pub(super) fn structured(html: &Html) -> StructuredData {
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

pub(super) fn embedded_data(html: &Html) -> Value {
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

pub(super) fn structured_from_text(content: &str) -> StructuredData {
    StructuredData {
        linked_data: serde_json::from_str::<Value>(content).into_iter().collect(),
        ..StructuredData::default()
    }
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

fn without_prefix(values: BTreeMap<String, String>, prefix: &str) -> BTreeMap<String, String> {
    values
        .into_iter()
        .map(|(key, value)| (key.strip_prefix(prefix).unwrap_or(&key).to_owned(), value))
        .collect()
}
