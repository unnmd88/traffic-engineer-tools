use crate::{
    snmp::{
        builders::{to_i32, to_stage_u405, to_stage_val_swarco_8stages},
        mib,
        parsers::{
            group_state_potok::group_state_from1_to66_potok_ug405,
            group_state_swarco::parse_swarco_group_state, octet_string_as_utf8_lossy,
            parse_ug405_stage, site_id_ug405_potok, stage_stcip::parse_stcip_stage_swarco,
        },
    },
    snmp2::SnmpValueType,
};

use super::object::{Index, Object};

pub(in crate::snmp2) static UTC_REPLY_GN: Object = Object {
    name: "utcReplyGn",
    base: mib::UTC_REPLY_GN,
    index: Index::Utc,
    syntax: SnmpValueType::OctetString,
    decode: Some(parse_ug405_stage),
    encode: None,
};

pub(in crate::snmp2) static UTC_OPERATION_MODE: Object = Object {
    name: "utcType2OperationMode",
    base: mib::UTC_OPERATION_MODE,
    index: Index::Scalar,
    syntax: SnmpValueType::Integer,
    decode: None,
    encode: Some(to_i32),
};

pub(in crate::snmp2) static UTC_TAKEOVER: Object = Object {
    name: "utcControlTO",
    base: mib::UTC_TAKEOVER,
    index: Index::Utc,
    syntax: SnmpValueType::Integer,
    decode: None,
    encode: Some(to_i32),
};

pub(in crate::snmp2) static UTC_FORCE_STAGE: Object = Object {
    name: "utcControlFn",
    base: mib::UTC_FORCE_STAGE,
    index: Index::Utc,
    syntax: SnmpValueType::OctetString,
    decode: Some(parse_ug405_stage),
    encode: Some(to_stage_u405),
};

pub(in crate::snmp2) static POTOK_SCN: Object = Object {
    name: "utcReplySiteID",
    base: mib::POTOK_SITE_ID,
    index: Index::Scalar,
    syntax: SnmpValueType::OctetString,
    decode: Some(site_id_ug405_potok),
    encode: None,
};

pub(in crate::snmp2) static POTOK_FIRMWARE: Object = Object {
    name: "potokFirmwareVersion",
    base: mib::POTOK_FIRMWARE,
    index: Index::Scalar,
    syntax: SnmpValueType::OctetString,
    decode: Some(octet_string_as_utf8_lossy),
    encode: None,
};

pub(in crate::snmp2) static POTOK_GROUP_STATE: Object = Object {
    name: "potokGroupStateFrom1To66",
    base: mib::POTOK_GROUP_STATE,
    index: Index::Utc,
    syntax: SnmpValueType::OctetString,
    decode: Some(group_state_from1_to66_potok_ug405),
    encode: None,
};

pub(in crate::snmp2) static SWARCO_STAGE: Object = Object {
    name: "swarcoUTCTrafftechPhaseStatus",
    base: mib::SWARCO_STAGE,
    index: Index::Scalar,
    syntax: SnmpValueType::Gauge32,
    decode: Some(parse_stcip_stage_swarco),
    encode: None,
};

pub(in crate::snmp2) static SWARCO_COMMAND: Object = Object {
    name: "swarcoUTCTrafftechPhaseCommand",
    base: mib::SWARCO_COMMAND,
    index: Index::Scalar,
    syntax: SnmpValueType::Gauge32,
    decode: None,
    encode: Some(to_stage_val_swarco_8stages),
};

pub(in crate::snmp2) static SWARCO_GROUP_STATE: Object = Object {
    name: "swarcoUTCSignalGroupState",
    base: mib::SWARCO_GROUP_STATE,
    index: Index::Scalar,
    syntax: SnmpValueType::OctetString,
    decode: Some(parse_swarco_group_state),
    encode: None,
};
