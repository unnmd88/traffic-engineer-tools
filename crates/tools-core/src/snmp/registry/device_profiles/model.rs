use async_snmp::Oid;

use crate::{
    Scn,
    snmp::{
        SnmpError, SnmpOid, SnmpValueType, builders::OidValueBuilderFn, parsers::OidValueDisplayFn,
    },
};

pub(in crate::snmp) struct DeviceProfile {
    pub objects: &'static [&'static ProfileObject],
    pub scn: Option<&'static ScnSupport>,
}

pub(in crate::snmp) struct ProfileObject {
    pub mib_name: &'static str,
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
    Scalar { base: &'static [u32] },
    Fixed { base: &'static [u32], index: u32 },
    WithScn { base: &'static [u32] },
}

pub(in crate::snmp) struct ScnSupport {
    pub index: ScnIndex,
    pub discovery: Option<ScnDiscovery>,
}

#[derive(Clone, Copy)]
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

#[derive(Clone, Copy)]
pub(in crate::snmp) enum ObjectMatch {
    Base(&'static ProfileObject),
    Instance(&'static ProfileObject),
}

impl DeviceProfile {
    pub(in crate::snmp) fn find(&self, name: &str) -> Option<&'static ProfileObject> {
        let name = name.trim();
        let alias = name.to_lowercase().replace([' ', '-'], "_");
        self.objects.iter().copied().find(|object| {
            object.mib_name.eq_ignore_ascii_case(name)
                || object
                    .aliases
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(&alias))
        })
    }

    /// Finds an object by its base OID or by an OID with a valid instance index.
    ///
    /// A base match lets the request planner apply the object's addressing rule.
    /// An instance match supplies metadata for the address already given.
    pub(in crate::snmp) fn match_oid(&self, oid: &SnmpOid) -> Option<ObjectMatch> {
        let arcs = oid.inner().arcs();
        // An exact base takes precedence over any shorter base that shares its prefix.
        if let Some(object) = self
            .objects
            .iter()
            .find(|object| object.address.base() == arcs)
        {
            return Some(ObjectMatch::Base(object));
        }

        self.objects
            .iter()
            .copied()
            .filter(|object| {
                // The arcs after the base must match the object's index rule.
                let Some(index) = arcs.strip_prefix(object.address.base()) else {
                    return false;
                };
                match object.address {
                    Address::Scalar { .. } => index == [0],
                    Address::Fixed { index: fixed, .. } => index == [fixed],
                    Address::WithScn { .. } => self
                        .scn
                        .is_some_and(|support| support.index.decode(&oid_from_arcs(index)).is_ok()),
                }
            })
            // Among valid instance matches, the longest base is the most specific.
            .max_by_key(|object| object.address.base().len())
            .map(ObjectMatch::Instance)
    }
}

impl ProfileObject {
    pub(in crate::snmp) fn base_oid(&self) -> SnmpOid {
        oid_from_arcs(self.address.base())
    }
}

impl Address {
    fn base(self) -> &'static [u32] {
        match self {
            Self::Scalar { base } | Self::Fixed { base, .. } | Self::WithScn { base } => base,
        }
    }
}

impl ObjectMatch {
    pub(in crate::snmp) fn object(self) -> &'static ProfileObject {
        match self {
            Self::Base(object) | Self::Instance(object) => object,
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
