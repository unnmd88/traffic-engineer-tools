//! SNMP scenarios and offline object addressing.
//!
//! Find built-in scenarios with [`scenarios::catalog`] and device profiles with
//! [`profiles::catalog`]. Each scenario validates its inputs with `plan`,
//! resolves the agent and any missing SCN with `prepare`, and performs one
//! pass with `execute`. Preparation may read the agent. Writes happen during
//! execution. Use [`objects::plan_address`] for offline OID resolution.

pub mod client;
pub mod objects;
pub mod profiles;
pub mod scenarios;

mod phase;
mod target;

pub use crate::snmp::{
    BusinessValue, Community, ParseError, SnmpError, SnmpInputError, SnmpOid, SnmpValue,
    SnmpValueType,
};

pub use target::Target;
