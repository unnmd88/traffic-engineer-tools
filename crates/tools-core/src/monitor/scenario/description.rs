use serde::{Deserialize, Serialize};

use crate::{
    polling::AttemptConfig,
    snmp::{GetItemSpec, SnmpSetValue, request::plan::PlannedOperation},
};

use super::{PollSchedule, ScheduledScenario};

/// A configured GET item, before scenario preparation resolves its final instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SnmpGetItemDescription {
    /// The optional consumer-supplied name.
    pub name: Option<String>,
    /// The requested numeric OID, object name, or alias.
    pub oid: String,
    /// Whether to append an SCN index to a numeric base.
    #[serde(default, skip_serializing_if = "is_false")]
    pub with_scn: bool,
    /// The explicitly supplied UTC timestamp index, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_timestamp: Option<String>,
}

impl SnmpGetItemDescription {
    pub(super) fn from_item(item: &GetItemSpec) -> Self {
        Self {
            name: item.label.clone(),
            oid: item.oid.clone(),
            with_scn: item.utc_index.is_some(),
            utc_timestamp: item
                .utc_index
                .as_ref()
                .and_then(|index| index.timestamp.clone()),
        }
    }
}

/// A configured SET item, before scenario preparation resolves its final instance.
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
    #[serde(default, skip_serializing_if = "is_false")]
    pub with_scn: bool,
    /// The explicitly supplied UTC timestamp index, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_timestamp: Option<String>,
}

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

const fn is_false(value: &bool) -> bool {
    !*value
}

impl From<&ScheduledScenario> for ScenarioDescription {
    fn from(spec: &ScheduledScenario) -> Self {
        let plan = &spec.plan;
        let target = spec.target();
        let profile = plan.profile().map(|profile| profile.name().to_owned());
        let scn = plan.scn.clone();
        let discover_scn = plan.needs_scn();
        let schedule = spec.schedule();
        let attempt = spec.attempt();
        match &plan.operation {
            PlannedOperation::Get { items, .. } => Self::SnmpGet {
                target,
                profile,
                scn,
                discover_scn,
                oids: items
                    .items()
                    .iter()
                    .map(|item| SnmpGetItemDescription::from_item(&item.input))
                    .collect(),
                schedule,
                attempt,
            },
            PlannedOperation::Set { items, .. } => Self::SnmpSet {
                target,
                profile,
                scn,
                discover_scn,
                sets: items
                    .iter()
                    .map(|(_, binding)| {
                        let item = &binding.input;
                        SnmpSetItemDescription {
                            name: item.label.clone(),
                            oid: item.oid.clone(),
                            value: item.value.clone(),
                            with_scn: item.utc_index.is_some(),
                            utc_timestamp: item
                                .utc_index
                                .as_ref()
                                .and_then(|index| index.timestamp.clone()),
                        }
                    })
                    .collect(),
                schedule,
                attempt,
            },
            PlannedOperation::Phase(_) => unreachable!("only GET and SET plans can be scheduled"),
        }
    }
}
