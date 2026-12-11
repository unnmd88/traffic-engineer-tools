//! Declarative SNMP request, response, and preparation types.
//!
//! [`specifications`] holds scenario inputs, [`get`] and [`set`](mod@set) validate
//! requests, and [`plan`] resolves OIDs without network access. [`prepare`]
//! opens the transport and resolves the remaining OIDs and values.

pub(crate) mod get;
pub(crate) mod plan;
pub(crate) mod prepare;
pub(crate) mod response;
pub(crate) mod set;
mod specifications;
pub(crate) mod target;

pub use get::SnmpGetScenarioPlan;
pub use plan::{GetItemsPlan, PlannedGetItem, plan_get_items};
pub use response::{SnmpGetSample, SnmpVarbind};
pub use set::{SnmpSetScenarioPlan, SnmpSetValue, set};
pub use specifications::{
    GetItemSpec, SetItemSpec, SnmpGetScenarioSpecification, SnmpSetScenarioSpecification,
    SnmpSetValueSpecification, UtcIndexSpec, ValueDecoder,
};
pub use target::{ScnSource, SnmpTarget, SnmpTargetInput, SnmpWriteAccess, Target, parse_target};

#[cfg(test)]
mod tests;
