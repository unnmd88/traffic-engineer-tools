use super::SnmpOid;

pub(super) mod device_profiles;

/// Base OID used to identify UG405 phase commands in Potok's agent log.
pub(crate) fn ug405_force_stage_oid() -> SnmpOid {
    device_profiles::UG405_FORCE_STAGE
        .base_oid()
        .expect("UG405 force stage has a base OID")
}
