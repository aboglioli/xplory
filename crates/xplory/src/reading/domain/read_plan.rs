use std::fmt;
use std::str::FromStr;

use xplory_address::WebAddress;

use crate::access::contract::Cost;
use crate::kernel::{DomainError, Result};

use super::document_fetcher::Reuse;
use super::page::{ExtractedParts, PageMetadata};
use super::read_heuristic::{Opinion, ReadHeuristic, ReadVerdict, Reading};
use super::requested_parts::{Part, RequestedParts};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortfall {
    Selection,
    Text,
    Title,
    Parts,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadPlan {
    steps: Vec<ReadStep>,
    render: RenderPolicy,
    can_render: bool,
    chosen_by: Option<&'static str>,
    needs: ReadNeeds,
}

#[derive(Debug, Clone, Copy)]
pub struct ReadSources {
    pub has_browser: bool,
    pub can_render: bool,
    pub has_site_resolver: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptionRole {
    Answer,
    Fallback,
    Enrichment,
}

impl DescriptionRole {
    pub fn reuse(self) -> Option<Reuse> {
        match self {
            Self::Answer => Some(Reuse::Anyone),
            Self::Fallback => Some(Reuse::Nobody),
            Self::Enrichment => None,
        }
    }

    pub fn shortfall(self, metadata: &PageMetadata) -> Option<Shortfall> {
        match self {
            Self::Answer => metadata.title.is_none().then_some(Shortfall::Title),
            Self::Fallback | Self::Enrichment => Some(Shortfall::Parts),
        }
    }

    pub fn combined(self, described: PageMetadata, read: PageMetadata) -> PageMetadata {
        match self {
            Self::Answer | Self::Fallback => described.filled_from(read),
            Self::Enrichment => read.filled_from(described),
        }
    }
}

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

impl Shortfall {
    pub const ALL: [Self; 4] = [Self::Selection, Self::Text, Self::Title, Self::Parts];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Selection => "missing_selection",
            Self::Text => "missing_text",
            Self::Title => "missing_title",
            Self::Parts => "missing_parts",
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

    pub fn beyond_a_description(&self) -> impl Iterator<Item = Part> + '_ {
        self.parts
            .iter()
            .filter(|part| !ReadStep::Site.answers(*part))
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
            (RenderPolicy::Never, Some(option)) => DomainError::contradiction(
                option,
                "page.render",
                "needs a browser, and page.render is false",
            ),
            (_, option) => {
                let option = option.unwrap_or_else(|| "page.render".to_owned());
                let message = format!(
                    "is the answer of the site as it was sent, which a browser does not keep; leave out {option}"
                );
                DomainError::contradiction("select.file", option, message)
            }
        }
    }
}

impl ReadStep {
    pub const ALL: [Self; 4] = [Self::Site, Self::Partial, Self::Fetch, Self::Browser];

    pub fn answers(&self, part: Part) -> bool {
        part.is_answered_by(*self)
    }

    pub fn page_steps() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(Self::asks_the_page)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedCost {
    pub least: Cost,
    pub most: Cost,
}

impl ReadPlan {
    pub fn for_request(
        address: &WebAddress,
        needs: &ReadNeeds,
        asked: RenderPolicy,
        heuristic: &dyn ReadHeuristic,
        sources: ReadSources,
    ) -> Result<Self> {
        let can_render = sources.has_browser && sources.can_render;
        let preferred = (asked == RenderPolicy::Automatic)
            .then(|| heuristic.preferred_render(address))
            .flatten()
            .filter(|opinion| opinion.value != RenderPolicy::Required || can_render)
            .and_then(|opinion| {
                let plan = Self::new(opinion.value, needs, can_render).ok()?;
                Some(Self {
                    chosen_by: opinion.identifier(),
                    ..plan
                })
            });
        let mut plan = match preferred {
            Some(plan) => plan,
            None => Self::new(asked, needs, can_render)?,
        };
        if sources.has_site_resolver && needs.parts.contains(Part::Metadata) {
            plan.steps.insert(0, ReadStep::Site);
        }
        Ok(plan)
    }

    fn new(render: RenderPolicy, needs: &ReadNeeds, can_render: bool) -> Result<Self> {
        let able: Vec<ReadStep> = ReadStep::page_steps()
            .filter(|step| render.admits(*step) && needs.are_met_by(*step))
            .collect();
        if able.is_empty() {
            return Err(needs.refusal(render));
        }
        let possible: Vec<ReadStep> = able
            .iter()
            .copied()
            .filter(|step| can_render || !step.drives_a_page())
            .collect();
        Ok(Self {
            steps: if possible.is_empty() { able } else { possible },
            render,
            can_render,
            chosen_by: None,
            needs: needs.clone(),
        })
    }

    pub fn only_drives_a_page(&self) -> bool {
        self.steps
            .iter()
            .filter(|step| step.asks_the_page())
            .all(ReadStep::drives_a_page)
    }

    pub fn cost(&self, cost_of: impl Fn(ReadStep) -> Cost, limit: Option<Cost>) -> PlannedCost {
        let costs = || self.steps.iter().copied().map(&cost_of);
        let every_way = costs().fold(Cost::FREE, |total, cost| total + cost);
        PlannedCost {
            least: costs().min().unwrap_or(Cost::FREE),
            most: limit.map_or(every_way, |limit| every_way.min(limit)),
        }
    }

    pub fn steps(&self) -> &[ReadStep] {
        &self.steps
    }

    pub fn can_render(&self) -> bool {
        self.can_render
    }

    pub fn render(&self) -> RenderPolicy {
        self.render
    }

    pub fn chosen_by(&self) -> Option<&'static str> {
        self.chosen_by
    }

    pub fn needs(&self) -> &ReadNeeds {
        &self.needs
    }

    pub fn description_role(&self) -> DescriptionRole {
        if self.only_drives_a_page() {
            return DescriptionRole::Enrichment;
        }
        if self.needs.is_met_by_a_description() {
            return DescriptionRole::Answer;
        }
        DescriptionRole::Fallback
    }

    pub fn page_to_reserve(&self) -> Option<ReadStep> {
        if self.description_role() == DescriptionRole::Answer {
            return None;
        }
        self.steps.iter().copied().find(ReadStep::asks_the_page)
    }

    pub fn reuse_of(&self, step: ReadStep, shortfall: Option<Shortfall>, allowed: Reuse) -> Reuse {
        if shortfall.is_some() && self.steps.last() != Some(&step) {
            return Reuse::Nobody;
        }
        allowed
    }

    pub fn verdict(
        &self,
        step: ReadStep,
        address: &WebAddress,
        extracted: &ExtractedParts,
        heuristic: &dyn ReadHeuristic,
    ) -> Option<Opinion<ReadVerdict>> {
        let signals = extracted.signals.as_ref()?;
        if step.drives_a_page() || signals.is_plain_text {
            return None;
        }
        heuristic.verdict(&Reading {
            address,
            step,
            parts: &self.needs.parts,
            signals,
            extracted,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::{PageSignals, SignalReadHeuristic, SiteRule, SiteRules};

    use super::*;

    fn parts(list: &[Part]) -> RequestedParts {
        RequestedParts::new(list.iter().copied()).unwrap()
    }

    fn wanting(list: &[Part]) -> ReadNeeds {
        ReadNeeds::new(parts(list), None, None)
    }

    fn steps(render: RenderPolicy, needs: &ReadNeeds, can_render: bool) -> Vec<ReadStep> {
        ReadPlan::new(render, needs, can_render)
            .unwrap()
            .steps()
            .to_vec()
    }

    #[test]
    fn an_unmet_need_prevents_reuse_only_when_the_plan_can_do_better() {
        let needs = wanting(&[Part::Text]);
        let automatic = ReadPlan::new(RenderPolicy::Automatic, &needs, true).unwrap();
        let direct = ReadPlan::new(RenderPolicy::Never, &needs, true).unwrap();
        for allowed in [Reuse::Anyone, Reuse::SameCaller, Reuse::Nobody] {
            let short = Some(Shortfall::Text);
            assert_eq!(
                automatic.reuse_of(ReadStep::Fetch, short, allowed),
                Reuse::Nobody
            );
            assert_eq!(automatic.reuse_of(ReadStep::Fetch, None, allowed), allowed);
            assert_eq!(direct.reuse_of(ReadStep::Fetch, short, allowed), allowed);
        }
    }

    #[test]
    fn a_plan_costs_at_least_its_cheapest_way_and_at_most_every_way_or_the_limit() {
        let plan = ReadPlan::new(RenderPolicy::Automatic, &wanting(&[Part::Text]), true).unwrap();
        let cost_of = |step| match step {
            ReadStep::Browser => Cost::new(5),
            _ => Cost::new(1),
        };
        for (limit, most) in [(None, 6), (Some(4), 4), (Some(50), 6)] {
            let cost = plan.cost(cost_of, limit.map(Cost::new));
            assert_eq!((cost.least, cost.most), (Cost::new(1), Cost::new(most)));
        }
    }

    #[test]
    fn a_read_starts_at_the_cheapest_step_that_can_answer() {
        let planned = |list: &[Part]| steps(RenderPolicy::Automatic, &wanting(list), true);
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
        let planned = |list: &[Part]| steps(RenderPolicy::Automatic, &wanting(list), false);
        assert_eq!(planned(&[Part::Text]), [ReadStep::Fetch]);
        assert_eq!(planned(&[Part::Screenshot]), [ReadStep::Browser]);
    }

    #[test]
    fn a_route_only_scripts_can_see_goes_straight_to_the_browser() {
        let route = "https://example.com/#/products/123";
        let planned = |text: &str, part, asked, can_render| {
            ReadPlan::for_request(
                &WebAddress::new(text).unwrap(),
                &wanting(&[part]),
                asked,
                &SignalReadHeuristic,
                ReadSources {
                    has_browser: true,
                    can_render,
                    has_site_resolver: false,
                },
            )
            .unwrap()
            .steps()
            .to_vec()
        };
        let automatic = RenderPolicy::Automatic;
        assert_eq!(
            planned(route, Part::Text, automatic, true),
            [ReadStep::Browser]
        );
        assert_eq!(
            planned(route, Part::Text, automatic, false),
            [ReadStep::Fetch]
        );
        assert_eq!(
            planned("https://example.com/#top", Part::Text, automatic, true),
            [ReadStep::Fetch, ReadStep::Browser]
        );
        assert_eq!(
            planned(route, Part::Text, RenderPolicy::Never, true),
            [ReadStep::Fetch]
        );
        assert_eq!(
            planned(route, Part::File, automatic, true),
            [ReadStep::Fetch]
        );
    }

    #[test]
    fn an_opinion_never_sends_a_document_that_is_not_a_page_to_the_browser() {
        struct NeverEnough;

        impl ReadHeuristic for NeverEnough {
            fn verdict(&self, _reading: &Reading<'_>) -> Option<Opinion<ReadVerdict>> {
                Some(Opinion::new(
                    "never_enough",
                    ReadVerdict::Short(Shortfall::Text),
                ))
            }
        }

        let address = WebAddress::new("https://example.com/").unwrap();
        let plan = ReadPlan::new(RenderPolicy::Automatic, &wanting(&[Part::Text]), true).unwrap();
        let read = |step, is_plain_text| {
            let extracted = ExtractedParts {
                signals: Some(PageSignals {
                    is_plain_text,
                    ..PageSignals::default()
                }),
                ..ExtractedParts::default()
            };
            plan.verdict(step, &address, &extracted, &NeverEnough)
                .and_then(|opinion| opinion.value.shortfall())
        };
        assert_eq!(read(ReadStep::Fetch, false), Some(Shortfall::Text));
        assert_eq!(read(ReadStep::Fetch, true), None);
        assert_eq!(read(ReadStep::Browser, false), None);
    }

    #[test]
    fn a_page_to_drive_needs_the_browser_and_selected_content_the_whole_page() {
        for can_render in [true, false] {
            let needs = ReadNeeds::new(parts(&[Part::Metadata]), Some("page.actions"), None);
            assert_eq!(
                steps(RenderPolicy::Automatic, &needs, can_render),
                [ReadStep::Browser],
                "{can_render}"
            );
        }
        let needs = ReadNeeds::new(parts(&[Part::Metadata]), None, Some("scope"));
        assert_eq!(
            steps(RenderPolicy::Automatic, &needs, true),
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
            steps(RenderPolicy::Required, &metadata, false),
            [ReadStep::Browser]
        );
        assert_eq!(
            steps(RenderPolicy::Never, &metadata, true),
            [ReadStep::Partial, ReadStep::Fetch]
        );
    }

    #[test]
    fn what_cannot_be_answered_is_refused_naming_the_option() {
        let refused = |render, needs: ReadNeeds| match ReadPlan::new(render, &needs, true) {
            Err(DomainError::Validation { field, message, .. }) => (field, message),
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
    fn every_combination_of_parts_has_a_way_or_an_exact_refusal() {
        for mask in 1_u32..1 << Part::ALL.len() {
            let chosen: Vec<Part> = Part::ALL
                .into_iter()
                .enumerate()
                .filter(|(index, _)| mask & (1 << index) != 0)
                .map(|(_, part)| part)
                .collect();
            let wants_file = chosen.contains(&Part::File);
            let is_live = [Part::Screenshot, Part::Network, Part::Accessibility]
                .iter()
                .any(|part| chosen.contains(part));
            let is_brief = chosen
                .iter()
                .all(|part| matches!(part, Part::Metadata | Part::Http));
            for render in [
                RenderPolicy::Automatic,
                RenderPolicy::Required,
                RenderPolicy::Never,
            ] {
                let expected = match render {
                    RenderPolicy::Automatic if wants_file && is_live => None,
                    RenderPolicy::Automatic if wants_file => Some(vec![ReadStep::Fetch]),
                    RenderPolicy::Automatic if is_live => Some(vec![ReadStep::Browser]),
                    RenderPolicy::Automatic if is_brief => {
                        Some(vec![ReadStep::Partial, ReadStep::Fetch, ReadStep::Browser])
                    }
                    RenderPolicy::Automatic => Some(vec![ReadStep::Fetch, ReadStep::Browser]),
                    RenderPolicy::Required if wants_file => None,
                    RenderPolicy::Required => Some(vec![ReadStep::Browser]),
                    RenderPolicy::Never if is_live => None,
                    RenderPolicy::Never if is_brief => {
                        Some(vec![ReadStep::Partial, ReadStep::Fetch])
                    }
                    RenderPolicy::Never => Some(vec![ReadStep::Fetch]),
                };
                let without = expected.clone().map(|steps| match steps.as_slice() {
                    [ReadStep::Browser] => steps,
                    _ => steps
                        .into_iter()
                        .filter(|step| *step != ReadStep::Browser)
                        .collect(),
                });
                let planned = ReadPlan::new(render, &wanting(&chosen), false);
                assert_eq!(
                    planned.ok().map(|plan| plan.steps().to_vec()),
                    without,
                    "without a browser: {chosen:?} {render:?}"
                );
                let planned = ReadPlan::new(render, &wanting(&chosen), true);
                match (planned, expected) {
                    (Ok(plan), Some(steps)) => {
                        assert_eq!(plan.steps(), steps, "{chosen:?} {render:?}");
                    }
                    (
                        Err(DomainError::Validation {
                            field,
                            conflicts_with: Some(other),
                            ..
                        }),
                        None,
                    ) => {
                        assert!(field.starts_with("select."), "{chosen:?} {render:?}");
                        assert_ne!(field, other, "{chosen:?} {render:?}");
                    }
                    (planned, _) => panic!("{chosen:?} {render:?}: {planned:?}"),
                }
            }
        }
    }

    #[test]
    fn a_description_is_settled_for_only_when_no_browser_was_needed() {
        let ordinary = wanting(&[Part::Metadata, Part::Markdown]);
        let role = |needs: &ReadNeeds, render| {
            ReadPlan::new(render, needs, true)
                .unwrap()
                .description_role()
        };
        assert_eq!(
            role(&ordinary, RenderPolicy::Automatic),
            DescriptionRole::Fallback
        );
        assert_eq!(
            role(&ordinary, RenderPolicy::Never),
            DescriptionRole::Fallback
        );
        assert_eq!(
            role(&ordinary, RenderPolicy::Required),
            DescriptionRole::Enrichment
        );
        assert_eq!(
            ordinary.beyond_a_description().collect::<Vec<_>>(),
            [Part::Markdown]
        );
        let live = wanting(&[Part::Metadata, Part::Screenshot]);
        assert_eq!(
            role(&live, RenderPolicy::Automatic),
            DescriptionRole::Enrichment
        );
        let waiting = ReadNeeds::new(parts(&[Part::Metadata]), Some("page.wait_for"), None);
        assert_eq!(
            role(&waiting, RenderPolicy::Automatic),
            DescriptionRole::Enrichment
        );
    }

    #[test]
    fn the_same_plan_orders_the_sources_and_reserves_the_first_needed_page() {
        let address = WebAddress::new("https://example.com/").unwrap();
        let mut site = SiteRule::new("example.com").unwrap();
        site.render = RenderPolicy::Required;
        let sites = SiteRules::new(vec![site]);
        let sources = ReadSources {
            has_browser: true,
            can_render: true,
            has_site_resolver: true,
        };
        let plan = |parts: &[Part], render, sources| {
            ReadPlan::for_request(&address, &wanting(parts), render, &sites, sources).unwrap()
        };
        let metadata = &[Part::Metadata];
        let forced = plan(metadata, RenderPolicy::Automatic, sources);
        assert_eq!(forced.steps(), &[ReadStep::Site, ReadStep::Browser]);
        assert_eq!(forced.description_role(), DescriptionRole::Enrichment);
        assert_eq!(forced.page_to_reserve(), Some(ReadStep::Browser));
        for direct in [
            plan(metadata, RenderPolicy::Never, sources),
            plan(
                metadata,
                RenderPolicy::Automatic,
                ReadSources {
                    can_render: false,
                    ..sources
                },
            ),
            plan(
                metadata,
                RenderPolicy::Automatic,
                ReadSources {
                    has_browser: false,
                    ..sources
                },
            ),
        ] {
            assert_eq!(
                direct.steps(),
                &[ReadStep::Site, ReadStep::Partial, ReadStep::Fetch]
            );
            assert_eq!(direct.description_role(), DescriptionRole::Answer);
            assert_eq!(direct.page_to_reserve(), None);
        }
        let asked_by_the_caller = plan(
            metadata,
            RenderPolicy::Required,
            ReadSources {
                has_browser: false,
                ..sources
            },
        );
        assert_eq!(
            asked_by_the_caller.steps(),
            &[ReadStep::Site, ReadStep::Browser]
        );
        let fallback = plan(
            &[Part::Metadata, Part::File],
            RenderPolicy::Automatic,
            sources,
        );
        assert_eq!(fallback.steps(), &[ReadStep::Site, ReadStep::Fetch]);
        assert_eq!(fallback.page_to_reserve(), Some(ReadStep::Fetch));
        assert_eq!(fallback.description_role(), DescriptionRole::Fallback);
        assert_eq!(
            plan(
                metadata,
                RenderPolicy::Automatic,
                ReadSources {
                    has_site_resolver: false,
                    ..sources
                }
            )
            .steps(),
            &[ReadStep::Browser]
        );
        assert_eq!(
            plan(&[Part::Text], RenderPolicy::Automatic, sources).steps(),
            &[ReadStep::Browser]
        );
    }
}
