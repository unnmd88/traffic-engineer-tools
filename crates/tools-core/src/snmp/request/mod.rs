//! Declarative SNMP request, response, and preparation types.
//!
//! [`specifications`] holds scenario inputs. [`plan`] validates and resolves OIDs
//! without network access. [`prepare`] opens the transport and executes scenarios.

mod description;
pub(crate) mod plan;
pub(crate) mod prepare;
pub(crate) mod response;
mod specifications;
pub(crate) mod target;

pub use description::{
    OperationDescription, OperationKind, ScenarioDescription, SnmpGetItemDescription,
    SnmpSetItemDescription,
};
pub use plan::{
    GetItemsPlan, PlannedGetItem, PlannedOid, ScenarioPlan, SnmpSetValue, plan_get_items,
};
pub use response::{ScenarioOutcome, SnmpGetSample, SnmpVarbind};
pub use specifications::{
    GetItemSpec, Operation, ScenarioSpec, SetItemSpec, SnmpSetValueSpecification, UtcIndexSpec,
    ValueDecoder,
};
pub use target::{SnmpWriteAccess, Target, TargetSpec, parse_target};

#[cfg(test)]
mod tests;
