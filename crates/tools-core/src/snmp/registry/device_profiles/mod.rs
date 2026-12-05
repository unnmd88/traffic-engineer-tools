//! Built-in profiles for SNMP object lookup and SCN discovery.

mod model;
mod profiles;

pub(in crate::snmp) use model::{
    Address, ObjectMatch, ProfileObject, ScnDiscovery, ScnIndex, oid_from_arcs,
};
pub(in crate::snmp) use profiles::{
    SWARCO_PHASE_COMMAND, UG405_FORCE_STAGE, UG405_MODE, UG405_TAKE_OVER, builtin_profile,
};

#[cfg(test)]
mod tests;
