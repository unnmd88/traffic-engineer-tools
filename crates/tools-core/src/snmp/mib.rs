//! Base OIDs shared by the two SNMP APIs during the standalone API evaluation.

pub(crate) const UTC_REPLY_GN: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 3];
pub(crate) const UTC_OPERATION_MODE: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 4, 1];
pub(crate) const UTC_TAKEOVER: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 4, 2, 1, 15];
pub(crate) const UTC_FORCE_STAGE: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 4, 2, 1, 5];

pub(crate) const POTOK_SITE_ID: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 2];
pub(crate) const POTOK_FIRMWARE: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 1, 2];
pub(crate) const POTOK_GROUP_STATE: &[u32] = &[1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 3, 2, 1];

pub(crate) const SWARCO_STAGE: &[u32] = &[1, 3, 6, 1, 4, 1, 1618, 3, 7, 2, 11, 2];
pub(crate) const SWARCO_COMMAND: &[u32] = &[1, 3, 6, 1, 4, 1, 1618, 3, 7, 2, 11, 1];
pub(crate) const SWARCO_GROUP_STATE: &[u32] = &[1, 3, 6, 1, 4, 1, 1618, 3, 5, 2, 1, 6];

pub(crate) const SIGNAL_RING_PREFIX: &[u32] = &[1, 3, 6, 1, 4, 1, 54182, 6, 6, 2];
pub(crate) const SIGNAL_RING_STAGE_SUFFIX: &[u32] = &[3, 7, 2, 11, 2, 0];
pub(crate) const SIGNAL_RING_COUNT: &[u32] = &[1, 3, 6, 1, 4, 1, 54182, 6, 6, 1, 1];
pub(crate) const SIGNAL_INTERFACE_VERSION: &[u32] = &[1, 3, 6, 1, 4, 1, 54182, 7, 2, 1, 2];
