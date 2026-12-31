use scraper::{ElementRef, Html};

use crate::reading::domain::{PageSignals, is_loading_text, may_be_loading};

use super::html_region::fixed_selector;
use super::html_text::{visible_text, visible_text_outside};

const MIN_MAIN_TEXT: usize = 20;
const PASSWORD_FIELD: &str = "input[type=password i]";
const CONSENT_FORM: &str = "form[action*=consent i]";
const BUSY_REGION: &str = "[aria-busy=true], [role=progressbar]";
const CONTENT_WITHOUT_TEXT: &str =
    "img, picture, video, audio, object, embed, iframe, input, select, textarea";

pub(super) fn signals(html: &Html) -> PageSignals {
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
        has_empty_list: has_empty_list(html),
        has_password_field: has(PASSWORD_FIELD),
        has_consent_form: has(CONSENT_FORM),
        is_plain_text: false,
    }
}

pub(super) fn plain_text_signals(text: &str) -> PageSignals {
    PageSignals {
        text_length: text.chars().count(),
        is_plain_text: true,
        ..PageSignals::default()
    }
}

fn has_empty_list(html: &Html) -> bool {
    const EXCLUDED_ANCESTORS: [&str; 5] = ["article", "aside", "footer", "header", "nav"];
    let main: Vec<ElementRef<'_>> = html.select(&fixed_selector("main, [role=main]")).collect();
    let regions: Vec<ElementRef<'_>> = match main.is_empty() {
        true => html.select(&fixed_selector("body")).collect(),
        false => main,
    };
    let is_empty = |list: ElementRef<'_>| {
        list.child_elements().next().is_none()
            && list.text().all(|text| text.trim().is_empty())
            && !list.ancestors().any(|ancestor| {
                ancestor
                    .value()
                    .as_element()
                    .is_some_and(|element| EXCLUDED_ANCESTORS.contains(&element.name()))
            })
    };
    regions.iter().any(|region| {
        region
            .select(&fixed_selector("ul, ol, table, tbody"))
            .any(is_empty)
    })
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

pub(super) fn is_unfilled(region: ElementRef<'_>, around: &[&str], least_text: usize) -> bool {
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

pub(super) fn is_busy_element(element: ElementRef<'_>) -> bool {
    element.attr("aria-busy") == Some("true") || element.attr("role") == Some("progressbar")
}
