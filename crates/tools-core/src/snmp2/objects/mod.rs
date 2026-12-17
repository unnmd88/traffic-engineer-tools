//! Addresses, object definitions, and named SET value encoding.

mod address;
pub(super) mod definitions;
mod object;

pub use crate::snmp::builders::encode_by_type;
pub use address::{Address, AddressError, UtcTimestamp};
pub use object::{Decoder, Object, ObjectIndexKind, SetValueError};
pub(super) use object::{ObjectAddress, validate_set_wire_value};
