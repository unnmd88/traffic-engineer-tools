//! An OID recipe produced while planning: complete, or awaiting a site.

use crate::Scn;

use crate::snmp2::{
    SnmpOid,
    objects::{AddressError, UtcTimestamp},
};

/// An OID produced by planning an address: complete, or awaiting a site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlannedOid {
    /// A complete instance OID.
    Ready(SnmpOid),
    /// A UTC instance that still needs its site identifier.
    NeedsSite {
        /// The base OID to which the UTC index will be appended.
        base: SnmpOid,
        /// The selected UTC timestamp.
        timestamp: UtcTimestamp,
    },
}

impl PlannedOid {
    /// Returns whether this OID still needs a site identifier.
    pub(crate) fn needs_site(&self) -> bool {
        matches!(self, Self::NeedsSite { .. })
    }

    /// Completes this OID, using the supplied site identifier for a pending
    /// UTC instance.
    ///
    /// # Errors
    ///
    /// Returns an error if the completed UTC instance OID is invalid.
    pub(crate) fn resolve(&self, scn: &Scn) -> Result<SnmpOid, AddressError> {
        match self {
            Self::Ready(oid) => Ok(oid.clone()),
            Self::NeedsSite { base, timestamp } => build_utc_oid(base, *timestamp, scn),
        }
    }
}

/// Builds a full instance OID from a base OID, a UTC timestamp, and a site identifier.
pub(crate) fn build_utc_oid(
    base: &SnmpOid,
    timestamp: UtcTimestamp,
    scn: &Scn,
) -> Result<SnmpOid, AddressError> {
    validate_utc_base(base, scn.len())?;
    let length = u32::try_from(scn.len())
        .map_err(|_| AddressError::UtcAddressTooLong(base.clone(), scn.len()))?;
    let arcs = base
        .inner()
        .arcs()
        .iter()
        .copied()
        .chain([timestamp.arc(), length])
        .chain(scn.iter_bytes().map(u32::from));
    let oid = oid_from_arcs(arcs);
    oid.validate()?;
    Ok(oid)
}

pub(crate) fn validate_utc_base(base: &SnmpOid, scn_len: usize) -> Result<(), AddressError> {
    base.validate()?;
    let remaining = async_snmp::oid::MAX_OID_LEN.saturating_sub(base.inner().len());
    if scn_len > remaining.saturating_sub(2) {
        return Err(AddressError::UtcAddressTooLong(base.clone(), scn_len));
    }
    Ok(())
}

pub(crate) fn oid_from_arcs(arcs: impl IntoIterator<Item = u32>) -> SnmpOid {
    SnmpOid::new(async_snmp::Oid::new(arcs))
}
