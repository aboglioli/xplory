use std::collections::HashSet;
use std::result::Result as StdResult;

use scraper::{ElementRef, Html};
use xplory_address::WebAddress;

use crate::reading::domain::{LinkKind, PageLink, PageTrail, ReadFailure};

use super::html_region::{fixed_selector, matches_in, selector};
use super::html_text::{clean_text, collapse};

const MAX_LINKS: usize = 5000;
const MAX_LINK_TEXT: usize = 200;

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

pub(super) fn followed(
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

pub(super) fn link_addresses(html: &Html, base: &WebAddress, rel: &str) -> Vec<WebAddress> {
    html.root_element()
        .select(&fixed_selector("link[rel][href]"))
        .filter(|element| rel_tokens(element).iter().any(|token| token == rel))
        .filter_map(|element| base.join(element.attr("href")?).ok())
        .collect()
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

pub(super) fn rel_tokens(element: &ElementRef<'_>) -> Vec<String> {
    element
        .attr("rel")
        .unwrap_or_default()
        .split_ascii_whitespace()
        .map(str::to_ascii_lowercase)
        .collect()
}
