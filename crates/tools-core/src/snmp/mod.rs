//! Read and write SNMP values directly from a Tokio runtime.
//!
//! Create a [GET specification](SnmpGetSpec) or a [SET specification](SnmpSetSpec)
//! to describe the operation. Use [`prepare_get`] or [`prepare_set`] to open the
//! client and resolve the instance OIDs. If an OID needs a site identifier (SCN),
//! preparation uses the value supplied with [`SnmpGetSpec::with_scn`] or
//! [`SnmpSetSpec::with_scn`], or reads it from the controller. Each call to
//! `execute()` then sends the requested GET or SET. For periodic requests,
//! prepare once before the loop.
//!
//! Each item uses [`OidAddressing::Profile`] by default in text configuration.
//! In Rust, use `OidAddressing::default()` for the same behavior.
//!
//! ## Read the current stage
//!
//! This example uses a Swarco test agent on localhost. The profile resolves the
//! `stage` alias and selects a parser for the response.
//!
//! ```no_run
//! use tools_core::snmp::{OidAddressing, RawSnmpOidItem, SnmpGetSpec, prepare_get};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), tools_core::Error> {
//!     let spec = SnmpGetSpec::from_raw(
//!         "127.0.0.1".into(),
//!         1161,
//!         "public".into(),
//!         Some("swarco".into()),
//!         vec![RawSnmpOidItem {
//!             name: None,
//!             oid: "stage".into(),
//!             addressing: OidAddressing::Profile,
//!         }],
//!     )?;
//!     let request = prepare_get(spec, Default::default()).await?;
//!     for sample in request.execute().await? {
//!         println!("{} = {:?}", sample.oid, sample.raw_value);
//!         if let Some(value) = sample.value {
//!             println!("Decoded value: {value}");
//!         }
//!     }
//!     Ok(())
//! }
//! ```
//!
//! ## Write a value
//!
//! This example sets `sysContact.0` on a localhost test agent. It supplies the
//! full instance OID and sends the text `Lab` as hexadecimal octets.
//!
//! ```no_run
//! use tools_core::snmp::{OidAddressing, RawSnmpSetItem, SnmpSetSpec, prepare_set};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), tools_core::Error> {
//!     let spec = SnmpSetSpec::from_raw(
//!         "127.0.0.1".into(),
//!         1161,
//!         None,             // Optional read community for SCN discovery
//!         "private".into(), // Write community
//!         None,             // Profile
//!         vec![RawSnmpSetItem {
//!             name: None,
//!             oid: "1.3.6.1.2.1.1.4.0".into(),
//!             value: "4c 61 62".into(),
//!             value_type: Some("octet_string".into()),
//!             addressing: OidAddressing::Exact,
//!         }],
//!     )?;
//!     let request = prepare_set(spec, Default::default()).await?;
//!     request.execute().await?;
//!     Ok(())
//! }
//! ```
//!
//! Use [`SnmpGetSpec::new`] and [`SnmpSetSpec::try_new`] if you already have
//! typed request items. Use [`SnmpClient`] to send requests with explicit
//! instance OIDs and SNMP values directly.
//!
//! Use [`prepare_phase_control`] and [`PreparedPhaseControl::request_phase`]
//! to request a phase on a Peek UG405, Potok UG405, or Swarco controller.
//! The profile determines which OIDs to use, how to encode the phase, and
//! whether to discover the SCN or check the operation mode.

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
mod prepare;
mod prepared;
pub(crate) mod profiles;
pub(crate) mod registry;
mod request;
pub(crate) mod resolve;
mod response;
pub(crate) mod site_id;
pub(crate) mod ug405_stage;
pub(crate) mod value;
pub(crate) mod varbind;

pub use business_value::BusinessValue;
pub use client::{SnmpClient, SnmpClientConfig};
pub use community::Community;
pub use error::{ParseError, SnmpError, SnmpQueryError};
pub use group_state_potok_ug405::{GroupStateDefinition, GroupStatePotokUg405};
pub use group_state_swarco::{GroupStateSwarco, SwarcoSignalState};
pub use oid::SnmpOid;
pub use parsers::OidValueDisplayFn;
pub use phase_control::{
    PhaseControlError, PreparedPhaseControl, SnmpPhaseControlSpec, prepare_phase_control,
};
pub use prepare::{SnmpRequestOptions, prepare_get, prepare_set};
pub use prepared::{PreparedGet, PreparedSet};
pub use profiles::SnmpProfile;
pub use request::{RawSnmpOidItem, RawSnmpSetItem, SnmpGetSpec, SnmpSetSpec};
pub use resolve::{OidAddressing, SnmpGetItem, SnmpSetItem, encode_set_value};
pub use response::SnmpGetSample;
pub use value::{SnmpValue, SnmpValueType};
pub use varbind::SnmpVarbind;
