//! Plan and run declarative scenarios for an SNMP agent from a Tokio runtime.
//!
//! [`Operation`] lists the available scenarios. It includes GET, SET, a request
//! for one phase, and one pass through a timed phase cycle.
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
//! use tools_core::snmp::{Operation, ScenarioOutcome, ScenarioSpec, TargetSpec, run};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), tools_core::Error> {
//!     let spec = ScenarioSpec {
//!         target: TargetSpec::new("127.0.0.1"),
//!         operation: Operation::Get {
//!             community: "public".into(),
//!             items: vec!["1.3.6.1.2.1.1.1.0".into()],
//!         },
//!     };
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
//! Check [`ScenarioPlan::needs_scn`] and [`ScenarioPlan::can_discover_scn`]
//! to decide whether to call [`ScenarioPlan::with_scn`] with an identifier
//! from your application. Preparation can also discover it from the agent.
//!
//! ```no_run
//! use tools_core::{Scn, snmp::{GetItemSpec, Operation, ScenarioSpec, TargetSpec, UtcIndexSpec}};
//!
//! # async fn read() -> Result<(), tools_core::Error> {
//! let spec = ScenarioSpec {
//!     target: TargetSpec::new("127.0.0.1"),
//!     operation: Operation::Get {
//!         community: "public".into(),
//!         items: vec![GetItemSpec {
//!             utc_index: Some(UtcIndexSpec::default()),
//!             ..GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.3")
//!         }],
//!     },
//! };
//! let plan = spec.plan()?;
//! let scn: Scn = "CO101".parse()?;
//! let plan = plan.with_scn(&scn)?;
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
mod request;
pub(crate) mod site_id;
pub(crate) mod ug405_stage;
pub(crate) mod value;

pub use builders::encode_set_value;
pub use business_value::BusinessValue;
pub use client::{SnmpClient, SnmpClientConfig};
pub use community::Community;
pub use error::{ParseError, ScenarioError, SnmpError, SnmpInputError};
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
pub use request::prepare::{PreparedGet, PreparedScenario, PreparedSet, SnmpRequestOptions, run};
pub use request::{
    GetItemSpec, GetItemsPlan, Operation, OperationDescription, OperationKind, PlannedGetItem,
    PlannedOid, ScenarioDescription, ScenarioOutcome, ScenarioPlan, ScenarioSpec, SetItemSpec,
    SnmpGetItemDescription, SnmpGetSample, SnmpSetItemDescription, SnmpSetValue,
    SnmpSetValueSpecification, SnmpVarbind, SnmpWriteAccess, Target, TargetSpec, UtcIndexSpec,
    ValueDecoder, parse_target, plan_get_items,
};
pub use value::{SnmpValue, SnmpValueType};
