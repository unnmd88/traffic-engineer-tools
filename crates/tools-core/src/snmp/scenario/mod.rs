//! Declarative SNMP scenarios and their outcomes.
//!
//! [`specifications`] holds scenario inputs. [`plan`] validates and resolves OIDs
//! without network access. [`get`] and [`set`] own the typed request lifecycles.
//! [`prepare`] dispatches scenarios whose operation is selected at runtime.

mod error;
mod get;
mod plan;
mod prepare;
mod response;
mod set;
mod specifications;

pub use error::ScenarioError;
pub use get::{GetItemsPlan, GetPlan, GetRequest, PlannedGetItem, PreparedGet, plan_get_items};
pub(crate) use plan::PlannedOperation;
pub use plan::ScenarioPlan;
pub use prepare::{PreparedScenario, run};
pub use response::{ScenarioOutcome, SnmpGetSample};
pub use set::{PreparedSet, SetPlan, SetRequest, SnmpSetValue};
pub use specifications::{
    GetItemSpec, Operation, ScenarioSpec, SetItemSpec, SnmpSetValueSpecification, ValueDecoder,
};

#[cfg(test)]
mod tests;
