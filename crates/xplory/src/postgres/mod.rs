mod database;
#[cfg(any(test, feature = "testing"))]
mod test_database;

pub use database::{PostgresDatabase, database_error, version_column};
#[cfg(any(test, feature = "testing"))]
pub use test_database::TestDatabase;
