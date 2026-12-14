//! Object definitions and offline resolution of instance OIDs.

mod address;
pub(super) mod definitions;
mod object;

pub(super) use address::plan_object;
pub use address::{Address, AddressError, AddressPlan, UtcIndex, plan_address};
pub use object::Object;
