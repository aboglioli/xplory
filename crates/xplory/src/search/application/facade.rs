use async_trait::async_trait;

use crate::access::contract::Caller;
use crate::kernel::Result;
use crate::search::contract::{SearchDto, SearchFacade, SearchWebRequest};

use super::SearchWeb;

#[async_trait]
impl SearchFacade for SearchWeb {
    async fn search(&self, caller: Caller, request: SearchWebRequest) -> Result<SearchDto> {
        self.execute(request.into_command(caller)).await
    }
}
