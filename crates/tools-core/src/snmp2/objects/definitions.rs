use crate::{
    snmp::{
        builders::{to_stage_u405, to_stage_val_swarco_8stages},
        mib,
        parsers::{
            group_state_potok::group_state_from1_to66_potok_ug405,
            group_state_swarco::parse_swarco_group_state,
            octet_string_as_utf8_lossy, parse_ug405_stage, site_id_ug405_potok,
            stage_stcip::{parse_signal_ring_stage, parse_stcip_stage_swarco},
        },
    },
    snmp2::SnmpValueType,
};

use super::object::{Object, ObjectAddress};

pub(in crate::snmp2) static UTC_REPLY_GN: Object = Object {
    name: "utcReplyGn",
    address: ObjectAddress::Utc(mib::UTC_REPLY_GN),
    syntax: SnmpValueType::OctetString,
    writable: false,
    decode: Some(parse_ug405_stage),
    encode: None,
};

pub(in crate::snmp2) static UTC_OPERATION_MODE: Object = Object {
    name: "utcType2OperationMode",
    address: ObjectAddress::Scalar(mib::UTC_OPERATION_MODE),
    syntax: SnmpValueType::Integer,
    writable: true,
    decode: None,
    encode: None,
};

pub(in crate::snmp2) static UTC_TAKEOVER: Object = Object {
    name: "utcControlTO",
    address: ObjectAddress::Utc(mib::UTC_TAKEOVER),
    syntax: SnmpValueType::Integer,
    writable: true,
    decode: None,
    encode: None,
};

pub(in crate::snmp2) static UTC_FORCE_STAGE: Object = Object {
    name: "utcControlFn",
    address: ObjectAddress::Utc(mib::UTC_FORCE_STAGE),
    syntax: SnmpValueType::OctetString,
    writable: true,
    decode: Some(parse_ug405_stage),
    encode: Some(to_stage_u405),
};

pub(in crate::snmp2) static POTOK_SCN: Object = Object {
    name: "utcReplySiteID",
    address: ObjectAddress::Scalar(mib::POTOK_SITE_ID),
    syntax: SnmpValueType::OctetString,
    writable: false,
    decode: Some(site_id_ug405_potok),
    encode: None,
};

pub(in crate::snmp2) static POTOK_FIRMWARE: Object = Object {
    name: "potokFirmwareVersion",
    address: ObjectAddress::Scalar(mib::POTOK_FIRMWARE),
    syntax: SnmpValueType::OctetString,
    writable: false,
    decode: Some(octet_string_as_utf8_lossy),
    encode: None,
};

pub(in crate::snmp2) static POTOK_GROUP_STATE: Object = Object {
    name: "potokGroupStateFrom1To66",
    address: ObjectAddress::Utc(mib::POTOK_GROUP_STATE),
    syntax: SnmpValueType::OctetString,
    writable: false,
    decode: Some(group_state_from1_to66_potok_ug405),
    encode: None,
};

pub(in crate::snmp2) static SWARCO_STAGE: Object = Object {
    name: "swarcoUTCTrafftechPhaseStatus",
    address: ObjectAddress::Scalar(mib::SWARCO_STAGE),
    syntax: SnmpValueType::Gauge32,
    writable: false,
    decode: Some(parse_stcip_stage_swarco),
    encode: None,
};

pub(in crate::snmp2) static SWARCO_COMMAND: Object = Object {
    name: "swarcoUTCTrafftechPhaseCommand",
    address: ObjectAddress::Scalar(mib::SWARCO_COMMAND),
    syntax: SnmpValueType::Gauge32,
    writable: true,
    decode: None,
    encode: Some(to_stage_val_swarco_8stages),
};

pub(in crate::snmp2) static SWARCO_GROUP_STATE: Object = Object {
    name: "swarcoUTCSignalGroupState",
    address: ObjectAddress::Scalar(mib::SWARCO_GROUP_STATE),
    syntax: SnmpValueType::OctetString,
    writable: false,
    decode: Some(parse_swarco_group_state),
    encode: None,
};

pub(in crate::snmp2) static SIGNAL_RING_STAGE: Object = Object {
    name: "ring_stage",
    address: ObjectAddress::Ring {
        prefix: mib::SIGNAL_RING_PREFIX,
        suffix: mib::SIGNAL_RING_STAGE_SUFFIX,
    },
    syntax: SnmpValueType::Integer,
    writable: false,
    decode: Some(parse_signal_ring_stage),
    encode: None,
};

pub(in crate::snmp2) static SIGNAL_RING_COUNT: Object = Object {
    name: "ring_count",
    address: ObjectAddress::Scalar(mib::SIGNAL_RING_COUNT),
    syntax: SnmpValueType::Gauge32,
    writable: false,
    decode: None,
    encode: None,
};

pub(in crate::snmp2) static SIGNAL_INTERFACE_VERSION: Object = Object {
    name: "interface_version",
    address: ObjectAddress::Scalar(mib::SIGNAL_INTERFACE_VERSION),
    syntax: SnmpValueType::OctetString,
    writable: false,
    decode: Some(octet_string_as_utf8_lossy),
    encode: None,
};
