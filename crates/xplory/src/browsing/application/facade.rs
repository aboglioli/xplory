use std::result::Result as StdResult;

use async_trait::async_trait;

use crate::access::contract::{Caller, ProfileName};
use crate::browsing::contract::{
    BrowsingFacade, OpenedSessionDto, RenderFailure, RenderPageCommand, RenderedPageDto,
    RunSessionCommand, SessionRunDto, SessionStepCommand, SessionStepDto, Viewport,
};
use crate::kernel::Result;

use super::BrowsingApplication;

#[async_trait]
impl BrowsingFacade for BrowsingApplication {
    fn can_render(&self) -> bool {
        self.render_page.is_available()
    }

    fn engine(&self) -> Option<String> {
        self.render_page.engine()
    }

    async fn render_page(
        &self,
        command: RenderPageCommand,
    ) -> StdResult<RenderedPageDto, RenderFailure> {
        self.render_page.execute(command).await
    }

    async fn open_session(
        &self,
        caller: Caller,
        profile: Option<ProfileName>,
        viewport: Option<Viewport>,
    ) -> Result<OpenedSessionDto> {
        Ok(OpenedSessionDto {
            session: self.open_session.execute(caller, profile, viewport).await?,
            cost: self.open_session.cost().units(),
        })
    }

    async fn run_session_step(&self, command: SessionStepCommand) -> Result<SessionStepDto> {
        self.run_session_step.execute(command).await
    }

    async fn run_session(&self, command: RunSessionCommand) -> Result<SessionRunDto> {
        self.run_session.execute(command).await
    }

    async fn close_session(&self, caller: Caller, session_id: String) -> Result<()> {
        self.close_session.execute(caller, session_id).await
    }
}
