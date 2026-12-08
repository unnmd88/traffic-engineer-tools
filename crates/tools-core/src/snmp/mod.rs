//! Read and write SNMP values directly from a Tokio runtime.
//!
//! Supply a declarative [`SnmpGetRequest`] to [`get`] for a complete read.
//! Use [`parse_target`], [`plan_get_items`], and [`prepare_get`] to control the
//! stages or reuse a prepared request.
//!
//! ## Read one numeric OID
//!
//! This example reads `sysDescr.0` from a local SNMPv2c agent on UDP port 161.
//!
//! ```no_run
//! use tools_core::snmp::{SnmpGetRequest, get};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), tools_core::Error> {
//!     let request = SnmpGetRequest::new("127.0.0.1", "public", ["1.3.6.1.2.1.1.1.0"]);
//!     for sample in get(request).await? {
//!         println!("{} = {}", sample.oid, sample.raw_value);
//!     }
//!     Ok(())
//! }
//! ```
//!
//! Put several numeric OIDs, MIB names, or aliases in a request to read them in
//! one GET. Numeric OIDs are sent as supplied. Set [`ItemSpec::utc_index`] to
//! identify a numeric base that needs a UTC index, and set [`SnmpGetRequest::scn`]
//! to use a known SCN. Preparation can discover a missing SCN using the selected
//! profile. Use [`ItemSpec::label`] and [`ItemSpec::decoder`] to customize results.
//!
//! ## Write a value
//!
//! This example sets `sysContact.0` to `Lab` on a writable SNMPv2c agent.
//!
//! ```no_run
//! use tools_core::snmp::{SnmpSetItem, SnmpSetRequest, prepare_set};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), tools_core::Error> {
//!     let item = SnmpSetItem::typed_text("1.3.6.1.2.1.1.4.0", "octet_string", "4c 61 62");
//!     let request = SnmpSetRequest::try_new("127.0.0.1", "private", [item])?;
//!     let prepared = prepare_set(request, Default::default()).await?;
//!     prepared.execute().await?;
//!     Ok(())
//! }
//! ```
//!
//! Use [`SnmpSetItem::profile_text`] to let the profile encode text for an
//! instance, or pass an already typed [`SnmpValue`] to [`SnmpSetItem::new`].
//! Use [`SnmpWriteAccess`] when SCN discovery needs separate credentials.
//!
//! Applications supply input from their own configuration or user interface.
//! The library validates request targets and items before opening a transport.
//! [`Community`] preserves the supplied UTF-8 bytes for transmission, including
//! whitespace and empty strings.
//!
//! ## Other SNMP operations
//!
//! Use [`SnmpClient`] to send requests with explicit instance OIDs and SNMP
//! values directly.
//!
//! Use [`prepare_phase_control`] and [`PreparedPhaseControl::request_phase`]
//! to request a phase on a Peek UG405, Potok UG405, or Swarco controller.
//! The profile determines which OIDs to use, how to encode the phase, and
//! whether to discover the SCN or check the operation mode.
//! Use [`prepare_phase_cycle`] and [`PreparedPhaseCycle::execute`] to request
//! a sequence of phases with a timed wait after each acknowledgement.

pub(crate) mod builders;
pub(crate) mod business_value;
mod client;
pub(crate) mod community;
mod error;
pub(crate) mod group_state_potok_ug405;
mod group_state_swarco;
mod item;
pub(crate) mod oid;
pub(crate) mod parsers;
mod phase_control;
mod phase_cycle;
mod prepare;
mod prepared;
pub(crate) mod registry;
mod request;
pub(crate) mod resolve;
mod response;
pub(crate) mod site_id;
mod target;
pub(crate) mod ug405_stage;
pub(crate) mod value;
pub(crate) mod varbind;

pub use builders::encode_set_value;
pub use business_value::BusinessValue;
pub use client::{SnmpClient, SnmpClientConfig};
pub use community::Community;
pub use error::{ParseError, SnmpError, SnmpInputError};
pub use group_state_potok_ug405::{GroupStateDefinition, GroupStatePotokUg405};
pub use group_state_swarco::{GroupStateSwarco, SwarcoSignalState};
pub use item::{GetDecoder, ItemSpec, SnmpSetValue, UtcIndexSpec};
pub use oid::SnmpOid;
pub use parsers::OidValueDisplayFn;
pub use phase_control::{
    PhaseControlError, PreparedPhaseControl, SnmpPhaseControlSpec, prepare_phase_control,
};
pub use phase_cycle::{
    PhaseCycle, PhaseCycleError, PhaseStep, PreparedPhaseCycle, prepare_phase_cycle,
};
pub use prepare::{SnmpRequestOptions, get, prepare_get, prepare_set};
pub use prepared::{PreparedGet, PreparedSet};
pub use registry::device_profiles::DeviceProfile;
pub use request::{SnmpGetRequest, SnmpOidInput, SnmpSetItem, SnmpSetRequest, SnmpSetValueInput};
pub use resolve::{GetItemsPlan, PlannedGetItem, plan_get_items};
pub use response::SnmpGetSample;
pub use target::{ScnSource, SnmpTarget, SnmpTargetInput, SnmpWriteAccess, Target, parse_target};
pub use value::{SnmpValue, SnmpValueType};
pub use varbind::SnmpVarbind;
