use std::sync::Arc;

use xplory_address::WebAddress;

use super::page::{ExtractedParts, PageSignals};
use super::read_plan::{ReadStep, RenderPolicy, Shortfall};
use super::requested_parts::RequestedParts;

pub trait ReadHeuristic: Send + Sync {
    fn preferred_render(&self, _address: &WebAddress) -> Option<Opinion<RenderPolicy>> {
        None
    }

    fn verdict(&self, _reading: &Reading<'_>) -> Option<Opinion<ReadVerdict>> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opinion<T> {
    pub by: &'static str,
    pub value: T,
}

#[derive(Debug, Clone, Copy)]
pub struct Reading<'a> {
    pub address: &'a WebAddress,
    pub step: ReadStep,
    pub parts: &'a RequestedParts,
    pub signals: &'a PageSignals,
    pub extracted: &'a ExtractedParts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadVerdict {
    Enough,
    Short(Shortfall),
}

pub struct FirstOpinionReadHeuristic(Vec<Arc<dyn ReadHeuristic>>);

impl<T> Opinion<T> {
    pub fn new(by: &'static str, value: T) -> Self {
        Self { by, value }
    }

    pub fn identifier(&self) -> Option<&'static str> {
        let identifier = self.by.trim();
        (!identifier.is_empty() && !identifier.chars().any(char::is_control)).then_some(identifier)
    }
}

impl ReadVerdict {
    pub fn shortfall(self) -> Option<Shortfall> {
        match self {
            Self::Enough => None,
            Self::Short(shortfall) => Some(shortfall),
        }
    }
}

impl FirstOpinionReadHeuristic {
    pub fn new(heuristics: Vec<Arc<dyn ReadHeuristic>>) -> Self {
        Self(heuristics)
    }
}

impl ReadHeuristic for FirstOpinionReadHeuristic {
    fn preferred_render(&self, address: &WebAddress) -> Option<Opinion<RenderPolicy>> {
        self.0
            .iter()
            .find_map(|heuristic| heuristic.preferred_render(address))
    }

    fn verdict(&self, reading: &Reading<'_>) -> Option<Opinion<ReadVerdict>> {
        self.0
            .iter()
            .find_map(|heuristic| heuristic.verdict(reading))
    }
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::Part;

    use super::*;

    struct Fixed(&'static str, Option<RenderPolicy>, Option<ReadVerdict>);

    struct Silent;

    impl ReadHeuristic for Silent {}

    impl ReadHeuristic for Fixed {
        fn preferred_render(&self, _address: &WebAddress) -> Option<Opinion<RenderPolicy>> {
            self.1.map(|render| Opinion::new(self.0, render))
        }

        fn verdict(&self, _reading: &Reading<'_>) -> Option<Opinion<ReadVerdict>> {
            self.2.map(|verdict| Opinion::new(self.0, verdict))
        }
    }

    fn opinions(
        heuristics: Vec<Arc<dyn ReadHeuristic>>,
    ) -> (Option<Opinion<RenderPolicy>>, Option<Opinion<ReadVerdict>>) {
        let address = WebAddress::new("https://shop.example/").unwrap();
        let together = FirstOpinionReadHeuristic::new(heuristics);
        let reading = Reading {
            address: &address,
            step: ReadStep::Fetch,
            parts: &RequestedParts::only(Part::Text),
            signals: &PageSignals::default(),
            extracted: &ExtractedParts::default(),
        };
        (
            together.preferred_render(&address),
            together.verdict(&reading),
        )
    }

    #[test]
    fn the_first_opinion_wins_and_silence_passes_to_the_next() {
        let short = ReadVerdict::Short(Shortfall::Text);
        assert_eq!(
            opinions(vec![
                Arc::new(Silent),
                Arc::new(Fixed("never", Some(RenderPolicy::Never), None)),
                Arc::new(Fixed("short", Some(RenderPolicy::Required), Some(short))),
                Arc::new(Fixed("enough", None, Some(ReadVerdict::Enough))),
            ]),
            (
                Some(Opinion::new("never", RenderPolicy::Never)),
                Some(Opinion::new("short", short))
            )
        );
        assert_eq!(opinions(vec![Arc::new(Silent)]), (None, None));
        assert_eq!(opinions(Vec::new()), (None, None));
    }

    #[test]
    fn an_opinion_names_a_trace_safe_heuristic_only_when_its_identifier_is_usable() {
        assert_eq!(
            Opinion::new(" dynamic_sites ", ()).identifier(),
            Some("dynamic_sites")
        );
        for invalid in ["", "   ", "two\nlines", "tab\there"] {
            assert_eq!(Opinion::new(invalid, ()).identifier(), None, "{invalid:?}");
        }
    }

    #[test]
    fn heuristics_combine_inside_others() {
        let inner = FirstOpinionReadHeuristic::new(vec![
            Arc::new(Silent),
            Arc::new(Fixed("enough", None, Some(ReadVerdict::Enough))),
        ]);
        assert_eq!(
            opinions(vec![
                Arc::new(inner),
                Arc::new(Fixed("dynamic", Some(RenderPolicy::Required), None)),
            ]),
            (
                Some(Opinion::new("dynamic", RenderPolicy::Required)),
                Some(Opinion::new("enough", ReadVerdict::Enough))
            )
        );
    }
}
