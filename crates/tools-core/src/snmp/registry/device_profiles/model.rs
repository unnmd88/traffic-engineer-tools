use async_snmp::Oid;
use chrono::{NaiveTime, Timelike};

use crate::{
    Scn,
    snmp::{
        SnmpInputError, SnmpOid, SnmpValueType, builders::OidValueBuilderFn,
        parsers::OidValueDisplayFn,
    },
};

use super::{PhaseProcedure, profiles::DEVICE_PROFILES};

/// A built-in device's SNMP object catalog and supported operations.
#[derive(derive_more::Debug)]
pub struct DeviceProfile {
    pub(super) name: &'static str,
    #[debug(skip)]
    pub(in crate::snmp) objects: &'static [&'static ProfileObject],
    #[debug(skip)]
    pub(in crate::snmp) scn: Option<&'static ScnSupport>,
    #[debug(skip)]
    pub(in crate::snmp) phase_control: Option<PhaseProcedure<&'static ProfileObject>>,
}

pub(in crate::snmp) struct ProfileObject {
    pub mib_name: Option<&'static str>,
    pub aliases: &'static [&'static str],
    #[allow(
        dead_code,
        reason = "The object retains its MIB description for reference"
    )]
    pub description: &'static str,
    pub address: Address,
    #[allow(dead_code, reason = "The declared SNMP syntax documents the object")]
    pub syntax: SnmpValueType,
    pub read: Option<ReadSpec>,
    pub write: Option<WriteSpec>,
}

#[derive(Clone, Copy)]
pub(in crate::snmp) enum Address {
    Scalar {
        base: &'static [u32],
    },
    Fixed {
        base: &'static [u32],
        index: u32,
    },
    WithScn {
        base: &'static [u32],
    },
    SingleArc {
        prefix: &'static [u32],
        suffix: &'static [u32],
    },
}

pub(in crate::snmp) struct ScnSupport {
    pub index: ScnIndex,
    pub discovery: Option<ScnDiscovery>,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::snmp) enum ScnIndex {
    UtcNow,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::snmp) struct UtcTimestamp(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::snmp) enum ScnDiscovery {
    GetValue { base: &'static [u32], index: u32 },
    GetNextIndex { column: &'static [u32] },
}

#[derive(Clone, Copy)]
pub(in crate::snmp) struct ReadSpec {
    pub interpret: Option<OidValueDisplayFn>,
}

pub(in crate::snmp) struct WriteSpec {
    pub encode_text: OidValueBuilderFn,
}

impl DeviceProfile {
    /// Looks up a built-in profile by name, ignoring case and surrounding whitespace.
    pub fn by_name(name: &str) -> Option<&'static Self> {
        let name = name.trim();
        DEVICE_PROFILES
            .iter()
            .copied()
            .find(|profile| profile.name.eq_ignore_ascii_case(name))
    }

    /// Returns the canonical name used in configuration and scenario descriptions.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the supplied numeric OID or resolves an object name to its base OID.
    ///
    /// To request an instance by name, supply the name to [`crate::snmp::GetItemSpec::new`]
    /// or [`crate::snmp::SetItemSpec::new`].
    ///
    /// # Errors
    ///
    /// Returns an error if a numeric OID is invalid or the profile has no matching name.
    pub fn resolve_oid(&self, raw: &str) -> Result<SnmpOid, SnmpInputError> {
        let raw = raw.trim();
        if SnmpOid::looks_numeric(raw) {
            return SnmpOid::parse(raw);
        }

        self.find_object(raw)?
            .base_oid()
            .ok_or_else(|| SnmpInputError::oid(raw, "object requires an explicit instance OID"))
    }

    pub(in crate::snmp) fn find_object(
        &self,
        name: &str,
    ) -> Result<&'static ProfileObject, SnmpInputError> {
        self.find(name)
            .ok_or_else(|| SnmpInputError::oid(name, "unknown profile object or alias"))
    }

    pub(in crate::snmp) fn find(&self, name: &str) -> Option<&'static ProfileObject> {
        let name = name.trim();
        let alias = name.to_lowercase().replace([' ', '-'], "_");
        self.objects.iter().copied().find(|object| {
            object
                .mib_name
                .is_some_and(|mib_name| mib_name.eq_ignore_ascii_case(name))
                || object
                    .aliases
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(&alias))
        })
    }

    pub(in crate::snmp) fn find_base(&self, oid: &SnmpOid) -> Option<&'static ProfileObject> {
        self.objects
            .iter()
            .copied()
            .find(|object| object.address.base() == Some(oid.inner().arcs()))
    }

    pub(in crate::snmp) fn find_instance(&self, oid: &SnmpOid) -> Option<&'static ProfileObject> {
        let arcs = oid.inner().arcs();
        self.objects
            .iter()
            .copied()
            .filter_map(|object| {
                let rank = match object.address {
                    Address::Scalar { base } => {
                        (arcs.strip_prefix(base)? == [0]).then_some((true, base.len()))
                    }
                    Address::Fixed { base, index } => {
                        (arcs.strip_prefix(base)? == [index]).then_some((true, base.len()))
                    }
                    Address::WithScn { base } => {
                        let index = arcs.strip_prefix(base)?;
                        self.scn
                            .is_some_and(|support| {
                                support.index.decode(&oid_from_arcs(index)).is_ok()
                            })
                            .then_some((false, base.len()))
                    }
                    Address::SingleArc { prefix, suffix } => {
                        let (_, tail) = arcs.strip_prefix(prefix)?.split_first()?;
                        (tail == suffix).then_some((false, prefix.len() + suffix.len()))
                    }
                }?;
                Some((object, rank))
            })
            // Exact instances take precedence, followed by the most specific pattern.
            .max_by_key(|(_, rank)| *rank)
            .map(|(object, _)| object)
    }
}

impl ProfileObject {
    pub(in crate::snmp) fn base_oid(&self) -> Option<SnmpOid> {
        self.address.base().map(oid_from_arcs)
    }
}

impl Address {
    fn base(self) -> Option<&'static [u32]> {
        match self {
            Self::Scalar { base } | Self::Fixed { base, .. } | Self::WithScn { base } => Some(base),
            Self::SingleArc { .. } => None,
        }
    }
}

impl ScnIndex {
    pub(in crate::snmp) fn decode(self, index: &SnmpOid) -> Result<Scn, crate::scn::ScnError> {
        match self {
            Self::UtcNow => {
                let Some((&timestamp, suffix)) = index.inner().arcs().split_first() else {
                    return Err(crate::scn::ScnError::InvalidFormat);
                };
                if UtcTimestamp::new(timestamp).is_none() {
                    return Err(crate::scn::ScnError::InvalidFormat);
                }
                Scn::from_scn_index(&oid_from_arcs(suffix).to_string())
            }
        }
    }
}

impl UtcTimestamp {
    pub(in crate::snmp) const NOW: Self = Self(1);

    fn new(index: u32) -> Option<Self> {
        // UTMC-TS004.006 defines UTCType2TimeStamp as seconds of day plus two.
        (1..=86401).contains(&index).then_some(Self(index))
    }

    pub(in crate::snmp) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.contains(':') {
            let time = NaiveTime::parse_from_str(text, "%H:%M:%S").ok()?;
            // Chrono represents a leap second using nanoseconds beyond the ordinary range.
            return (time.nanosecond() == 0).then(|| Self(time.num_seconds_from_midnight() + 2));
        }
        Self::new(text.parse().ok()?)
    }

    pub(in crate::snmp) const fn index(self) -> u32 {
        self.0
    }

    pub(in crate::snmp) fn encode(self, scn: &Scn) -> Result<SnmpOid, &'static str> {
        let len = u32::try_from(scn.as_bytes().len())
            .map_err(|_| "SCN is too long to encode as an OID index")?;
        let arcs = [self.0, len]
            .into_iter()
            .chain(scn.iter_bytes().map(u32::from));
        Ok(SnmpOid::new(Oid::new(arcs)))
    }
}

pub(in crate::snmp) fn oid_from_arcs(arcs: &[u32]) -> SnmpOid {
    SnmpOid::new(Oid::new(arcs.iter().copied()))
}
