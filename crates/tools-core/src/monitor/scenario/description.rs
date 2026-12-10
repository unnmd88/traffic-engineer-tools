use serde::{Deserialize, Serialize};

use crate::{
    polling::AttemptConfig,
    snmp::{ScnSource, SnmpSetValue, SnmpTarget},
};

use super::{PollSchedule, ScenarioSpec};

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

fn scn_description(target: &SnmpTarget) -> (Option<String>, bool) {
    match target.scn_source() {
        Some(ScnSource::Known(scn)) => (Some(scn.as_str().to_owned()), false),
        Some(ScnSource::Discover) => (None, true),
        None => (None, false),
    }
}

const fn is_false(value: &bool) -> bool {
    !*value
}

impl From<&ScenarioSpec> for ScenarioDescription {
    fn from(spec: &ScenarioSpec) -> Self {
        match spec {
            ScenarioSpec::SnmpGet(spec) => {
                let request = &spec.request;
                Self::SnmpGet {
                    target: spec.address.to_string(),
                    profile: spec.plan.profile().map(|profile| profile.name().to_owned()),
                    scn: request.scn.clone(),
                    discover_scn: spec.plan.needs_scn(),
                    oids: request
                        .items
                        .iter()
                        .map(|item| SnmpGetItemDescription {
                            name: item.label.clone(),
                            oid: item.oid.clone(),
                            with_scn: item.utc_index.is_some(),
                            utc_timestamp: item
                                .utc_index
                                .as_ref()
                                .and_then(|index| index.timestamp.clone()),
                        })
                        .collect(),
                    schedule: spec.schedule(),
                    attempt: spec.attempt(),
                }
            }
            ScenarioSpec::SnmpSet(spec) => {
                let request = &spec.request;
                let target = request.target();
                let (scn, discover_scn) = scn_description(target);
                Self::SnmpSet {
                    target: target.address().to_string(),
                    profile: target.profile().map(|profile| profile.name().to_owned()),
                    scn,
                    discover_scn,
                    sets: request
                        .sets()
                        .map(|item| SnmpSetItemDescription {
                            name: item.name.clone(),
                            oid: item.target.input(),
                            value: item.value.clone(),
                            with_scn: item.target.requires_scn_index(),
                        })
                        .collect(),
                    schedule: spec.schedule(),
                    attempt: spec.attempt(),
                }
            }
        }
    }
}
