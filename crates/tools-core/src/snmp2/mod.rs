//! SNMP scenarios and offline object addressing.
//!
//! Find built-in scenarios with [`scenarios::catalog`] and device profiles with
//! [`profiles::catalog`]. Each scenario validates its inputs with `plan`,
//! resolves the agent and any missing SCN with `prepare`, and performs one
//! pass with `execute`. A scenario plan that needs an SCN requires a known SCN
//! or a profile with SCN discovery. Preparation may read the agent. Writes
//! happen during execution. Use [`objects::plan_address`] for offline OID resolution.

pub mod client;
pub mod objects;
pub mod profiles;
pub mod scenarios;
pub mod site_id;

mod phase;
mod target;

pub use crate::snmp::{
    BusinessValue, Community, ParseError, SnmpError, SnmpInputError, SnmpOid, SnmpValue,
    SnmpValueType,
};

pub use target::Target;
