use serde::{Deserialize, Serialize};

use super::{OidValueDisplayFn, SnmpOid, SnmpValue};

/// The address requested by a GET or SET item, before preparation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OidTarget {
    Object(String),
    Exact(SnmpOid),
    Profile(SnmpOid),
    WithScn(SnmpOid),
}

impl OidTarget {
    pub(crate) fn input(&self) -> String {
        match self {
            Self::Object(name) => name.clone(),
            Self::Exact(oid) | Self::Profile(oid) | Self::WithScn(oid) => oid.to_string(),
        }
    }

    pub(crate) const fn requires_scn_index(&self) -> bool {
        matches!(self, Self::WithScn(_))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GetBinding {
    pub(crate) target: OidTarget,
    pub(crate) name: Option<String>,
    pub(super) decoder: GetDecoder,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum GetDecoder {
    Raw,
    Profile,
    Custom(OidValueDisplayFn),
}

/// How a SET item supplies its value.
#[derive(Debug, Clone, derive_more::Display, Serialize, Deserialize)]
#[serde(untagged)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep explicit SNMP values inline"
)]
pub enum SnmpSetValue {
    /// Send an explicitly typed SNMP value.
    Explicit(SnmpValue),
    /// Encode text using the profile entry for the resolved instance OID.
    #[display("{profile_text} (profile)")]
    ProfileText {
        /// Text passed to the instance's profile encoder.
        profile_text: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct SetValueBinding {
    pub(crate) target: OidTarget,
    pub(crate) name: Option<String>,
    pub(crate) value: SnmpSetValue,
}
