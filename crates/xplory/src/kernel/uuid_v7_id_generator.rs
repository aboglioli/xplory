use uuid::Uuid;

use super::id_generator::IdGenerator;

#[derive(Debug, Default, Clone, Copy)]
pub struct UuidV7IdGenerator;

impl IdGenerator for UuidV7IdGenerator {
    fn generate(&self) -> Uuid {
        Uuid::now_v7()
    }
}
