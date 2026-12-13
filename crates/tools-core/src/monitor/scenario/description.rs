use serde::{Deserialize, Serialize};

use crate::{
    polling::AttemptConfig,
    snmp::{SnmpSetValue, UtcIndexSpec},
};

use super::{PollSchedule, ScenarioKind, ScheduledScenario, spec::ScenarioImplementation};

/// A serializable scenario description that contains no transport credentials.
///
/// Descriptions record request parameters and omit parser callbacks. They are
/// passive observations.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ScenarioDescription {
    /// A repeating SNMP GET operation.
    #[non_exhaustive]
    SnmpGet {
        /// The configured remote address or hostname.
        target: String,
        /// The name of the selected device profile, if any.
        profile: Option<String>,
        /// The SCN supplied with the request, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scn: Option<String>,
        /// Whether a pending GET item requires SCN discovery during preparation.
        #[serde(default, skip_serializing_if = "is_false")]
        discover_scn: bool,
        /// Requested OID definitions in configuration order.
        oids: Vec<SnmpGetItemDescription>,
        /// The scenario's operation schedule.
        schedule: PollSchedule,
        /// The timeout and retries for each complete operation.
        attempt: AttemptConfig,
    },
    /// A repeating SNMP SET operation.
    #[non_exhaustive]
    SnmpSet {
        /// The configured remote address or hostname.
        target: String,
        /// The name of the selected device profile, if any.
        profile: Option<String>,
        /// The SCN supplied with the request, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scn: Option<String>,
        /// Whether preparation can discover the SCN when required.
        #[serde(default, skip_serializing_if = "is_false")]
        discover_scn: bool,
        /// Requested SET bindings in configuration order.
        sets: Vec<SnmpSetItemDescription>,
        /// The scenario's operation schedule.
        schedule: PollSchedule,
        /// The timeout and retries for each complete operation.
        attempt: AttemptConfig,
    },
}

impl ScenarioDescription {
    /// Identifies the catalog entry described by these parameters.
    pub const fn kind(&self) -> ScenarioKind {
        match self {
            Self::SnmpGet { .. } => ScenarioKind::SnmpGet,
            Self::SnmpSet { .. } => ScenarioKind::SnmpSet,
        }
    }
}

/// A configured GET item, before preparation resolves its final instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SnmpGetItemDescription {
    /// The optional consumer-supplied name.
    pub name: Option<String>,
    /// The requested numeric OID, object name, or alias.
    pub oid: String,
    /// Whether to append an SCN index to a numeric base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_scn: bool,
    /// The explicitly supplied UTC timestamp index, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_timestamp: Option<String>,
}

/// A configured SET item, before preparation resolves its final instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SnmpSetItemDescription {
    /// The optional consumer-supplied name.
    pub name: Option<String>,
    /// The requested numeric OID, object name, or alias.
    pub oid: String,
    /// The explicit SNMP value or text for the profile encoder.
    pub value: SnmpSetValue,
    /// Whether to append an SCN index to a numeric base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_scn: bool,
    /// The explicitly supplied UTC timestamp index, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_timestamp: Option<String>,
}

impl From<&ScheduledScenario> for ScenarioDescription {
    fn from(spec: &ScheduledScenario) -> Self {
        match &spec.implementation {
            ScenarioImplementation::SnmpGet(poll) => {
                let plan = &poll.plan;
                let oids = plan
                    .items()
                    .iter()
                    .map(|item| {
                        let input = item.input();
                        SnmpGetItemDescription {
                            name: input.label.clone(),
                            oid: input.oid.clone(),
                            with_scn: input.utc_index.is_some(),
                            utc_timestamp: input
                                .utc_index
                                .as_ref()
                                .and_then(UtcIndexSpec::explicit_wire_timestamp),
                        }
                    })
                    .collect();
                Self::SnmpGet {
                    target: plan.target().to_string(),
                    profile: plan.profile().map(|profile| profile.name().to_owned()),
                    scn: plan.scn().map(ToString::to_string),
                    discover_scn: plan.can_discover_scn(),
                    oids,
                    schedule: poll.schedule,
                    attempt: poll.attempt,
                }
            }
            ScenarioImplementation::SnmpSet(poll) => {
                let plan = &poll.plan;
                let sets = plan
                    .inputs()
                    .map(|input| SnmpSetItemDescription {
                        name: input.label.clone(),
                        oid: input.oid.clone(),
                        value: input.value.clone(),
                        with_scn: input.utc_index.is_some(),
                        utc_timestamp: input
                            .utc_index
                            .as_ref()
                            .and_then(UtcIndexSpec::explicit_wire_timestamp),
                    })
                    .collect();
                Self::SnmpSet {
                    target: plan.target().to_string(),
                    profile: plan.profile().map(|profile| profile.name().to_owned()),
                    scn: plan.scn().map(ToString::to_string),
                    discover_scn: plan.can_discover_scn(),
                    sets,
                    schedule: poll.schedule,
                    attempt: poll.attempt,
                }
            }
        }
    }
}

const fn is_false(value: &bool) -> bool {
    !*value
}
