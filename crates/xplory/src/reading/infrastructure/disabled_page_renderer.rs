use async_trait::async_trait;
use serde_json::Value;
use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::reading::domain::{
    FailureCode, PageRenderer, ProgramReader, ReadFailure, RenderRequest, RenderedPage,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledPageRenderer;

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledProgramReader;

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

#[async_trait]
impl ProgramReader for DisabledProgramReader {
    async fn read(
        &self,
        program: &str,
        _address: &WebAddress,
        _caller: &Caller,
    ) -> Result<Value, ReadFailure> {
        Err(ReadFailure::new(
            FailureCode::ProgramFailed,
            format!("the program {program} cannot run: programs are not configured"),
        ))
    }
}
