//! Offline planning of SNMP requests, split by readiness to execute.
//!
//! [`plan`] resolves addresses into OIDs without any network access. The result
//! is either [`Plan::Ready`], when every instance OID is complete, or
//! [`Plan::Pending`], when one or more UTC objects still need a site (SCN).
//! Complete a pending plan with [`Pending::resolve`] (discover + apply) or
//! [`Pending::with_scn`] (apply a known SCN). Executors ([`PreparedGet`] and
//! [`PreparedSet`]) then run the ready plan against a client.

mod get;
mod model;
mod oid;
mod planning;
mod set;

pub use get::{GetSample, PreparedGet};
pub use model::{Plan, PlanError, PlanItem, Pending, Ready, ReadyItem, ResolveError};
pub use planning::plan;
pub use set::{PreparedSet, SetValue};
