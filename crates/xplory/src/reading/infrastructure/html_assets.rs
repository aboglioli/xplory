use scraper::ElementRef;
use xplory_address::WebAddress;

use crate::reading::domain::{PageResource, ResourceKind};

use super::html_links::rel_tokens;
use super::html_region::{fixed_selector, matches_in};

pub(super) fn assets(roots: &[ElementRef<'_>], base: &WebAddress) -> Vec<PageResource> {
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
