use super::target::{SnmpWriteAccess, Target};
use crate::{
    snmp::{Community, OidValueDisplayFn, PhaseStep, SnmpValue},
    stage::Stage,
};

/// A declarative scenario for one SNMP agent.
///
/// Use [Self::plan] to start with offline validation or [`crate::snmp::run`]
/// to plan, prepare, and execute the scenario in one call.
#[derive(Debug, Clone)]
pub struct ScenarioSpec {
    /// The agent and its addressing settings.
    pub target: TargetSpec,
    /// The operation to perform in one pass.
    pub operation: Operation,
}

impl ScenarioSpec {
    /// Describes a GET with the supplied endpoint, community, and items.
    pub fn get(
        endpoint: impl Into<Target>,
        community: impl Into<Community>,
        items: impl IntoIterator<Item: Into<GetItemSpec>>,
    ) -> Self {
        Self {
            target: TargetSpec::new(endpoint),
            operation: Operation::Get {
                community: community.into(),
                items: items.into_iter().map(Into::into).collect(),
            },
        }
    }

    /// Describes a SET with the supplied endpoint, access, and items.
    pub fn set(
        endpoint: impl Into<Target>,
        access: impl Into<SnmpWriteAccess>,
        items: impl IntoIterator<Item = SetItemSpec>,
    ) -> Self {
        Self {
            target: TargetSpec::new(endpoint),
            operation: Operation::Set {
                access: access.into(),
                items: items.into_iter().collect(),
            },
        }
    }
}

/// An SNMP agent and the inputs that determine its instance OIDs.
#[derive(Debug, Clone)]
pub struct TargetSpec {
    /// An IP address or hostname. The default port is 161.
    pub endpoint: Target,
    /// The name of the device profile, when needed for addressing or encoding.
    pub profile: Option<String>,
    /// A known SCN. When omitted, indexed OIDs can use an SCN supplied to the
    /// plan or discovered during preparation.
    pub scn: Option<String>,
}

impl TargetSpec {
    /// Describes an agent by its endpoint.
    pub fn new(endpoint: impl Into<Target>) -> Self {
        Self {
            endpoint: endpoint.into(),
            profile: None,
            scn: None,
        }
    }
}

/// The scenarios available for one SNMP agent.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Operation {
    /// Read the given objects in a single GET.
    Get {
        /// The community to send.
        community: Community,
        /// Objects to read, in request order.
        items: Vec<GetItemSpec>,
    },
    /// Write the given values in a single SET.
    Set {
        /// Write credentials and optional separate credentials for discovery.
        access: SnmpWriteAccess,
        /// Object and value bindings in request order.
        items: Vec<SetItemSpec>,
    },
    /// Request a phase using the controller's profile.
    RequestPhase {
        /// Credentials for phase commands and associated reads.
        access: SnmpWriteAccess,
        /// The phase to request.
        stage: Stage,
    },
    /// Request each phase in order and wait after each acknowledgement.
    PhaseCycle {
        /// Credentials for phase commands and associated reads.
        access: SnmpWriteAccess,
        /// One pass through these steps, including the final wait.
        steps: Vec<PhaseStep>,
    },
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
