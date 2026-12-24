use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;

use crate::kernel::{DomainError, Result};
use crate::watching::domain::{ChangeNotice, ChangeNotifier, DestinationName};

pub struct MemoryChangeNotifier {
    name: DestinationName,
    is_down: AtomicBool,
    sent: Mutex<Vec<ChangeNotice>>,
}

impl MemoryChangeNotifier {
    pub fn new(name: DestinationName) -> Self {
        Self {
            name,
            is_down: AtomicBool::new(false),
            sent: Mutex::new(Vec::new()),
        }
    }

    pub fn set_down(&self, is_down: bool) {
        self.is_down.store(is_down, Ordering::Relaxed);
    }

    pub fn sent(&self) -> Vec<ChangeNotice> {
        self.sent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait]
impl ChangeNotifier for MemoryChangeNotifier {
    fn destinations(&self) -> Vec<DestinationName> {
        vec![self.name.clone()]
    }

    async fn notify(&self, _destination: &DestinationName, notice: &ChangeNotice) -> Result<()> {
        if self.is_down.load(Ordering::Relaxed) {
            return Err(DomainError::unavailable("the destination is down"));
        }
        self.sent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(notice.clone());
        Ok(())
    }
}
