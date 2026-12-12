//! Declarative SNMP scenarios and their outcomes.
//!
//! [`specifications`] holds scenario inputs. [`plan`] validates and resolves OIDs
//! without network access. [`prepare`] opens the transport and executes scenarios.

mod error;
mod plan;
mod prepare;
mod response;
mod specifications;

pub use error::ScenarioError;
pub use plan::{GetItemsPlan, PlannedGetItem, ScenarioPlan, SnmpSetValue, plan_get_items};
pub use prepare::{PreparedGet, PreparedScenario, PreparedSet, run};
pub use response::{ScenarioOutcome, SnmpGetSample};
pub use specifications::{
    GetItemSpec, Operation, OperationKind, ScenarioSpec, SetItemSpec, SnmpSetValueSpecification,
    ValueDecoder,
};

#[cfg(test)]
mod tests;
