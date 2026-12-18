//! Offline planning of SNMP requests, split by readiness to execute.
//!
//! [`plan`] resolves addresses into OIDs without any network access. The result
//! is either [`Plan::Ready`], when every instance OID is complete, or
//! [`Plan::NeedsScn`], when one or more UTC objects still need a site (SCN).
//! Complete a pending plan with [`NeedsScn::resolve`] (discover + apply) or
//! [`NeedsScn::with_scn`] (apply a known SCN). Executors ([`PreparedGet`] and
//! [`PreparedSet`]) then run the ready plan against a client.

mod get;
mod model;
mod oid;
mod planning;
mod set;

pub use get::{GetSample, PreparedGet};
pub use model::{NeedsScn, Plan, PlanError, PlanItem, Ready, ReadyItem, ResolveError};
pub use planning::plan;
pub use set::{PrepareSetError, PreparedSet, SetValue};
