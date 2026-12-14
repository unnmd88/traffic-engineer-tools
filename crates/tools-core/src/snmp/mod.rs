//! Plan and run SNMP requests and controller scenarios from a Tokio runtime.
//!
//! Use [`GetRequest`] or [`SetRequest`] when the operation is known in your code.
//! Planning validates input offline. Preparation opens the transport and can
//! read the SCN. Execution reads the requested objects or sends the prepared
//! bindings. [`GetRequest::run`] and [`SetRequest::run`] perform all three stages.
//! Inspect [`PreparedGet::oids`] or [`PreparedSet::bindings`] before executing.
//!
//! Use [`ScenarioSpec`] when the operation is selected at runtime, for example
//! from configuration. [`Operation`] includes GET, SET, a request for one phase,
//! and one pass through a timed phase cycle. [`run`] executes a scenario and
//! returns a [`ScenarioOutcome`].
//!
//! ## Read one numeric OID
//!
//! This example reads `sysDescr.0` from a local SNMPv2c agent on UDP port 161.
//!
//! ```no_run
//! use tools_core::snmp::GetRequest;
//!
//! #[tokio::main]
//! async fn main() -> Result<(), tools_core::Error> {
//!     let request = GetRequest::new("127.0.0.1", "public", ["1.3.6.1.2.1.1.1.0"]);
//!     for sample in request.run(Default::default()).await? {
//!         println!("{} = {}", sample.oid, sample.raw_value);
//!     }
//!     Ok(())
//! }
//! ```
//!
//! ## Supply an SCN before opening the transport
//!
//! A numeric OID is used as supplied unless an item specifies [`UtcIndexSpec`].
//! MIB names and aliases use the selected profile's addressing rules.
//! Supply a known identifier with [`TargetSpec::with_scn`]. If your application
//! supplies the identifier after planning, use [`GetPlan::with_scn`] or
//! [`SetPlan::with_scn`]. Check [`GetPlan::needs_scn`] and [`GetPlan::can_discover_scn`] to see
//! whether preparation needs to discover an SCN and can discover it from the agent.
//!
//! ```no_run
//! use tools_core::snmp::{GetItemSpec, GetRequest, TargetSpec, UtcIndexSpec};
//!
//! # async fn read() -> Result<(), tools_core::Error> {
//! let target = TargetSpec::new("127.0.0.1")
//!     .with_profile("potok_ug405")
//!     .with_scn("CO101");
//! let item = GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.3")
//!     .with_utc_index(UtcIndexSpec::at_utc(1, 0, 0));
//! let plan = GetRequest::new(target, "public", [item]).plan()?;
//! assert!(!plan.needs_scn());
//! let prepared = plan.prepare(Default::default()).await?;
//! let samples = prepared.execute().await?;
//! # Ok(())
//! # }
//! ```
//!
//! Use [`SetItemSpec::profile_text`] to encode text by profile,
//! [`SetItemSpec::typed_text`] to parse a specified SNMP type, or
//! [`SetItemSpec::new`] with an already typed [`SnmpValue`]. [`SnmpWriteAccess`]
//! can configure a separate community for associated reads.
//!
//! Use [`SnmpClient`] for individual exchanges with explicit instance OIDs
//! and typed values.

mod addressing;
pub(crate) mod builders;
pub(crate) mod business_value;
mod client;
pub(crate) mod community;
mod error;
pub(crate) mod group_state_potok_ug405;
mod group_state_swarco;
pub(crate) mod mib;
pub(crate) mod oid;
pub(crate) mod parsers;
mod phase_control;
mod phase_cycle;
pub(crate) mod registry;
mod scenario;
pub(crate) mod site_id;
pub(crate) mod target;
mod transport;
pub(crate) mod ug405_stage;
pub(crate) mod value;

pub use addressing::{PlannedOid, UtcIndexSpec};
pub use builders::encode_set_value;
pub use business_value::BusinessValue;
pub(crate) use client::validate_set_item_count;
pub use client::{SnmpClient, SnmpClientConfig, SnmpVarbind};
pub use community::Community;
pub use error::{ParseError, SnmpError, SnmpInputError};
pub use group_state_potok_ug405::{GroupStateDefinition, GroupStatePotokUg405};
pub use group_state_swarco::{GroupStateSwarco, SwarcoSignalState};
pub use oid::SnmpOid;
pub use parsers::OidValueDisplayFn;
pub(crate) use phase_control::ensure_ug405_mode;
pub use phase_control::{
    PhaseControlError, PreparedPhaseControl, SnmpPhaseControlSpec, prepare_phase_control,
};
pub use phase_cycle::{
    PhaseCycle, PhaseCycleError, PhaseStep, PreparedPhaseCycle, prepare_phase_cycle,
};
pub use registry::device_profiles::DeviceProfile;
pub(crate) use scenario::PlannedOperation;
pub use scenario::{
    GetItemSpec, GetItemsPlan, GetPlan, GetRequest, Operation, PlannedGetItem, PreparedGet,
    PreparedScenario, PreparedSet, ScenarioError, ScenarioOutcome, ScenarioPlan, ScenarioSpec,
    SetItemSpec, SetPlan, SetRequest, SnmpGetSample, SnmpSetValue, SnmpSetValueSpecification,
    ValueDecoder, plan_get_items, run,
};
pub use target::{SnmpWriteAccess, Target, TargetSpec, parse_target};
pub use transport::SnmpRequestOptions;
pub use value::{SnmpValue, SnmpValueType};
