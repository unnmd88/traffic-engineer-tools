use serde::{Deserialize, Serialize};

use crate::snmp::{business_value::BusinessValue, oid::SnmpOid, value::SnmpValue};

/// The raw value and optional decoded value for one GET item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnmpGetSample {
    /// Label from the request item or the profile.
    pub oid_name: Option<String>,
    /// Instance OID returned by the agent.
    pub oid: SnmpOid,
    /// Value decoded by the item's parser, when a parser is available.
    pub value: Option<BusinessValue>,
    /// SNMP value returned by the agent.
    pub raw_value: SnmpValue,
}
