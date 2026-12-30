use std::sync::Arc;

use serde::Serialize;

use crate::reading::domain::{PageRenderer, Part, ReadStep, ReadWay, SiteMetadataResolver};

use super::ReadSettings;
use super::read_dto::PartDto;

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
/// One way this server can read a page, and what it supports.
pub struct ReadWayDto {
    /// The way as answers name it in `via` and `trace`.
    pub way: String,
    /// Whether this server can use it now.
    pub available: bool,
    pub cost: u64,
    /// The parts of `select` this way can answer.
    pub answers: Vec<PartDto>,
    /// Whether `request.headers` and `request.cookies` reach the site this way.
    pub sends_request_options: bool,
    /// Whether the `page` group works this way.
    pub drives_a_page: bool,
    /// Whether `scope` works this way.
    pub scopes_content: bool,
}

pub struct DescribeWays {
    renderer: Arc<dyn PageRenderer>,
    site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
    settings: ReadSettings,
}

impl DescribeWays {
    pub fn new(
        renderer: Arc<dyn PageRenderer>,
        site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
        settings: ReadSettings,
    ) -> Self {
        Self {
            renderer,
            site_resolvers,
            settings,
        }
    }

    pub fn execute(&self) -> Vec<ReadWayDto> {
        let sites = self
            .site_resolvers
            .iter()
            .map(|resolver| (ReadWay::by(ReadStep::Site, Some(resolver.name())), true));
        let transports = ReadStep::page_steps().map(|step| {
            if step.drives_a_page() {
                return (
                    ReadWay::by(step, self.renderer.name().as_deref()),
                    self.renderer.can_render(),
                );
            }
            (step.into(), true)
        });
        sites
            .chain(transports)
            .map(|(way, available)| self.described(&way, available))
            .collect()
    }

    fn described(&self, way: &ReadWay, available: bool) -> ReadWayDto {
        let step = way.step();
        ReadWayDto {
            way: way.to_string(),
            available,
            cost: self.settings.cost_of(step).units(),
            answers: Part::ALL
                .into_iter()
                .filter(|part| step.answers(*part))
                .map(PartDto::from)
                .collect(),
            sends_request_options: step.asks_the_page(),
            drives_a_page: step.drives_a_page(),
            scopes_content: step.reads_the_body(),
        }
    }
}
