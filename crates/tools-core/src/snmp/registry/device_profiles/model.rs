use async_snmp::Oid;

use crate::{
    Scn,
    snmp::{
        SnmpError, SnmpOid, SnmpValueType, builders::OidValueBuilderFn, parsers::OidValueDisplayFn,
    },
};

use super::PhaseProcedure;

pub(in crate::snmp) struct DeviceProfile {
    pub objects: &'static [&'static ProfileObject],
    pub scn: Option<&'static ScnSupport>,
    pub phase_control: Option<PhaseProcedure<&'static ProfileObject>>,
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
    pub(in crate::snmp) fn encode(self, scn: &Scn) -> Result<SnmpOid, SnmpError> {
        match self {
            // These arcs form an index relative to the object OID.
            Self::UtcNow => Oid::parse(&scn.to_utc_index())
                .map(SnmpOid::new)
                .map_err(|error| SnmpError::ResolveOid(error.to_string())),
        }
    }

    pub(in crate::snmp) fn decode(self, index: &SnmpOid) -> Result<Scn, crate::scn::ScnError> {
        match self {
            Self::UtcNow => Scn::from_utc_index(&index.to_string()),
        }
    }
}

pub(in crate::snmp) fn oid_from_arcs(arcs: &[u32]) -> SnmpOid {
    SnmpOid::new(Oid::new(arcs.iter().copied()))
}
