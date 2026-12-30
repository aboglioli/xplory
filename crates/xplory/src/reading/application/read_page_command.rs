use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::reading::contract::ReadPageRequest;
use crate::reading::domain::PageTrail;

#[derive(Debug, Clone)]
pub struct ReadPageCommand {
    pub caller: Caller,
    pub request: ReadPageRequest,
    pub home: Option<WebAddress>,
    pub trail: Option<PageTrail>,
}

impl ReadPageRequest {
    pub fn into_command(self, caller: Caller) -> ReadPageCommand {
        ReadPageCommand {
            caller,
            request: self,
            home: None,
            trail: None,
        }
    }
}
