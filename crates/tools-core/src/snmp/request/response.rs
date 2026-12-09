use serde::{Deserialize, Serialize};

use crate::snmp::{ParseError, business_value::BusinessValue, oid::SnmpOid, value::SnmpValue};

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
