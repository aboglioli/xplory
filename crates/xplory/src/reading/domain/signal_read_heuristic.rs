use xplory_address::WebAddress;

use super::page::{ExtractedParts, PageSignals};
use super::read_heuristic::{Opinion, ReadHeuristic, ReadVerdict, Reading};
use super::read_plan::{RenderPolicy, Shortfall};
use super::requested_parts::{Part, RequestedParts};

const NAME: &str = "signals";
const MIN_READABLE_TEXT: usize = 200;
const MIN_SHORT_PAGE_TEXT: usize = 80;

#[derive(Debug, Default, Clone, Copy)]
pub struct SignalReadHeuristic;

impl ReadHeuristic for SignalReadHeuristic {
    fn preferred_render(&self, address: &WebAddress) -> Option<Opinion<RenderPolicy>> {
        address
            .has_route_in_fragment()
            .then_some(Opinion::new(NAME, RenderPolicy::Required))
    }

    fn verdict(&self, reading: &Reading<'_>) -> Option<Opinion<ReadVerdict>> {
        let verdict = shortfall(reading.parts, reading.signals, reading.extracted)
            .map_or(ReadVerdict::Enough, ReadVerdict::Short);
        Some(Opinion::new(NAME, verdict))
    }
}

fn shortfall(
    parts: &RequestedParts,
    signals: &PageSignals,
    extracted: &ExtractedParts,
) -> Option<Shortfall> {
    let runs_scripts = signals.script_count > 0;
    if runs_scripts && (extracted.is_missing_a_selection() || extracted.evidence.has_unfilled_field)
    {
        return Some(Shortfall::Selection);
    }
    let wants_content = extracted.trail.is_some() || parts.iter().any(|part| part.is_content());
    let is_unfilled = runs_scripts
        && (signals.text_length < MIN_SHORT_PAGE_TEXT
            || (signals.text_length < MIN_READABLE_TEXT && signals.has_empty_container)
            || signals.has_empty_main
            || signals.has_empty_list);
    let lacks_content = signals.text_length < MIN_READABLE_TEXT;
    if wants_content && ((signals.asks_for_scripting && lacks_content) || is_unfilled) {
        return Some(Shortfall::Text);
    }
    let wants_the_region = parts.iter().any(|part| part.is_scoped());
    if wants_the_region && runs_scripts && extracted.evidence.has_unfilled_region {
        return Some(Shortfall::Selection);
    }
    let has_no_title = extracted
        .metadata
        .as_ref()
        .is_some_and(|metadata| metadata.title.is_none());
    (parts.contains(Part::Metadata) && has_no_title).then_some(Shortfall::Title)
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::{
        MetadataSource, PageMetadata, SelectionGap, SelectionNote, Sourced,
    };

    use super::*;

    fn parts(list: &[Part]) -> RequestedParts {
        RequestedParts::new(list.iter().copied()).unwrap()
    }

    fn judged(parts: &RequestedParts, extracted: &ExtractedParts) -> Option<Shortfall> {
        shortfall(parts, &extracted.signals.unwrap_or_default(), extracted)
    }

    #[test]
    fn a_page_that_asks_for_scripting_is_not_enough_for_content() {
        let shell = ExtractedParts {
            signals: Some(PageSignals {
                text_length: 20,
                script_count: 3,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        };
        assert!(judged(&parts(&[Part::Markdown]), &shell).is_some());
        let article = ExtractedParts {
            signals: Some(PageSignals {
                text_length: 5000,
                script_count: 3,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        };
        assert!(judged(&parts(&[Part::Markdown]), &article).is_none());
    }

    #[test]
    fn scripting_elsewhere_does_not_make_a_complete_article_insufficient() {
        let complete = ExtractedParts {
            signals: Some(PageSignals {
                text_length: 5000,
                script_count: 2,
                asks_for_scripting: true,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        };
        assert!(judged(&parts(&[Part::Markdown]), &complete).is_none());
        let empty_list = ExtractedParts {
            signals: Some(PageSignals {
                text_length: 5000,
                script_count: 1,
                has_empty_list: true,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        };
        assert_eq!(
            judged(&parts(&[Part::Markdown]), &empty_list),
            Some(Shortfall::Text)
        );
        assert!(judged(&parts(&[Part::Data]), &empty_list).is_none());
    }

    #[test]
    fn a_short_page_is_enough_unless_a_script_still_has_to_fill_it() {
        let short = |has_empty_container| ExtractedParts {
            signals: Some(PageSignals {
                text_length: 150,
                script_count: 1,
                has_empty_container,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        };
        assert!(judged(&parts(&[Part::Markdown]), &short(false)).is_none());
        assert!(judged(&parts(&[Part::Markdown]), &short(true)).is_some());
    }

    #[test]
    fn a_page_with_scripts_is_not_enough_while_a_selector_has_no_match() {
        let page = |script_count, missing: &[&str]| ExtractedParts {
            fields: Some(serde_json::json!({ "name": null, "price": null })),
            notes: missing
                .iter()
                .map(|name| SelectionNote {
                    option: format!("select.fields.{name}"),
                    gap: SelectionGap::NoMatch,
                })
                .collect(),
            signals: Some(PageSignals {
                text_length: 5000,
                script_count,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        };
        let fields = RequestedParts::only(Part::Fields);
        assert!(judged(&fields, &page(1, &["name", "price"])).is_some());
        assert!(judged(&fields, &page(1, &["price"])).is_some());
        assert!(judged(&fields, &page(1, &["offers.price"])).is_some());
        assert!(judged(&fields, &page(1, &[])).is_none());
        assert!(judged(&fields, &page(0, &["name", "price"])).is_none());
    }

    #[test]
    fn a_long_menu_does_not_hide_a_main_part_that_scripts_still_have_to_fill() {
        let page = |has_empty_main, script_count| ExtractedParts {
            signals: Some(PageSignals {
                text_length: 5000,
                script_count,
                has_empty_main,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        };
        let markdown = parts(&[Part::Markdown]);
        assert_eq!(judged(&markdown, &page(true, 1)), Some(Shortfall::Text));
        assert_eq!(judged(&markdown, &page(true, 0)), None);
        assert_eq!(judged(&markdown, &page(false, 1)), None);
        assert_eq!(judged(&parts(&[Part::Data]), &page(true, 1)), None);
    }

    #[test]
    fn metadata_without_a_title_is_not_enough() {
        let untitled = ExtractedParts {
            metadata: Some(PageMetadata::default()),
            ..ExtractedParts::default()
        };
        assert!(judged(&parts(&[Part::Metadata]), &untitled).is_some());
        let titled = ExtractedParts {
            metadata: Some(PageMetadata {
                title: Some(Sourced::new("A title".to_owned(), MetadataSource::Html)),
                ..PageMetadata::default()
            }),
            ..ExtractedParts::default()
        };
        assert!(judged(&parts(&[Part::Metadata]), &titled).is_none());
    }
}
