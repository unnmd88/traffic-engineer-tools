//! SNMP operations for building controller and device workflows.
//!
//! Plan request bindings offline with [`plan::plan`]. A plan is either ready to
//! execute or awaiting an SCN: complete the pending one with
//! [`plan::NeedsScn::resolve`] or [`plan::NeedsScn::with_scn`], then run it
//! through a [`plan::PreparedGet`] or [`plan::PreparedSet`] executor. Use a
//! [`client::Session`] when reads and writes have different communities.

pub mod client;
pub mod objects;
pub mod plan;
pub mod profiles;
mod site_id;

pub use crate::snmp::{
    BusinessValue, Community, ParseError, SnmpError, SnmpInputError, SnmpOid, SnmpValue,
    SnmpValueType,
};
