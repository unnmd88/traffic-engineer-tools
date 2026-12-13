//! Plan and run declarative scenarios for an SNMP agent from a Tokio runtime.
//!
//! [`Operation`] lists the available scenarios. It includes GET, SET, a request
//! for one phase, and one pass through a timed phase cycle.
//! [`ScenarioSpec::request_phase`] and [`ScenarioSpec::phase_cycle`] take the
//! controller profile name as an argument.
//! [`ScenarioSpec::plan`] validates input offline, [`ScenarioPlan::prepare`]
//! opens the transport, and [`PreparedScenario::execute`] runs one pass.
//! [`run`] performs the same three stages in one call.
//! Inspect [`PreparedScenario::peer_addr`], [`PreparedScenario::scn`], and
//! [`PreparedScenario::oids`] before executing. A prepared SET provides its
//! encoded [`PreparedSet::bindings`].
//!
//! ## Read one numeric OID
//!
//! This example reads `sysDescr.0` from a local SNMPv2c agent on UDP port 161.
//!
//! ```no_run
//! use tools_core::snmp::{ScenarioOutcome, ScenarioSpec, run};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), tools_core::Error> {
//!     let spec = ScenarioSpec::get("127.0.0.1", "public", ["1.3.6.1.2.1.1.1.0"]);
//!     if let ScenarioOutcome::Get(samples) = run(spec, Default::default()).await? {
//!         for sample in samples {
//!             println!("{} = {}", sample.oid, sample.raw_value);
//!         }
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
//! supplies the identifier after planning, use [`ScenarioPlan::with_scn`].
//! Check [`ScenarioPlan::needs_scn`] and [`ScenarioPlan::can_discover_scn`] to see
//! whether preparation needs to discover an SCN and can discover it from the agent.
//!
//! ```no_run
//! use tools_core::snmp::{GetItemSpec, ScenarioSpec, TargetSpec, UtcIndexSpec};
//!
//! # async fn read() -> Result<(), tools_core::Error> {
//! let target = TargetSpec::new("127.0.0.1")
//!     .with_profile("potok_ug405")
//!     .with_scn("CO101");
//! let item = GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.3")
//!     .with_utc_index(UtcIndexSpec::at_utc(1, 0, 0));
//! let spec = ScenarioSpec::get(target, "public", [item]);
//! let plan = spec.plan()?;
//! assert!(!plan.needs_scn());
//! let mut prepared = plan.prepare(Default::default()).await?;
//! let outcome = prepared.execute().await?;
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
pub(crate) mod oid;
pub(crate) mod parsers;
mod phase_control;
mod phase_cycle;
pub(crate) mod registry;
mod scenario;
pub(crate) mod site_id;
mod target;
mod transport;
pub(crate) mod ug405_stage;
pub(crate) mod value;

pub use addressing::{PlannedOid, UtcIndexSpec};
pub use builders::encode_set_value;
pub use business_value::BusinessValue;
pub use client::{SnmpClient, SnmpClientConfig, SnmpVarbind};
pub use community::Community;
pub use error::{ParseError, SnmpError, SnmpInputError};
pub use group_state_potok_ug405::{GroupStateDefinition, GroupStatePotokUg405};
pub use group_state_swarco::{GroupStateSwarco, SwarcoSignalState};
pub use oid::SnmpOid;
pub use parsers::OidValueDisplayFn;
pub use phase_control::{
    PhaseControlError, PreparedPhaseControl, SnmpPhaseControlSpec, prepare_phase_control,
};
pub use phase_cycle::{
    PhaseCycle, PhaseCycleError, PhaseStep, PreparedPhaseCycle, prepare_phase_cycle,
};
pub use registry::device_profiles::DeviceProfile;
pub use scenario::{
    GetItemSpec, GetItemsPlan, Operation, OperationKind, PlannedGetItem, PreparedGet,
    PreparedScenario, PreparedSet, ScenarioError, ScenarioOutcome, ScenarioPlan, ScenarioSpec,
    SetItemSpec, SnmpGetSample, SnmpSetValue, SnmpSetValueSpecification, ValueDecoder,
    plan_get_items, run,
};
pub use target::{SnmpWriteAccess, Target, TargetSpec, parse_target};
pub use transport::SnmpRequestOptions;
pub use value::{SnmpValue, SnmpValueType};
