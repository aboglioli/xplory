use async_trait::async_trait;

use crate::access::contract::Caller;
use crate::kernel::Result;
use crate::reading::contract::{
    OpenPageDto, ReadDto, ReadOpenPageCommand, ReadPageRequest, ReadingFacade,
};

use super::ReadingApplication;

#[async_trait]
impl ReadingFacade for ReadingApplication {
    async fn read_page(&self, caller: Caller, request: ReadPageRequest) -> Result<ReadDto> {
        self.read_page.execute(request.into_command(caller)).await
    }

    async fn read_open_page(&self, command: ReadOpenPageCommand) -> Result<OpenPageDto> {
        self.read_open_page.execute(command).await
    }
}
