//! Built-in profiles for object lookup, SCN discovery, and phase control.

mod model;
mod phase;
mod profiles;

pub(in crate::snmp) use model::{Address, ProfileObject, ScnDiscovery, ScnIndex, oid_from_arcs};
pub(in crate::snmp) use phase::PhaseProcedure;
pub(in crate::snmp) use profiles::{UG405_FORCE_STAGE, builtin_profile};

#[cfg(test)]
mod tests;
