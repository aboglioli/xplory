use async_trait::async_trait;

use crate::reading::domain::{FailureCode, PageRenderer, ReadFailure, RenderRequest, RenderedPage};

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledPageRenderer;

#[async_trait]
impl PageRenderer for DisabledPageRenderer {
    fn can_render(&self) -> bool {
        false
    }

    fn name(&self) -> Option<String> {
        None
    }

    async fn render(&self, _request: &RenderRequest) -> Result<RenderedPage, ReadFailure> {
        Err(ReadFailure::new(
            FailureCode::RenderUnavailable,
            "no browser is configured",
        ))
    }
}
