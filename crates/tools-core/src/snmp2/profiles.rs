//! Built-in profiles for Potok UG405 and Swarco.

use super::{
    objects::{Object, definitions::*},
    phase::{POTOK_PHASE, PhaseProcedure, SWARCO_PHASE},
};

/// A device's named objects and supported SNMP procedures.
#[derive(Debug)]
pub struct DeviceProfile {
    name: &'static str,
    objects: &'static [ProfileObject],
    pub(super) scn_source: Option<&'static Object>,
    pub(super) phase: Option<&'static PhaseProcedure>,
}

#[derive(Debug)]
struct ProfileObject {
    object: &'static Object,
    aliases: &'static [&'static str],
}

impl DeviceProfile {
    /// Returns the canonical profile name.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Lists the objects provided by this profile.
    pub fn objects(&self) -> impl ExactSizeIterator<Item = &'static Object> {
        self.objects.iter().map(|entry| entry.object)
    }

    /// Looks up a canonical name or alias, ignoring ASCII case and surrounding whitespace.
    pub fn object(&self, name: &str) -> Option<&'static Object> {
        let name = name.trim();
        self.objects
            .iter()
            .find(|entry| {
                name.eq_ignore_ascii_case(entry.object.name())
                    || entry
                        .aliases
                        .iter()
                        .any(|alias| name.eq_ignore_ascii_case(alias))
            })
            .map(|entry| entry.object)
    }

    /// Returns whether preparation can read the SCN from this profile's agent.
    pub const fn supports_scn_discovery(&self) -> bool {
        self.scn_source.is_some()
    }

    /// Returns whether the profile provides a phase request procedure.
    pub const fn supports_phase_requests(&self) -> bool {
        self.phase.is_some()
    }
}

const STAGE: &[&str] = &["stage", "фаза", "current_stage"];
const SET_STAGE: &[&str] = &["set_stage", "set_phase", "force_stage", "phase_command"];
const GROUPS: &[&str] = &["groups", "groups_state", "group_state"];

/// Potok controller using the UG405 object set.
pub static POTOK_UG405: DeviceProfile = DeviceProfile {
    name: "potok_ug405",
    objects: &[
        ProfileObject {
            object: &UTC_REPLY_GN,
            aliases: STAGE,
        },
        ProfileObject {
            object: &UTC_OPERATION_MODE,
            aliases: &["operation mode", "operation_mode", "mode", "opmode"],
        },
        ProfileObject {
            object: &UTC_TAKEOVER,
            aliases: &["to", "to_bit"],
        },
        ProfileObject {
            object: &UTC_FORCE_STAGE,
            aliases: SET_STAGE,
        },
        ProfileObject {
            object: &POTOK_SCN,
            aliases: &["scn"],
        },
        ProfileObject {
            object: &POTOK_FIRMWARE,
            aliases: &["firmware", "прошивка"],
        },
        ProfileObject {
            object: &POTOK_GROUP_STATE,
            aliases: GROUPS,
        },
    ],
    scn_source: Some(&POTOK_SCN),
    phase: Some(&POTOK_PHASE),
};

/// Swarco controller using STCIP.
pub static SWARCO: DeviceProfile = DeviceProfile {
    name: "swarco",
    objects: &[
        ProfileObject {
            object: &SWARCO_STAGE,
            aliases: STAGE,
        },
        ProfileObject {
            object: &SWARCO_COMMAND,
            aliases: SET_STAGE,
        },
        ProfileObject {
            object: &SWARCO_GROUP_STATE,
            aliases: GROUPS,
        },
    ],
    scn_source: None,
    phase: Some(&SWARCO_PHASE),
};

static PROFILES: &[&DeviceProfile] = &[&POTOK_UG405, &SWARCO];

/// Lists the built-in device profiles.
pub const fn catalog() -> &'static [&'static DeviceProfile] {
    PROFILES
}

/// Looks up a built-in profile by its canonical name.
pub fn find(name: &str) -> Option<&'static DeviceProfile> {
    let name = name.trim();
    catalog()
        .iter()
        .copied()
        .find(|profile| name.eq_ignore_ascii_case(profile.name()))
}
