use std::sync::atomic::{AtomicU64, Ordering};

use uuid::Uuid;

use super::id_generator::IdGenerator;

#[derive(Debug, Default)]
pub struct MemoryIdGenerator {
    next: AtomicU64,
}

impl MemoryIdGenerator {
    pub fn new() -> Self {
        Self::default()
    }
}

impl IdGenerator for MemoryIdGenerator {
    fn generate(&self) -> Uuid {
        let sequence = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        Uuid::from_u128(u128::from(sequence))
    }
}
