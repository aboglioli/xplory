mod address_error;
mod public_address;
mod web_address;

pub use address_error::AddressError;
pub use public_address::is_public_address;
pub use web_address::{QueryPair, WebAddress};
