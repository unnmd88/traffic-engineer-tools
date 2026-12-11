use super::{
    prepare::SnmpRequestOptions,
    target::{SnmpWriteAccess, Target},
};
use crate::snmp::{Community, OidValueDisplayFn, SnmpValue};

/// A declarative SNMP GET scenario for one agent.
///
/// Use [Self::plan] to validate it without network access, or
/// [`crate::snmp::get`] to run the whole scenario.
#[derive(Debug, Clone)]
pub struct SnmpGetScenarioSpecification {
    /// The agent's IP address or hostname, with an optional port.
    pub target: Target,
    /// The community to send.
    pub community: Community,
    /// The name of the selected device profile.
    pub profile: Option<String>,
    /// A known SCN for all indexed items. When omitted, preparation discovers
    /// the SCN if an item requires it.
    pub scn: Option<String>,
    /// The requested items, in order.
    pub items: Vec<GetItemSpec>,
    /// Transport settings for this request.
    pub options: SnmpRequestOptions,
}

impl SnmpGetScenarioSpecification {
    /// Describes one GET with default transport settings.
    pub fn new(
        target: impl Into<Target>,
        community: impl Into<Community>,
        items: impl IntoIterator<Item: Into<GetItemSpec>>,
    ) -> Self {
        Self {
            target: target.into(),
            community: community.into(),
            profile: None,
            scn: None,
            items: items.into_iter().map(Into::into).collect(),
            options: SnmpRequestOptions::default(),
        }
    }
}

/// One item in a declarative GET request.
#[derive(Debug, Clone)]
pub struct GetItemSpec {
    /// A numeric OID, MIB name, or profile alias.
    pub oid: String,
    /// An optional label for the result.
    pub label: Option<String>,
    /// Explicit UTC indexing for a numeric base or a UTC profile object.
    pub utc_index: Option<UtcIndexSpec>,
    /// How to decode the returned SNMP value.
    pub decoder: ValueDecoder,
}

impl GetItemSpec {
    /// Supplies an OID, MIB name, or alias for the planner to interpret.
    pub fn new(oid: impl Into<String>) -> Self {
        Self {
            oid: oid.into(),
            label: None,
            utc_index: None,
            decoder: ValueDecoder::Profile,
        }
    }
}

impl From<&str> for GetItemSpec {
    fn from(oid: &str) -> Self {
        Self::new(oid)
    }
}

impl From<String> for GetItemSpec {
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

/// How a GET item decodes its wire value.
#[derive(Debug, Clone, Copy)]
pub enum ValueDecoder {
    /// Retain the raw value.
    Raw,
    /// Use the profile's decoder for the final instance, when available.
    Profile,
    /// Use the consumer's decoder.
    Custom(OidValueDisplayFn),
}

/// A declarative SNMP SET scenario for one agent.
///
/// Use [Self::plan] to validate it without network access, or
/// [`crate::snmp::set`] to run the whole scenario.
#[derive(Debug, Clone)]
pub struct SnmpSetScenarioSpecification {
    /// The agent's IP address or hostname, with an optional port.
    pub target: Target,
    /// The write community and optional separate community for SCN discovery.
    pub access: SnmpWriteAccess,
    /// The name of the selected device profile.
    pub profile: Option<String>,
    /// A known SCN for all indexed items. When omitted, preparation discovers
    /// the SCN if an item requires it.
    pub scn: Option<String>,
    /// The requested items, in order.
    pub items: Vec<SetItemSpec>,
    /// Transport settings for this request.
    pub options: SnmpRequestOptions,
}

impl SnmpSetScenarioSpecification {
    /// Describes one SET with default transport settings.
    pub fn new(
        target: impl Into<Target>,
        access: impl Into<SnmpWriteAccess>,
        items: impl IntoIterator<Item = SetItemSpec>,
    ) -> Self {
        Self {
            target: target.into(),
            access: access.into(),
            profile: None,
            scn: None,
            items: items.into_iter().collect(),
            options: SnmpRequestOptions::default(),
        }
    }
}

/// One item in a declarative SET request.
#[derive(Debug, Clone)]
pub struct SetItemSpec {
    /// A numeric OID, MIB name, or profile alias. Numeric OIDs are used as
    /// supplied unless `utc_index` is set.
    pub oid: String,
    /// An optional label for this binding.
    pub label: Option<String>,
    /// Explicit UTC indexing for a numeric base or a UTC profile object.
    pub utc_index: Option<UtcIndexSpec>,
    /// The value to validate and write.
    pub value: SnmpSetValueSpecification,
}

impl SetItemSpec {
    /// Supplies an OID, MIB name, or alias for the planner to interpret.
    pub fn new(oid: impl Into<String>, value: impl Into<SnmpSetValueSpecification>) -> Self {
        Self {
            oid: oid.into(),
            label: None,
            utc_index: None,
            value: value.into(),
        }
    }

    /// Describes text to encode with the selected profile.
    pub fn profile_text(oid: impl Into<String>, text: impl Into<String>) -> Self {
        Self::new(oid, SnmpSetValueSpecification::ProfileText(text.into()))
    }

    /// Describes text to parse as the given SNMP type.
    pub fn typed_text(
        oid: impl Into<String>,
        syntax: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self::new(
            oid,
            SnmpSetValueSpecification::TypedText {
                syntax: syntax.into(),
                text: text.into(),
            },
        )
    }
}

/// An unvalidated input value for a SET item.
#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "Keep typed SNMP values inline")]
pub enum SnmpSetValueSpecification {
    /// An already typed value, subject to wire encoding checks.
    Explicit(SnmpValue),
    /// Text to parse into the specified SNMP type during validation.
    TypedText {
        /// SNMP type name.
        syntax: String,
        /// Value as text.
        text: String,
    },
    /// Text to encode using the selected instance's profile rule.
    ProfileText(String),
}

impl From<SnmpValue> for SnmpSetValueSpecification {
    fn from(value: SnmpValue) -> Self {
        Self::Explicit(value)
    }
}
