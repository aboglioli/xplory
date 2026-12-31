use std::sync::Arc;

use xplory_address::WebAddress;

use super::page::ExtractedParts;
use super::read_plan::{ReadStep, RenderPolicy, Shortfall};
use super::requested_parts::RequestedParts;

pub trait ReadHeuristic: Send + Sync {
    fn preferred_render(&self, _address: &WebAddress) -> Option<RenderPolicy> {
        None
    }

    fn verdict(&self, _reading: &Reading<'_>) -> Option<ReadVerdict> {
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Reading<'a> {
    pub address: &'a WebAddress,
    pub step: ReadStep,
    pub parts: &'a RequestedParts,
    pub extracted: &'a ExtractedParts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadVerdict {
    Enough,
    Short(Shortfall),
}

pub struct FirstOpinionReadHeuristic(Vec<Arc<dyn ReadHeuristic>>);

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
    fn preferred_render(&self, address: &WebAddress) -> Option<RenderPolicy> {
        self.0
            .iter()
            .find_map(|heuristic| heuristic.preferred_render(address))
    }

    fn verdict(&self, reading: &Reading<'_>) -> Option<ReadVerdict> {
        self.0
            .iter()
            .find_map(|heuristic| heuristic.verdict(reading))
    }
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::Part;

    use super::*;

    struct Fixed(Option<RenderPolicy>, Option<ReadVerdict>);

    struct Silent;

    impl ReadHeuristic for Silent {}

    impl ReadHeuristic for Fixed {
        fn preferred_render(&self, _address: &WebAddress) -> Option<RenderPolicy> {
            self.0
        }

        fn verdict(&self, _reading: &Reading<'_>) -> Option<ReadVerdict> {
            self.1
        }
    }

    fn opinions(
        heuristics: Vec<Arc<dyn ReadHeuristic>>,
    ) -> (Option<RenderPolicy>, Option<ReadVerdict>) {
        let address = WebAddress::new("https://shop.example/").unwrap();
        let together = FirstOpinionReadHeuristic::new(heuristics);
        let reading = Reading {
            address: &address,
            step: ReadStep::Fetch,
            parts: &RequestedParts::only(Part::Text),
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
                Arc::new(Fixed(Some(RenderPolicy::Never), None)),
                Arc::new(Fixed(Some(RenderPolicy::Required), Some(short))),
                Arc::new(Fixed(None, Some(ReadVerdict::Enough))),
            ]),
            (Some(RenderPolicy::Never), Some(short))
        );
        assert_eq!(opinions(vec![Arc::new(Silent)]), (None, None));
        assert_eq!(opinions(Vec::new()), (None, None));
    }

    #[test]
    fn heuristics_combine_inside_others() {
        let inner = FirstOpinionReadHeuristic::new(vec![
            Arc::new(Silent),
            Arc::new(Fixed(None, Some(ReadVerdict::Enough))),
        ]);
        assert_eq!(
            opinions(vec![
                Arc::new(inner),
                Arc::new(Fixed(Some(RenderPolicy::Required), None)),
            ]),
            (Some(RenderPolicy::Required), Some(ReadVerdict::Enough))
        );
    }
}
