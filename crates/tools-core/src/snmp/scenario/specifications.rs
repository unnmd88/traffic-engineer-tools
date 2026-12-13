use crate::{
    snmp::{
        Community, OidValueDisplayFn, PhaseStep, SnmpValue, SnmpWriteAccess, TargetSpec,
        UtcIndexSpec,
    },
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
    /// Describes a GET for an endpoint or a target with a profile and known SCN.
    pub fn get(
        target: impl Into<TargetSpec>,
        community: impl Into<Community>,
        items: impl IntoIterator<Item: Into<GetItemSpec>>,
    ) -> Self {
        Self {
            target: target.into(),
            operation: Operation::Get {
                community: community.into(),
                items: items.into_iter().map(Into::into).collect(),
            },
        }
    }

    /// Describes a SET for an endpoint or a target with a profile and known SCN.
    pub fn set(
        target: impl Into<TargetSpec>,
        access: impl Into<SnmpWriteAccess>,
        items: impl IntoIterator<Item = SetItemSpec>,
    ) -> Self {
        Self {
            target: target.into(),
            operation: Operation::Set {
                access: access.into(),
                items: items.into_iter().collect(),
            },
        }
    }

    /// Describes a request for one phase using the named controller profile.
    ///
    /// The profile argument replaces any profile on the supplied target.
    /// Planning checks whether the profile supports the phase request.
    pub fn request_phase(
        target: impl Into<TargetSpec>,
        profile: impl Into<String>,
        access: impl Into<SnmpWriteAccess>,
        stage: Stage,
    ) -> Self {
        Self {
            target: target.into().with_profile(profile),
            operation: Operation::RequestPhase {
                access: access.into(),
                stage,
            },
        }
    }

    /// Describes one pass through a timed sequence of phase requests.
    ///
    /// The profile argument replaces any profile on the supplied target.
    /// Planning checks the profile, phases, and durations.
    pub fn phase_cycle(
        target: impl Into<TargetSpec>,
        profile: impl Into<String>,
        access: impl Into<SnmpWriteAccess>,
        steps: impl IntoIterator<Item = PhaseStep>,
    ) -> Self {
        Self {
            target: target.into().with_profile(profile),
            operation: Operation::PhaseCycle {
                access: access.into(),
                steps: steps.into_iter().collect(),
            },
        }
    }
}

/// The scenarios available for one SNMP agent.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Operation {
    /// Read one or more objects. The client can split the GET across packets.
    Get {
        /// The community to send.
        community: Community,
        /// Objects to read, in request order.
        items: Vec<GetItemSpec>,
    },
    /// Write one or more values in a single SET packet.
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

/// The kind of operation represented by a scenario plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OperationKind {
    /// Read a list of objects.
    Get,
    /// Write a list of bindings.
    Set,
    /// Request one phase.
    RequestPhase,
    /// Run one timed phase cycle.
    PhaseCycle,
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

    /// Selects the UTC instance for the target's SCN.
    #[must_use]
    pub fn with_utc_index(mut self, index: UtcIndexSpec) -> Self {
        self.utc_index = Some(index);
        self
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

    /// Selects the UTC instance for the target's SCN.
    #[must_use]
    pub fn with_utc_index(mut self, index: UtcIndexSpec) -> Self {
        self.utc_index = Some(index);
        self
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
