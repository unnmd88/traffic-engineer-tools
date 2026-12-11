use serde::{Deserialize, Serialize};

use crate::{polling::AttemptConfig, snmp::OperationDescription};

pub use crate::snmp::{SnmpGetItemDescription, SnmpSetItemDescription};

use super::{PollSchedule, ScheduledScenario};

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
        let crate::snmp::ScenarioDescription {
            target,
            profile,
            scn,
            discover_scn,
            operation,
        } = spec.plan.description();
        let schedule = spec.schedule();
        let attempt = spec.attempt();
        match operation {
            OperationDescription::Get(oids) => Self::SnmpGet {
                target,
                profile,
                scn,
                discover_scn,
                oids,
                schedule,
                attempt,
            },
            OperationDescription::Set(sets) => Self::SnmpSet {
                target,
                profile,
                scn,
                discover_scn,
                sets,
                schedule,
                attempt,
            },
            _ => unreachable!("only GET and SET plans can be scheduled"),
        }
    }
}
