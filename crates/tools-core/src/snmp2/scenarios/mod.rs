//! Built-in scenarios, each with a typed plan, preparation, and execution.

mod catalog;
mod get;
mod phase_cycle;
mod request;
mod request_phase;
mod set;

pub use super::phase::PhaseExecutionError;
pub(super) use request::RequestPlan;

pub use catalog::{ScenarioDescriptor, catalog, find};
pub use get::{Get, GetPlan, GetSample, PreparedGet};
pub use phase_cycle::{PhaseCycle, PhaseCycleError, PhaseCyclePlan, PhaseStep, PreparedPhaseCycle};
pub use request::PlanError;
pub use request_phase::{PhaseAcknowledged, PreparedRequestPhase, RequestPhase, RequestPhasePlan};
pub use set::{PreparedSet, Set, SetItem, SetPlan};
