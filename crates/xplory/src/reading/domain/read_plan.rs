use std::fmt;
use std::str::FromStr;

use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};

use super::page::ExtractedParts;
use super::requested_parts::{Part, RequestedParts};

const MIN_READABLE_TEXT: usize = 200;
const MIN_SHORT_PAGE_TEXT: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReadVia {
    Auto,
    Partial,
    Fetch,
    Browser,
    Program(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadStep {
    Site,
    Partial,
    Fetch,
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadNeeds {
    parts: RequestedParts,
    asked_by: Vec<(Part, &'static str)>,
    page_option: Option<&'static str>,
    body_option: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadWay {
    step: ReadStep,
    by: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserUse {
    Unavailable,
    Available,
    Required,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadPlan(Vec<ReadStep>);

impl ReadVia {
    pub fn program(&self) -> Option<&str> {
        match self {
            Self::Program(name) => Some(name),
            _ => None,
        }
    }
}

impl FromStr for ReadVia {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        match text.trim() {
            "auto" => Ok(Self::Auto),
            "partial" => Ok(Self::Partial),
            "fetch" => Ok(Self::Fetch),
            "browser" => Ok(Self::Browser),
            other => other
                .strip_prefix("program:")
                .filter(|name| !name.is_empty())
                .map(|name| Self::Program(name.to_owned()))
                .ok_or_else(|| {
                    DomainError::validation(
                        "via",
                        "must be auto, partial, fetch, browser or program:<name>",
                    )
                }),
        }
    }
}

impl fmt::Display for ReadVia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => formatter.write_str("auto"),
            Self::Partial => formatter.write_str("partial"),
            Self::Fetch => formatter.write_str("fetch"),
            Self::Browser => formatter.write_str("browser"),
            Self::Program(name) => write!(formatter, "program:{name}"),
        }
    }
}

impl ReadStep {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Site => "site",
            Self::Partial => "partial",
            Self::Fetch => "fetch",
            Self::Browser => "browser",
        }
    }
}

impl ReadNeeds {
    pub fn new(
        parts: RequestedParts,
        page_option: Option<&'static str>,
        body_option: Option<&'static str>,
    ) -> Self {
        Self {
            parts,
            asked_by: Vec::new(),
            page_option,
            body_option,
        }
    }

    pub fn asked_by(self, options: Vec<(Part, &'static str)>) -> Self {
        Self {
            asked_by: options,
            ..self
        }
    }

    pub fn parts(&self) -> &RequestedParts {
        &self.parts
    }

    pub fn needs_a_page(&self) -> bool {
        self.page_option.is_some()
    }

    pub fn is_met_by_a_description(&self) -> bool {
        self.unmet_by(ReadStep::Site).is_none()
    }

    fn unmet_by(&self, step: ReadStep) -> Option<(&'static str, String)> {
        if let Some(option) = self.page_option
            && !step.drives_a_page()
        {
            return Some((
                option,
                format!(
                    "needs a browser, and via is {}; use browser or auto",
                    step.as_str()
                ),
            ));
        }
        if let Some(option) = self.body_option
            && !step.reads_the_body()
        {
            return Some((
                option,
                format!(
                    "needs the whole page, and via is {}; use fetch, browser or auto",
                    step.as_str()
                ),
            ));
        }
        self.parts
            .iter()
            .find(|part| !step.answers(*part))
            .map(|part| {
                let option = self
                    .asked_by
                    .iter()
                    .find(|(asked, _)| *asked == part)
                    .map_or("want", |(_, option)| *option);
                (
                    option,
                    format!(
                        "asks for {}, which via {} cannot answer",
                        part.as_str(),
                        step.as_str()
                    ),
                )
            })
    }
}

impl ReadStep {
    pub const ALL: [Self; 4] = [Self::Site, Self::Partial, Self::Fetch, Self::Browser];

    pub fn answers(&self, part: Part) -> bool {
        match self {
            Self::Site => part == Part::Metadata,
            Self::Partial => matches!(part, Part::Metadata | Part::Http),
            Self::Fetch => !part.needs_browser(),
            Self::Browser => part != Part::File,
        }
    }

    pub fn can_be_forced(&self) -> bool {
        *self != Self::Site
    }

    pub fn drives_a_page(&self) -> bool {
        *self == Self::Browser
    }

    pub fn reads_the_body(&self) -> bool {
        matches!(self, Self::Fetch | Self::Browser)
    }
}

impl ReadWay {
    pub fn by(step: ReadStep, name: Option<&str>) -> Self {
        Self {
            step,
            by: name
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
        }
    }

    pub fn step(&self) -> ReadStep {
        self.step
    }
}

impl From<ReadStep> for ReadWay {
    fn from(step: ReadStep) -> Self {
        Self { step, by: None }
    }
}

impl fmt::Display for ReadWay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.by {
            Some(name) => write!(formatter, "{}:{name}", self.step.as_str()),
            None => formatter.write_str(self.step.as_str()),
        }
    }
}

impl FromStr for ReadWay {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        let (step, name) = match text.split_once(':') {
            Some((step, name)) => (step, Some(name)),
            None => (text, None),
        };
        let step = match step {
            "site" => ReadStep::Site,
            "partial" => ReadStep::Partial,
            "fetch" => ReadStep::Fetch,
            "browser" => ReadStep::Browser,
            _ => {
                return Err(DomainError::validation(
                    "step",
                    "is not a known way to read",
                ));
            }
        };
        Ok(Self::by(step, name))
    }
}

impl BrowserUse {
    pub fn of(address: &WebAddress, can_render: bool) -> Self {
        match (can_render, address.has_route_in_fragment()) {
            (false, _) => Self::Unavailable,
            (true, false) => Self::Available,
            (true, true) => Self::Required,
        }
    }

    fn admits(self, step: ReadStep) -> bool {
        match self {
            Self::Unavailable => step != ReadStep::Browser,
            Self::Available => true,
            Self::Required => step == ReadStep::Browser,
        }
    }
}

impl ReadPlan {
    pub fn new(via: &ReadVia, needs: &ReadNeeds, browser: BrowserUse) -> Result<Self> {
        let forced = |step: ReadStep| match needs.unmet_by(step) {
            Some((field, reason)) => Err(DomainError::validation(field, reason)),
            None => Ok(vec![step]),
        };
        let steps = match via {
            ReadVia::Partial => forced(ReadStep::Partial)?,
            ReadVia::Fetch => forced(ReadStep::Fetch)?,
            ReadVia::Browser => forced(ReadStep::Browser)?,
            ReadVia::Program(_) => Vec::new(),
            ReadVia::Auto => {
                let able: Vec<ReadStep> = [ReadStep::Partial, ReadStep::Fetch, ReadStep::Browser]
                    .into_iter()
                    .filter(|step| needs.unmet_by(*step).is_none())
                    .collect();
                let admitted: Vec<ReadStep> = able
                    .iter()
                    .copied()
                    .filter(|step| browser.admits(*step))
                    .collect();
                match (admitted.is_empty(), browser) {
                    (false, _) => admitted,
                    (true, BrowserUse::Required) if !able.is_empty() => able,
                    (true, _) => forced(ReadStep::Browser)?,
                }
            }
        };
        Ok(Self(steps))
    }

    pub fn only_drives_a_page(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(ReadStep::drives_a_page)
    }

    pub fn steps(&self) -> &[ReadStep] {
        &self.0
    }
}

pub fn is_sufficient(parts: &RequestedParts, extracted: &ExtractedParts) -> bool {
    let signals = extracted.signals;
    if signals.is_plain_text {
        return true;
    }
    let wants_content = extracted.trail.is_some()
        || [
            Part::Text,
            Part::Markdown,
            Part::Matches,
            Part::Links,
            Part::Fields,
        ]
        .into_iter()
        .any(|part| parts.contains(part));
    if signals.script_count > 0 && extracted.is_missing_a_selection() {
        return false;
    }
    if wants_content
        && (signals.asks_for_scripting
            || (signals.script_count > 0
                && (signals.text_length < MIN_SHORT_PAGE_TEXT
                    || (signals.text_length < MIN_READABLE_TEXT && signals.has_empty_container))))
    {
        return false;
    }
    if parts.contains(Part::Metadata)
        && extracted
            .metadata
            .as_ref()
            .is_some_and(|metadata| metadata.title.is_none())
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::{
        MetadataSource, PageMetadata, PageSignals, SelectionGap, SelectionNote, Sourced,
    };

    use super::*;

    fn parts(list: &[Part]) -> RequestedParts {
        RequestedParts::new(list.iter().copied()).unwrap()
    }

    fn wanting(list: &[Part]) -> ReadNeeds {
        ReadNeeds::new(parts(list), None, None)
    }

    #[test]
    fn auto_starts_at_the_cheapest_step_that_can_answer() {
        let metadata = ReadPlan::new(
            &ReadVia::Auto,
            &wanting(&[Part::Metadata]),
            BrowserUse::Available,
        )
        .unwrap();
        assert_eq!(
            metadata.steps(),
            [ReadStep::Partial, ReadStep::Fetch, ReadStep::Browser]
        );
        let text = ReadPlan::new(
            &ReadVia::Auto,
            &wanting(&[Part::Text]),
            BrowserUse::Available,
        )
        .unwrap();
        assert_eq!(text.steps(), [ReadStep::Fetch, ReadStep::Browser]);
        let screenshot = ReadPlan::new(
            &ReadVia::Auto,
            &wanting(&[Part::Screenshot]),
            BrowserUse::Available,
        )
        .unwrap();
        assert_eq!(screenshot.steps(), [ReadStep::Browser]);
    }

    #[test]
    fn auto_never_plans_the_browser_when_nothing_can_render() {
        let plan = ReadPlan::new(
            &ReadVia::Auto,
            &wanting(&[Part::Text]),
            BrowserUse::Unavailable,
        )
        .unwrap();
        assert_eq!(plan.steps(), [ReadStep::Fetch]);
    }

    #[test]
    fn auto_goes_straight_to_the_browser_for_a_route_only_scripts_can_see() {
        let use_for =
            |text: &str, can_render| BrowserUse::of(&WebAddress::new(text).unwrap(), can_render);
        let route = "https://example.com/#/products/123";
        assert_eq!(use_for(route, false), BrowserUse::Unavailable);
        assert_eq!(
            use_for("https://example.com/#top", true),
            BrowserUse::Available
        );
        let steps = |via| {
            ReadPlan::new(&via, &wanting(&[Part::Text]), use_for(route, true))
                .unwrap()
                .steps()
                .to_vec()
        };
        assert_eq!(steps(ReadVia::Auto), [ReadStep::Browser]);
        assert_eq!(steps(ReadVia::Fetch), [ReadStep::Fetch]);
        let file = ReadPlan::new(
            &ReadVia::Auto,
            &wanting(&[Part::File]),
            use_for(route, true),
        );
        assert_eq!(file.unwrap().steps(), [ReadStep::Fetch]);
    }

    #[test]
    fn auto_goes_straight_to_the_browser_when_a_page_is_needed() {
        for browser in [BrowserUse::Available, BrowserUse::Unavailable] {
            let needs = ReadNeeds::new(
                parts(&[Part::Metadata, Part::Text]),
                Some("page.actions"),
                None,
            );
            let plan = ReadPlan::new(&ReadVia::Auto, &needs, browser).unwrap();
            assert_eq!(plan.steps(), [ReadStep::Browser], "{browser:?}");
        }
    }

    #[test]
    fn auto_skips_the_head_when_content_is_selected() {
        let needs = ReadNeeds::new(parts(&[Part::Metadata]), None, Some("select.include"));
        let plan = ReadPlan::new(&ReadVia::Auto, &needs, BrowserUse::Available).unwrap();
        assert_eq!(plan.steps(), [ReadStep::Fetch, ReadStep::Browser]);
        assert!(!needs.is_met_by_a_description());
        assert!(wanting(&[Part::Metadata]).is_met_by_a_description());
        assert!(!wanting(&[Part::Metadata, Part::Text]).is_met_by_a_description());
    }

    #[test]
    fn an_explicit_step_that_cannot_answer_is_refused_naming_the_field() {
        let field = |via: ReadVia, needs: ReadNeeds| match ReadPlan::new(
            &via,
            &needs,
            BrowserUse::Available,
        ) {
            Err(DomainError::Validation { field, .. }) => Some(field),
            _ => None,
        };
        assert_eq!(
            field(ReadVia::Partial, wanting(&[Part::Text])).as_deref(),
            Some("want")
        );
        assert_eq!(
            field(ReadVia::Fetch, wanting(&[Part::Screenshot])).as_deref(),
            Some("want")
        );
        let with_page = ReadNeeds::new(parts(&[Part::Text]), Some("page.wait_for"), None);
        assert_eq!(
            field(ReadVia::Fetch, with_page.clone()).as_deref(),
            Some("page.wait_for")
        );
        assert_eq!(
            field(ReadVia::Partial, with_page).as_deref(),
            Some("page.wait_for")
        );
        let named =
            wanting(&[Part::Screenshot]).asked_by(vec![(Part::Screenshot, "page.full_page")]);
        assert_eq!(
            field(ReadVia::Fetch, named).as_deref(),
            Some("page.full_page")
        );
        let selecting = ReadNeeds::new(parts(&[Part::Metadata]), None, Some("select.include"));
        assert_eq!(
            field(ReadVia::Partial, selecting).as_deref(),
            Some("select.include")
        );
        assert_eq!(
            ReadPlan::new(
                &ReadVia::Browser,
                &wanting(&[Part::Text]),
                BrowserUse::Unavailable
            )
            .unwrap()
            .steps(),
            [ReadStep::Browser]
        );
    }

    #[test]
    fn every_part_has_a_way_and_only_the_file_is_beyond_the_browser() {
        for part in super::super::requested_parts::ALL_PARTS {
            assert_eq!(ReadStep::Browser.answers(part), part != Part::File);
            assert_eq!(
                ReadStep::Fetch.answers(part),
                !matches!(
                    part,
                    Part::Screenshot | Part::Network | Part::Captured | Part::Accessibility
                )
            );
        }
        let both = wanting(&[Part::File, Part::Screenshot]);
        assert!(ReadPlan::new(&ReadVia::Auto, &both, BrowserUse::Available).is_err());
        assert!(ReadStep::Site.answers(Part::Metadata));
        assert!(!ReadStep::Site.answers(Part::Http));
        assert!(ReadStep::Partial.answers(Part::Http));
    }

    #[test]
    fn via_parses_and_prints_the_same_text() {
        for text in ["auto", "partial", "fetch", "browser", "program:prices"] {
            assert_eq!(text.parse::<ReadVia>().unwrap().to_string(), text);
        }
        assert!("program:".parse::<ReadVia>().is_err());
        assert!("magic".parse::<ReadVia>().is_err());
    }

    #[test]
    fn a_page_that_asks_for_scripting_is_not_enough_for_content() {
        let shell = ExtractedParts {
            signals: PageSignals {
                text_length: 20,
                script_count: 3,
                ..PageSignals::default()
            },
            ..ExtractedParts::default()
        };
        assert!(!is_sufficient(&parts(&[Part::Markdown]), &shell));
        let article = ExtractedParts {
            signals: PageSignals {
                text_length: 5000,
                script_count: 3,
                ..PageSignals::default()
            },
            ..ExtractedParts::default()
        };
        assert!(is_sufficient(&parts(&[Part::Markdown]), &article));
    }

    #[test]
    fn a_document_that_is_not_a_page_never_needs_a_browser() {
        let file = ExtractedParts {
            metadata: Some(PageMetadata::default()),
            signals: PageSignals {
                is_plain_text: true,
                ..PageSignals::default()
            },
            ..ExtractedParts::default()
        };
        assert!(is_sufficient(&parts(&[Part::Metadata, Part::Text]), &file));
    }

    #[test]
    fn a_short_page_is_enough_unless_a_script_still_has_to_fill_it() {
        let short = |has_empty_container| ExtractedParts {
            signals: PageSignals {
                text_length: 150,
                script_count: 1,
                has_empty_container,
                ..PageSignals::default()
            },
            ..ExtractedParts::default()
        };
        assert!(is_sufficient(&parts(&[Part::Markdown]), &short(false)));
        assert!(!is_sufficient(&parts(&[Part::Markdown]), &short(true)));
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
            signals: PageSignals {
                text_length: 5000,
                script_count,
                ..PageSignals::default()
            },
            ..ExtractedParts::default()
        };
        let fields = RequestedParts::only(Part::Fields);
        assert!(!is_sufficient(&fields, &page(1, &["name", "price"])));
        assert!(!is_sufficient(&fields, &page(1, &["price"])));
        assert!(!is_sufficient(&fields, &page(1, &["offers.price"])));
        assert!(is_sufficient(&fields, &page(1, &[])));
        assert!(is_sufficient(&fields, &page(0, &["name", "price"])));
    }

    #[test]
    fn metadata_without_a_title_is_not_enough() {
        let untitled = ExtractedParts {
            metadata: Some(PageMetadata::default()),
            ..ExtractedParts::default()
        };
        assert!(!is_sufficient(&parts(&[Part::Metadata]), &untitled));
        let titled = ExtractedParts {
            metadata: Some(PageMetadata {
                title: Some(Sourced::new("A title".to_owned(), MetadataSource::Html)),
                ..PageMetadata::default()
            }),
            ..ExtractedParts::default()
        };
        assert!(is_sufficient(&parts(&[Part::Metadata]), &titled));
    }
}
