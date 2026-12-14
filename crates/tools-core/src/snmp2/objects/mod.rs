//! Object definitions and offline resolution of instance OIDs.

mod address;
pub(super) mod definitions;
mod object;

pub use address::{Address, AddressError, AddressPlan, ObjectIndex, UtcIndex, plan_address};
pub(super) use address::{plan_object, scn_from_utc_index};
pub use object::{Object, ObjectIndexKind};
