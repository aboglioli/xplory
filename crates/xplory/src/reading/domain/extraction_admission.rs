use std::result::Result as StdResult;

use super::document_extractor::ExtractionRequest;
use super::page::{ExtractedParts, SelectionEvidence, SelectionGap, SelectionNote};
use super::read_failure::{FailureCode, ReadFailure};
use super::requested_parts::Part;

impl ExtractionRequest {
    pub fn admit(&self, parts: ExtractedParts) -> StdResult<ExtractedParts, ReadFailure> {
        let ExtractedParts {
            metadata,
            text,
            markdown,
            html,
            links,
            data,
            assets,
            matches,
            fields,
            trail,
            notes,
            evidence,
            signals,
        } = parts;
        Ok(ExtractedParts {
            metadata: self.part(Part::Metadata, metadata)?,
            text: self.part(Part::Text, text)?,
            markdown: self.part(Part::Markdown, markdown)?,
            html: self.part(Part::Html, html)?,
            links: self.part(Part::Links, links)?,
            data: self.part(Part::Data, data)?,
            assets: self.part(Part::Assets, assets)?,
            matches: self.part(Part::Matches, matches)?,
            fields: self.part(Part::Fields, fields)?,
            trail: required(self.trail.is_some(), trail, "links to follow")?,
            notes: notes
                .into_iter()
                .filter(|note| self.asked_for(note))
                .collect(),
            evidence: self.relevant(evidence),
            signals,
        })
    }

    fn part<T>(&self, part: Part, value: Option<T>) -> StdResult<Option<T>, ReadFailure> {
        required(self.parts.contains(part), value, part.as_str())
    }

    fn relevant(&self, evidence: SelectionEvidence) -> SelectionEvidence {
        let wants_fields = self.parts.contains(Part::Fields);
        let wants_region = self.scope.include.is_some()
            || self
                .regions
                .iter()
                .any(|(part, scope)| scope.include.is_some() && self.parts.contains(*part));
        SelectionEvidence {
            has_unfilled_region: evidence.has_unfilled_region && wants_region,
            has_matched_field: evidence.has_matched_field && wants_fields,
            has_unfilled_field: evidence.has_unfilled_field && wants_fields,
        }
    }

    fn asked_for(&self, note: &SelectionNote) -> bool {
        match note.option.as_str() {
            "page" => note.gap == SelectionGap::PageCut,
            "scope.include" => self.scope.include.is_some(),
            "scope.exclude" => self.scope.exclude.is_some(),
            option if option == "follow" || option.starts_with("follow.") => self.trail.is_some(),
            option => option
                .strip_prefix("select.")
                .and_then(|rest| rest.split('.').next())
                .is_some_and(|name| self.parts.iter().any(|part| part.as_str() == name)),
        }
    }
}

fn required<T>(is_asked: bool, value: Option<T>, name: &str) -> StdResult<Option<T>, ReadFailure> {
    if !is_asked {
        return Ok(None);
    }
    value.map(Some).ok_or_else(|| {
        ReadFailure::new(
            FailureCode::UnsupportedContent,
            format!("the document extractor did not give the requested {name}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use xplory_address::WebAddress;

    use super::*;
    use crate::reading::domain::{
        FoundPassages, PageMetadata, PageScope, PageTrail, RequestedParts, SelectionNote,
    };

    fn request(parts: &[Part]) -> ExtractionRequest {
        ExtractionRequest {
            parts: RequestedParts::new(parts.iter().copied()).unwrap(),
            scope: PageScope::default(),
            regions: Vec::new(),
            article_parts: Vec::new(),
            passages: None,
            fields: None,
            trail: None,
        }
    }

    fn filled(parts: &[Part]) -> ExtractedParts {
        let mut extracted = ExtractedParts {
            notes: vec![
                SelectionNote::new("page", SelectionGap::PageCut),
                SelectionNote::new("select.text", SelectionGap::NoMatch),
                SelectionNote::new("select.textual", SelectionGap::NoMatch),
                SelectionNote::new("select.fields.missing", SelectionGap::NoMatch),
                SelectionNote::new("scope.include", SelectionGap::NoMatch),
            ],
            evidence: SelectionEvidence {
                has_unfilled_region: true,
                has_matched_field: true,
                has_unfilled_field: true,
            },
            signals: Some(Default::default()),
            trail: Some(vec![WebAddress::new("https://shop.example/next").unwrap()]),
            ..ExtractedParts::default()
        };
        for part in parts {
            match part {
                Part::Metadata => extracted.metadata = Some(PageMetadata::default()),
                Part::Text => extracted.text = Some("text".to_owned()),
                Part::Markdown => extracted.markdown = Some("markdown".to_owned()),
                Part::Html => extracted.html = Some("<p>html</p>".to_owned()),
                Part::Links => extracted.links = Some(Vec::new()),
                Part::Data => extracted.data = Some(Default::default()),
                Part::Assets => extracted.assets = Some(Vec::new()),
                Part::Matches => extracted.matches = Some(FoundPassages::One(Vec::new())),
                Part::Fields => extracted.fields = Some(serde_json::json!({})),
                _ => {}
            }
        }
        extracted
    }

    const EXTRACTED: [Part; 9] = [
        Part::Metadata,
        Part::Text,
        Part::Markdown,
        Part::Html,
        Part::Links,
        Part::Data,
        Part::Assets,
        Part::Matches,
        Part::Fields,
    ];

    #[test]
    fn every_extracted_part_is_admitted_alone_and_kept_apart() {
        for part in EXTRACTED {
            let admitted = request(&[part]).admit(filled(&EXTRACTED)).unwrap();
            let present: Vec<Part> = EXTRACTED
                .into_iter()
                .filter(|candidate| match candidate {
                    Part::Metadata => admitted.metadata.is_some(),
                    Part::Text => admitted.text.is_some(),
                    Part::Markdown => admitted.markdown.is_some(),
                    Part::Html => admitted.html.is_some(),
                    Part::Links => admitted.links.is_some(),
                    Part::Data => admitted.data.is_some(),
                    Part::Assets => admitted.assets.is_some(),
                    Part::Matches => admitted.matches.is_some(),
                    Part::Fields => admitted.fields.is_some(),
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(present, [part]);
            assert!(admitted.trail.is_none());
            let mut notes: Vec<&str> = admitted
                .notes
                .iter()
                .map(|note| note.option.as_str())
                .collect();
            notes.sort();
            let mut expected = vec!["page"];
            if part == Part::Text {
                expected.push("select.text");
            }
            if part == Part::Fields {
                expected.push("select.fields.missing");
            }
            expected.sort();
            assert_eq!(notes, expected);
            let expects_fields = part == Part::Fields;
            assert_eq!(
                admitted.evidence,
                SelectionEvidence {
                    has_unfilled_region: false,
                    has_matched_field: expects_fields,
                    has_unfilled_field: expects_fields,
                }
            );
            assert!(admitted.signals.is_some());
        }
    }

    #[test]
    fn a_missing_requested_part_is_an_incomplete_answer_not_a_substitute() {
        for part in EXTRACTED {
            let mut parts = filled(&EXTRACTED);
            match part {
                Part::Metadata => parts.metadata = None,
                Part::Text => parts.text = None,
                Part::Markdown => parts.markdown = None,
                Part::Html => parts.html = None,
                Part::Links => parts.links = None,
                Part::Data => parts.data = None,
                Part::Assets => parts.assets = None,
                Part::Matches => parts.matches = None,
                Part::Fields => parts.fields = None,
                _ => unreachable!(),
            }
            let failure = request(&[part]).admit(parts).unwrap_err();
            assert_eq!(failure.code(), FailureCode::UnsupportedContent);
            assert!(failure.is_final());
            assert_eq!(
                failure.detail(),
                format!(
                    "the document extractor did not give the requested {}",
                    part.as_str()
                )
            );
        }
    }

    #[test]
    fn an_omitted_request_needs_no_document_output() {
        let admitted = request(&[Part::Http, Part::File])
            .admit(filled(&EXTRACTED))
            .unwrap();
        assert!(
            admitted.metadata.is_none() && admitted.text.is_none() && admitted.markdown.is_none()
        );
        assert!(admitted.html.is_none() && admitted.links.is_none() && admitted.data.is_none());
        assert!(
            admitted.assets.is_none() && admitted.matches.is_none() && admitted.fields.is_none()
        );
        assert!(admitted.trail.is_none());
    }

    #[test]
    fn relevant_notes_evidence_and_trail_are_kept_and_others_are_dropped() {
        let mut asking = request(&[Part::Text, Part::Fields]);
        asking.scope = PageScope {
            include: Some("main".to_owned()),
            exclude: None,
        };
        asking.trail = Some(PageTrail::Links);
        let admitted = asking.admit(filled(&[Part::Text, Part::Fields])).unwrap();
        let options: Vec<&str> = admitted.notes.iter().map(|n| n.option.as_str()).collect();
        assert_eq!(
            options,
            [
                "page",
                "select.text",
                "select.fields.missing",
                "scope.include"
            ]
        );
        assert_eq!(
            admitted.evidence,
            SelectionEvidence {
                has_unfilled_region: true,
                has_matched_field: true,
                has_unfilled_field: true,
            }
        );
        assert!(admitted.trail.is_some());
        let mut without_trail = asking;
        without_trail.trail = None;
        let mut parts = filled(&[Part::Text, Part::Fields]);
        parts.trail = Some(Vec::new());
        parts
            .notes
            .push(SelectionNote::new("page", SelectionGap::Gated));
        let admitted = without_trail.admit(parts).unwrap();
        assert!(admitted.trail.is_none());
        assert!(
            admitted
                .notes
                .iter()
                .all(|note| note.gap != SelectionGap::Gated)
        );
    }

    #[test]
    fn empty_values_and_default_metadata_are_complete_answers() {
        let request = request(&[
            Part::Metadata,
            Part::Text,
            Part::Markdown,
            Part::Html,
            Part::Links,
            Part::Data,
            Part::Assets,
            Part::Matches,
            Part::Fields,
        ]);
        let mut parts = ExtractedParts {
            metadata: Some(PageMetadata::default()),
            text: Some(String::new()),
            markdown: Some(String::new()),
            html: Some(String::new()),
            links: Some(Vec::new()),
            data: Some(Default::default()),
            assets: Some(Vec::new()),
            matches: Some(FoundPassages::One(Vec::new())),
            fields: Some(serde_json::Value::Null),
            ..ExtractedParts::default()
        };
        assert!(request.admit(parts.clone()).is_ok());
        parts.notes.push(SelectionNote::new(
            "select.fields.missing",
            SelectionGap::NoMatch,
        ));
        assert!(request.admit(parts).unwrap().notes.len() == 1);
    }

    #[test]
    fn the_default_selection_keeps_metadata_and_markdown() {
        let mut asking = request(&[Part::Text]);
        asking.parts = RequestedParts::default_parts();
        let admitted = asking.admit(filled(&EXTRACTED)).unwrap();
        assert!(admitted.metadata.is_some());
        assert!(admitted.markdown.is_some());
        assert!(admitted.text.is_none());
        assert!(admitted.html.is_none());
        assert!(admitted.links.is_none() && admitted.data.is_none());
        assert!(admitted.assets.is_none() && admitted.matches.is_none());
        assert!(admitted.fields.is_none());
    }

    #[test]
    fn the_links_to_follow_are_required_only_when_they_are_followed() {
        let mut asking = request(&[Part::Text]);
        asking.trail = Some(PageTrail::Links);
        let given = asking.admit(filled(&[Part::Text])).unwrap();
        assert!(given.trail.is_some());
        let mut without = filled(&[Part::Text]);
        without.trail = None;
        let refused = asking.admit(without).unwrap_err();
        assert_eq!(refused.code(), FailureCode::UnsupportedContent);
    }
}
