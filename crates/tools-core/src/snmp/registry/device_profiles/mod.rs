//! Built-in profiles for object lookup, SCN discovery, and phase control.

mod model;
mod phase;
mod profiles;

pub use model::DeviceProfile;
pub(in crate::snmp) use model::{
    Address, ProfileObject, ScnDiscovery, ScnIndex, UtcTimestamp, oid_from_arcs,
};
pub(in crate::snmp) use phase::PhaseProcedure;
pub(in crate::snmp) use profiles::UG405_FORCE_STAGE;

#[cfg(test)]
mod tests;
