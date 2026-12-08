use serde::{Deserialize, Serialize};

use super::{OidValueDisplayFn, SnmpOid, SnmpValue};

/// One item in a declarative GET request.
#[derive(Debug, Clone)]
pub struct ItemSpec {
    /// A numeric OID, MIB name, or profile alias.
    pub oid: String,
    /// An optional label for the result.
    pub label: Option<String>,
    /// Explicit UTC indexing for a numeric base or a UTC profile object.
    pub utc_index: Option<UtcIndexSpec>,
    /// How to decode the returned SNMP value.
    pub decoder: GetDecoder,
}

impl ItemSpec {
    /// Supplies an OID, MIB name, or alias for the planner to interpret.
    pub fn new(oid: impl Into<String>) -> Self {
        Self {
            oid: oid.into(),
            label: None,
            utc_index: None,
            decoder: GetDecoder::Profile,
        }
    }
}

impl From<&str> for ItemSpec {
    fn from(oid: &str) -> Self {
        Self::new(oid)
    }
}

impl From<String> for ItemSpec {
    fn from(oid: String) -> Self {
        Self::new(oid)
    }
}

/// Parameters of an explicit UTC SCN index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UtcIndexSpec {
    /// The decimal UTC timestamp index in `1..=86401`.
    /// Omit it for the current state (index `1`).
    pub timestamp: Option<String>,
}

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

/// How a GET item decodes its wire value.
#[derive(Debug, Clone, Copy)]
pub enum GetDecoder {
    /// Retain the raw value.
    Raw,
    /// Use the profile's decoder for the final instance, when available.
    Profile,
    /// Use the consumer's decoder.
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
