use serde::{Deserialize, Serialize};

use crate::snmp::{ParseError, business_value::BusinessValue, oid::SnmpOid, value::SnmpValue};
use crate::stage::Stage;

/// The result of executing one pass of a declarative SNMP scenario.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ScenarioOutcome {
    /// The values returned by a GET, in request order.
    Get(Vec<SnmpGetSample>),
    /// The agent acknowledged the SET.
    SetAcknowledged,
    /// The controller acknowledged the phase command. The active phase can be read separately.
    PhaseAcknowledged {
        /// The phase requested by the command.
        stage: Stage,
    },
    /// All phase commands were acknowledged and their configured waits elapsed.
    PhaseCycleCompleted,
}

/// An OID and value pair returned by an SNMP exchange.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnmpVarbind {
    /// The OID reported by the agent.
    pub oid: SnmpOid,
    /// The raw SNMP value.
    pub value: SnmpValue,
}

/// The raw value and optional decoded value for one GET item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnmpGetSample {
    /// Label from the request item or the profile.
    pub oid_name: Option<String>,
    /// Instance OID returned by the agent.
    pub oid: SnmpOid,
    /// Value successfully decoded by the item's parser.
    pub value: Option<BusinessValue>,
    /// Why the item's parser failed. Both fields are empty when no parser ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decode_error: Option<Box<ParseError>>,
    /// SNMP value returned by the agent.
    pub raw_value: SnmpValue,
}
