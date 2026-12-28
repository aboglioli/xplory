use std::fmt;
use std::str::FromStr;

use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};

use super::page::ExtractedParts;
use super::requested_parts::{Part, RequestedParts};

const MIN_READABLE_TEXT: usize = 200;
const MIN_SHORT_PAGE_TEXT: usize = 80;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RenderPolicy {
    #[default]
    Automatic,
    Required,
    Never,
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

impl RenderPolicy {
    pub fn asked(should_render: Option<bool>) -> Self {
        match should_render {
            None => Self::Automatic,
            Some(true) => Self::Required,
            Some(false) => Self::Never,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Required => "required",
            Self::Never => "never",
        }
    }

    fn admits(self, step: ReadStep) -> bool {
        match self {
            Self::Automatic => true,
            Self::Required => step.drives_a_page(),
            Self::Never => !step.drives_a_page(),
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
            page_option,
            body_option,
        }
    }

    pub fn needs_a_page(&self) -> bool {
        self.page_option.is_some()
    }

    pub fn is_met_by_a_description(&self) -> bool {
        self.are_met_by(ReadStep::Site)
    }

    fn are_met_by(&self, step: ReadStep) -> bool {
        (self.page_option.is_none() || step.drives_a_page())
            && (self.body_option.is_none() || step.reads_the_body())
            && self.parts.iter().all(|part| step.answers(part))
    }

    fn browser_option(&self) -> Option<String> {
        self.page_option.map(str::to_owned).or_else(|| {
            self.parts
                .iter()
                .find(Part::needs_browser)
                .map(|part| format!("select.{}", part.as_str()))
        })
    }

    fn refusal(&self, render: RenderPolicy) -> DomainError {
        let browser_option = self.browser_option();
        match (render, browser_option) {
            (RenderPolicy::Never, Some(option)) => {
                DomainError::validation(option, "needs a browser, and page.render is false")
            }
            (_, option) => DomainError::validation(
                "select.file",
                format!(
                    "is the answer of the site as it was sent, which a browser does not keep; leave out {}",
                    option.as_deref().unwrap_or("page.render")
                ),
            ),
        }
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

    pub fn asks_the_page(&self) -> bool {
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
    pub fn new(render: RenderPolicy, needs: &ReadNeeds, browser: BrowserUse) -> Result<Self> {
        let able: Vec<ReadStep> = [ReadStep::Partial, ReadStep::Fetch, ReadStep::Browser]
            .into_iter()
            .filter(|step| render.admits(*step) && needs.are_met_by(*step))
            .collect();
        if able.is_empty() {
            return Err(needs.refusal(render));
        }
        let admitted: Vec<ReadStep> = able
            .iter()
            .copied()
            .filter(|step| browser.admits(*step))
            .collect();
        Ok(Self(if admitted.is_empty() { able } else { admitted }))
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

    fn steps(render: RenderPolicy, needs: &ReadNeeds, browser: BrowserUse) -> Vec<ReadStep> {
        ReadPlan::new(render, needs, browser)
            .unwrap()
            .steps()
            .to_vec()
    }

    #[test]
    fn a_read_starts_at_the_cheapest_step_that_can_answer() {
        let planned = |list: &[Part]| {
            steps(
                RenderPolicy::Automatic,
                &wanting(list),
                BrowserUse::Available,
            )
        };
        assert_eq!(
            planned(&[Part::Metadata]),
            [ReadStep::Partial, ReadStep::Fetch, ReadStep::Browser]
        );
        assert_eq!(planned(&[Part::Text]), [ReadStep::Fetch, ReadStep::Browser]);
        assert_eq!(planned(&[Part::Screenshot]), [ReadStep::Browser]);
        assert_eq!(planned(&[Part::File]), [ReadStep::Fetch]);
    }

    #[test]
    fn a_browser_is_not_planned_when_nothing_can_render_unless_only_it_can_answer() {
        let planned = |list: &[Part]| {
            steps(
                RenderPolicy::Automatic,
                &wanting(list),
                BrowserUse::Unavailable,
            )
        };
        assert_eq!(planned(&[Part::Text]), [ReadStep::Fetch]);
        assert_eq!(planned(&[Part::Screenshot]), [ReadStep::Browser]);
    }

    #[test]
    fn a_route_only_scripts_can_see_goes_straight_to_the_browser() {
        let use_for =
            |text: &str, can_render| BrowserUse::of(&WebAddress::new(text).unwrap(), can_render);
        let route = "https://example.com/#/products/123";
        assert_eq!(use_for(route, false), BrowserUse::Unavailable);
        assert_eq!(
            use_for("https://example.com/#top", true),
            BrowserUse::Available
        );
        let text = wanting(&[Part::Text]);
        let browser = use_for(route, true);
        assert_eq!(
            steps(RenderPolicy::Automatic, &text, browser),
            [ReadStep::Browser]
        );
        assert_eq!(
            steps(RenderPolicy::Never, &text, browser),
            [ReadStep::Fetch]
        );
        assert_eq!(
            steps(RenderPolicy::Automatic, &wanting(&[Part::File]), browser),
            [ReadStep::Fetch]
        );
    }

    #[test]
    fn a_page_to_drive_needs_the_browser_and_selected_content_the_whole_page() {
        for browser in [BrowserUse::Available, BrowserUse::Unavailable] {
            let needs = ReadNeeds::new(parts(&[Part::Metadata]), Some("page.actions"), None);
            assert_eq!(
                steps(RenderPolicy::Automatic, &needs, browser),
                [ReadStep::Browser],
                "{browser:?}"
            );
        }
        let needs = ReadNeeds::new(parts(&[Part::Metadata]), None, Some("scope"));
        assert_eq!(
            steps(RenderPolicy::Automatic, &needs, BrowserUse::Available),
            [ReadStep::Fetch, ReadStep::Browser]
        );
        assert!(!needs.is_met_by_a_description());
        assert!(wanting(&[Part::Metadata]).is_met_by_a_description());
        assert!(!wanting(&[Part::Metadata, Part::Text]).is_met_by_a_description());
    }

    #[test]
    fn a_browser_can_be_required_or_refused() {
        let metadata = wanting(&[Part::Metadata]);
        assert_eq!(
            steps(RenderPolicy::Required, &metadata, BrowserUse::Unavailable),
            [ReadStep::Browser]
        );
        assert_eq!(
            steps(RenderPolicy::Never, &metadata, BrowserUse::Available),
            [ReadStep::Partial, ReadStep::Fetch]
        );
    }

    #[test]
    fn what_cannot_be_answered_is_refused_naming_the_option() {
        let refused =
            |render, needs: ReadNeeds| match ReadPlan::new(render, &needs, BrowserUse::Available) {
                Err(DomainError::Validation { field, message }) => (field, message),
                other => panic!("{other:?}"),
            };
        let waiting = ReadNeeds::new(parts(&[Part::Text]), Some("page.wait_for"), None);
        assert_eq!(refused(RenderPolicy::Never, waiting).0, "page.wait_for");
        assert_eq!(
            refused(RenderPolicy::Never, wanting(&[Part::Screenshot])).0,
            "select.screenshot"
        );
        let (field, message) = refused(RenderPolicy::Required, wanting(&[Part::File]));
        assert_eq!(field, "select.file");
        assert!(message.contains("page.render"), "{message}");
        let both = wanting(&[Part::File, Part::Screenshot]);
        let (field, message) = refused(RenderPolicy::Automatic, both);
        assert_eq!(field, "select.file");
        assert!(message.contains("select.screenshot"), "{message}");
    }

    #[test]
    fn every_part_has_a_way_and_only_the_file_is_beyond_the_browser() {
        for part in Part::ALL {
            assert_eq!(ReadStep::Browser.answers(part), part != Part::File);
            assert_eq!(ReadStep::Fetch.answers(part), !part.needs_browser());
        }
        assert!(ReadStep::Site.answers(Part::Metadata));
        assert!(!ReadStep::Site.answers(Part::Http));
        assert!(ReadStep::Partial.answers(Part::Http));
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
