//! Offline planning of SNMP requests, split by readiness to execute.
//!
//! [`plan`] resolves addresses into OIDs without any network access. The result
//! is either [`Plan::Ready`], when every instance OID is complete, or
//! [`Plan::NeedsScn`], when one or more UTC objects still need a site (SCN).
//! Use [`Plan::with_scn`] to apply a known SCN offline or [`Plan::resolve`] to
//! discover it when needed. Pass the ready plan to [`PreparedGet`] for reads.
//! For writes, pass pairs of resolved items and values to [`PreparedSet`].

mod get;
mod model;
mod oid;
mod planning;
mod set;

pub use get::{GetSample, PreparedGet};
pub use model::{NeedsScn, Plan, PlanError, PlanItem, Ready, ReadyItem, ResolveError};
pub use planning::plan;
pub use set::{PrepareSetError, PreparedSet, SetValue};
