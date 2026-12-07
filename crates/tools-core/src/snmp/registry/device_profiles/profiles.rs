use super::model::{
    Address, DeviceProfile, ProfileObject, ReadSpec, ScnDiscovery, ScnIndex, ScnSupport, WriteSpec,
};
use super::phase::PhaseProcedure;
use crate::snmp::{
    ParseError, SnmpProfile, SnmpValue, SnmpValueType,
    builders::{swarco_stage_value, to_i32, to_stage_u405, to_stage_val_swarco_8stages},
    parsers::{
        group_state_potok::group_state_from1_to66_potok_ug405,
        group_state_swarco::parse_swarco_group_state,
        octet_string_as_utf8_lossy, parse_ug405_stage, site_id_ug405_potok,
        stage_stcip::{parse_signal_ring_stage, parse_stcip_stage_potok, parse_stcip_stage_swarco},
    },
};

const STAGE_ALIASES: &[&str] = &["stage", "фаза", "current_stage"];
const SET_STAGE_ALIASES: &[&str] = &["set_stage", "set_phase", "force_stage", "phase_command"];

const UTC_REPLY_GN: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 3];
const POTOK_SITE_ID: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 2];
const POTOK_SITE_ID_INDEX: u32 = 0;

static UG405_STAGE: ProfileObject = ProfileObject {
    mib_name: Some("utcReplyGn"),
    aliases: STAGE_ALIASES,
    description: "Condition 1 confirms that a particular stage, or phase if specified is running.\nG1 and G2 shall normally be returned simultaneously to indicate that one of the following has occurred:\na) the mains supply to the signal aspects is off;\nb) manual method of traffic control is either in operation or requested;\nc) The traffic controller is switched off;\nd) The traffic controller has failed or shut down due to a fault;\ne) The interface between the OTU and the controller has been disconnected.",
    address: Address::WithScn { base: UTC_REPLY_GN },
    syntax: SnmpValueType::OctetString,
    read: Some(ReadSpec {
        interpret: Some(parse_ug405_stage),
    }),
    write: None,
};

static UG405_MODE: ProfileObject = ProfileObject {
    mib_name: Some("utcType2OperationMode"),
    aliases: &["operation mode", "operation_mode", "mode", "opmode"],
    description: "Tells the Outstation what mode to operate in;\ntells the Instation the current mode of the Outstation.\nThe Outstation will only accept changes to the next greater or any lesser value\ni.e. standalone to monitor or monitor to utccontrol the outstation must\nreject (as bad value?) requests that increment the value by more than 1.\nIn standalone mode all output bits are set to zero. Reply bits are not sent but can be polled.\nIn monitor mode all output bits are set to zero. The OTU sends inform requests to the Instation as defined elsewhere within this MIB.\nIn utccontrol mode inform requests are sent as in monitor mode and output bits are controlled by an external system.",
    address: Address::Scalar {
        base: &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 4, 1],
    },
    syntax: SnmpValueType::Integer,
    read: Some(ReadSpec { interpret: None }),
    write: Some(WriteSpec {
        encode_text: to_i32,
    }),
};

static UG405_TAKE_OVER: ProfileObject = ProfileObject {
    mib_name: Some("utcControlTO"),
    aliases: &["to", "to_bit"],
    description: "This facility shall allow control to be accepted from a remote source.\nWhile the TO bit is set to logic 0 (inactive condition) the controller\nshall ignore the control bits specified in an associated works specification.\nWhere an ancillary MOVA unit is specified and control is via the UTC\ninterface, control shall only be operational when the Take Over bit\n(logic condition 1) is present",
    address: Address::WithScn {
        base: &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 4, 2, 1, 15],
    },
    syntax: SnmpValueType::Integer,
    read: Some(ReadSpec { interpret: None }),
    write: Some(WriteSpec {
        encode_text: to_i32,
    }),
};

pub(in crate::snmp) static UG405_FORCE_STAGE: ProfileObject = ProfileObject {
    mib_name: Some("utcControlFn"),
    aliases: SET_STAGE_ALIASES,
    description: "Condition 1 shall force the controller to make an immediate change to the selected stage or shall hold a selected stage subject to the following conditions:\na) if the selected stage does not have rightofway then condition 1 on the force bit for that stage, and no other, shall cause a forced change to that stage provided that a demand exists or is assumed to exist for the stage;\nb) if the controller is in an intergreen or a minimum green period, the change to the selected stage shall be deferred until the expiry of the minimum green period, provided that the force condition still exists;\nc) if the selected stage has already appeared, condition 1 on the force bit for that stage shall reset the phase maximum timers and hold that stage for so long as the condition 1 is received, provided that gap changes to another demanded stage are prevented by vehicle extensions (e.g. either by control demand signals or from local detectors).",
    address: Address::WithScn {
        base: &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 4, 2, 1, 5],
    },
    syntax: SnmpValueType::OctetString,
    read: Some(ReadSpec {
        interpret: Some(parse_ug405_stage),
    }),
    write: Some(WriteSpec {
        encode_text: to_stage_u405,
    }),
};

static POTOK_SCN: ProfileObject = ProfileObject {
    mib_name: Some("utcReplySiteID"),
    aliases: &["scn"],
    description: "Identifies which, of possibly several, equipment at this site the\nobject should be applied to. The format is a Free Text ASCII String\nTypically this could be an SCN, IP address, or a number. Potok use only index 0",
    address: Address::Fixed {
        base: POTOK_SITE_ID,
        index: POTOK_SITE_ID_INDEX,
    },
    syntax: SnmpValueType::OctetString,
    read: Some(ReadSpec {
        interpret: Some(site_id_ug405_potok),
    }),
    write: None,
};

static POTOK_FIRMWARE: ProfileObject = ProfileObject {
    mib_name: Some("potokFirmwareVersion"),
    aliases: &["firmware", "прошивка"],
    description: "Получение версии.",
    address: Address::Scalar {
        base: &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 1, 2],
    },
    syntax: SnmpValueType::OctetString,
    read: Some(ReadSpec {
        interpret: Some(octet_string_as_utf8_lossy),
    }),
    write: None,
};

static POTOK_GROUP_STATE: ProfileObject = ProfileObject {
    mib_name: Some("potokGroupStateFrom1To66"),
    aliases: &["groups", "groups_state", "group_state"],
    description: "Возвращает байтовое значение
сигнальных групп с 1 по 65.
Позиция байта отвечает за номер
сигнальной группы.
Соответствие цветов байтам:
OFF
 = 0
RED_AMBER
 = 1
RED
 = 2
GREEN
 = 3
GREEN_FLASH
 = 4
AMBER
 = 5
AMBER_FLASH
 = 6
ARROW_RED_AMBER = 7
ARROW_RED
 = 8
ARROW_GREEN
 = 9
ARROW_GREEN_FLASH = 10
ARROW_AMBER
 = 11
ARROW_FLASH_RED_AMBER = 13
ARROW_FLASH_RED
 = 14
ARROW_FLASH_GREEN
 = 15
ARROW_FLASH_GREEN_FLASH = 16
ARROW_FLASH_AMBER
 = 17
ARROW
 = 21
ARROW_FLASH
 = 22",
    address: Address::WithScn {
        base: &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 3, 2, 1],
    },
    syntax: SnmpValueType::OctetString,
    read: Some(ReadSpec {
        interpret: Some(group_state_from1_to66_potok_ug405),
    }),
    write: None,
};

const SWARCO_STAGE: ProfileObject = ProfileObject {
    mib_name: Some("swarcoUTCTrafftechPhaseStatus"),
    aliases: STAGE_ALIASES,
    description: "Current phase",
    address: Address::Scalar {
        base: &[1, 3, 6, 1, 4, 1, 1618, 3, 7, 2, 11, 2],
    },
    syntax: SnmpValueType::Unsigned32,
    read: Some(ReadSpec {
        interpret: Some(parse_stcip_stage_swarco),
    }),
    write: None,
};

static POTOK_S_STAGE: ProfileObject = ProfileObject {
    read: Some(ReadSpec {
        interpret: Some(parse_stcip_stage_potok),
    }),
    ..SWARCO_STAGE
};

static SWARCO_PHASE_COMMAND: ProfileObject = ProfileObject {
    mib_name: Some("swarcoUTCTrafftechPhaseCommand"),
    aliases: SET_STAGE_ALIASES,
    description: "Commands the controller to go to the specified phase.\nA phase of 0 means no phase commanded.",
    address: Address::Scalar {
        base: &[1, 3, 6, 1, 4, 1, 1618, 3, 7, 2, 11, 1],
    },
    syntax: SnmpValueType::Unsigned32,
    read: Some(ReadSpec { interpret: None }),
    write: Some(WriteSpec {
        encode_text: to_stage_val_swarco_8stages,
    }),
};

static SWARCO_GROUP_STATE: ProfileObject = ProfileObject {
    mib_name: Some("swarcoUTCSignalGroupState"),
    aliases: &["groups", "groups_state", "group_state"],
    description: "Current signal group states, with one byte per group.",
    address: Address::Scalar {
        base: &[1, 3, 6, 1, 4, 1, 1618, 3, 5, 2, 1, 6],
    },
    syntax: SnmpValueType::OctetString,
    read: Some(ReadSpec {
        interpret: Some(parse_swarco_group_state),
    }),
    write: None,
};

static PEEK_UG405: DeviceProfile = DeviceProfile {
    objects: &[
        &UG405_STAGE,
        &UG405_MODE,
        &UG405_TAKE_OVER,
        &UG405_FORCE_STAGE,
    ],
    scn: Some(&ScnSupport {
        index: ScnIndex::UtcNow,
        discovery: Some(ScnDiscovery::GetNextIndex {
            column: UTC_REPLY_GN,
        }),
    }),
    phase_control: Some(ug405_phase_control(true)),
};

static POTOK_UG405: DeviceProfile = DeviceProfile {
    objects: &[
        &UG405_STAGE,
        &UG405_MODE,
        &UG405_TAKE_OVER,
        &UG405_FORCE_STAGE,
        &POTOK_SCN,
        &POTOK_FIRMWARE,
        &POTOK_GROUP_STATE,
    ],
    scn: Some(&ScnSupport {
        index: ScnIndex::UtcNow,
        discovery: Some(ScnDiscovery::GetValue {
            base: POTOK_SITE_ID,
            index: POTOK_SITE_ID_INDEX,
        }),
    }),
    phase_control: Some(ug405_phase_control(false)),
};

const fn ug405_phase_control(check_operation_mode: bool) -> PhaseProcedure<&'static ProfileObject> {
    PhaseProcedure::Ug405 {
        command: &UG405_FORCE_STAGE,
        operation_mode: &UG405_MODE,
        take_over: &UG405_TAKE_OVER,
        check_operation_mode,
    }
}

static SWARCO: DeviceProfile = DeviceProfile {
    objects: &[&SWARCO_STAGE, &SWARCO_PHASE_COMMAND, &SWARCO_GROUP_STATE],
    scn: None,
    phase_control: Some(PhaseProcedure::Direct {
        command: &SWARCO_PHASE_COMMAND,
        encode: encode_swarco_phase,
    }),
};

fn encode_swarco_phase(stage: u32) -> Result<SnmpValue, ParseError> {
    if stage == 0 {
        return Err(ParseError::InvalidValue {
            value: stage.to_string(),
            reason: "stage 0 clears the Swarco phase command".to_string(),
        });
    }
    swarco_stage_value(stage)
}

static POTOK_S: DeviceProfile = DeviceProfile {
    objects: &[&POTOK_S_STAGE],
    scn: None,
    phase_control: None,
};

static SIGNAL_RING_STAGE: ProfileObject = ProfileObject {
    mib_name: None,
    aliases: &[],
    description: "Current phase within the addressed ring",
    address: Address::SingleArc {
        prefix: &[1, 3, 6, 1, 4, 1, 54182, 6, 6, 2],
        suffix: &[3, 7, 2, 11, 2, 0],
    },
    syntax: SnmpValueType::Integer,
    read: Some(ReadSpec {
        interpret: Some(parse_signal_ring_stage),
    }),
    write: None,
};

static SIGNAL_INTERFACE_VERSION: ProfileObject = ProfileObject {
    mib_name: None,
    aliases: &[],
    description: "Interface module version",
    address: Address::Scalar {
        base: &[1, 3, 6, 1, 4, 1, 54182, 7, 2, 1, 2],
    },
    syntax: SnmpValueType::OctetString,
    read: Some(ReadSpec {
        interpret: Some(octet_string_as_utf8_lossy),
    }),
    write: None,
};

static SIGNAL_SXTP: DeviceProfile = DeviceProfile {
    objects: &[&SIGNAL_RING_STAGE, &SIGNAL_INTERFACE_VERSION],
    scn: None,
    phase_control: None,
};

pub(in crate::snmp) fn builtin_profile(id: SnmpProfile) -> Option<&'static DeviceProfile> {
    match id {
        SnmpProfile::PeekUg405 => Some(&PEEK_UG405),
        SnmpProfile::PotokUg405 => Some(&POTOK_UG405),
        SnmpProfile::Swarco => Some(&SWARCO),
        SnmpProfile::PotokS => Some(&POTOK_S),
        SnmpProfile::SignalSxtp => Some(&SIGNAL_SXTP),
        SnmpProfile::PotokUtmc => None,
    }
}
