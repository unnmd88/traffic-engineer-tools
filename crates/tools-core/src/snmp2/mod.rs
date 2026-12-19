//! SNMP operations for building controller and device workflows.
//!
//! Plan request bindings offline with [`plan::plan`]. A plan is either ready to
//! execute or awaiting an SCN. Obtain a ready plan with
//! [`plan::Plan::resolve`] or [`plan::Plan::with_scn`]. Use [`plan::PreparedGet`]
//! for reads. For writes, pass pairs of resolved items and values to
//! [`plan::PreparedSet`]. Open one [`client::Client`] per community when reads
//! and writes differ.

pub mod client;
pub mod objects;
pub mod plan;
pub mod profiles;
mod site_id;

pub use crate::snmp::{
    BusinessValue, Community, ParseError, SnmpError, SnmpInputError, SnmpOid, SnmpValue,
    SnmpValueType,
};
