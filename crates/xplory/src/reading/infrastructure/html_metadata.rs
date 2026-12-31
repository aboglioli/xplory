use std::collections::BTreeMap;

use scraper::Html;
use xplory_address::WebAddress;

use crate::reading::domain::{MetadataSource, PageMetadata, Sourced};

use super::html_links::link_addresses;
use super::html_region::fixed_selector;
use super::html_text::{clean_text, collapse};

const IMAGE_KEYS: [(&str, MetadataSource); 4] = [
    ("og:image:secure_url", MetadataSource::OpenGraph),
    ("og:image", MetadataSource::OpenGraph),
    ("twitter:image", MetadataSource::Twitter),
    ("twitter:image:src", MetadataSource::Twitter),
];

pub(super) struct HeadValues {
    pub(super) open_graph: BTreeMap<String, String>,
    pub(super) twitter: BTreeMap<String, String>,
    named: BTreeMap<String, String>,
}

pub(super) fn metadata(
    html: &Html,
    base: &WebAddress,
    document_address: &WebAddress,
) -> PageMetadata {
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

pub(super) fn head_values(html: &Html) -> HeadValues {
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
