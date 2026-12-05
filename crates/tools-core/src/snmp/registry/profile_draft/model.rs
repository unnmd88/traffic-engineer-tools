use async_snmp::Oid;

use crate::{
    Scn,
    snmp::{
        BusinessValue, ParseError, SnmpError, SnmpOid, SnmpValue, SnmpValueType,
        builders::OidValueBuilderFn, parsers::OidValueDisplayFn,
    },
};

pub(super) struct DeviceProfile {
    pub objects: &'static [&'static ProfileObject],
    pub scn: Option<&'static ScnSupport>,
}

pub(super) struct ProfileObject {
    pub mib_name: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
    pub address: Address,
    pub syntax: SnmpValueType,
    pub read: Option<ReadSpec>,
    pub write: Option<WriteSpec>,
}

pub(super) enum Address {
    Scalar { base: &'static [u32] },
    Fixed { base: &'static [u32], index: u32 },
    WithScn { base: &'static [u32] },
}

pub(super) struct ScnSupport {
    pub index: ScnIndex,
    pub discovery: Option<ScnDiscovery>,
}

#[derive(Clone, Copy)]
pub(super) enum ScnIndex {
    UtcNow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScnDiscovery {
    GetValue { base: &'static [u32], index: u32 },
    GetNextIndex { column: &'static [u32] },
}

#[derive(Clone, Copy)]
pub(super) struct ReadSpec {
    /// Optional interpretation of an already decoded SNMP value.
    pub interpret: Option<OidValueDisplayFn>,
}

pub(super) struct WriteSpec {
    pub encode_text: OidValueBuilderFn,
}

pub(super) enum OidInput<'a> {
    Named(&'a str),
    Exact(SnmpOid),
    WithScn { base: SnmpOid },
}

enum PlannedAddress {
    Instance(SnmpOid),
    WithScn {
        base: SnmpOid,
        support: &'static ScnSupport,
    },
}

pub(super) struct ReadPlan {
    address: PlannedAddress,
    read: ReadSpec,
}

pub(super) struct ReadResult {
    pub raw: SnmpValue,
    pub interpreted: Option<BusinessValue>,
}

impl DeviceProfile {
    pub(super) fn find(&self, name: &str) -> Option<&'static ProfileObject> {
        let name = name.trim();
        self.objects.iter().copied().find(|object| {
            object.mib_name.eq_ignore_ascii_case(name)
                || object
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(name))
        })
    }
}

pub(super) fn plan_read(
    input: OidInput<'_>,
    profile: Option<&DeviceProfile>,
) -> Result<ReadPlan, SnmpError> {
    let raw = ReadSpec { interpret: None };
    let (address, read) = match input {
        OidInput::Named(name) => {
            let profile = profile.ok_or_else(|| {
                SnmpError::ResolveOid(format!("looking up {name} requires a device profile"))
            })?;
            let object = profile.find(name).ok_or_else(|| {
                SnmpError::ResolveOid(format!("unknown object in the selected profile: {name}"))
            })?;
            let read = object.read.ok_or_else(|| {
                SnmpError::ResolveOid(format!("{} does not support reads", object.mib_name))
            })?;
            let address = match object.address {
                Address::Scalar { base } => PlannedAddress::Instance(oid_from_arcs(base).child(0)),
                Address::Fixed { base, index } => {
                    PlannedAddress::Instance(oid_from_arcs(base).child(index))
                }
                Address::WithScn { base } => plan_with_scn(Some(profile), oid_from_arcs(base))?,
            };
            (address, read)
        }
        OidInput::Exact(oid) => (PlannedAddress::Instance(oid), raw),
        OidInput::WithScn { base } => (plan_with_scn(profile, base)?, raw),
    };

    Ok(ReadPlan { address, read })
}

fn oid_from_arcs(arcs: &[u32]) -> SnmpOid {
    SnmpOid::new(Oid::new(arcs.iter().copied()))
}

fn plan_with_scn(
    profile: Option<&DeviceProfile>,
    base: SnmpOid,
) -> Result<PlannedAddress, SnmpError> {
    let profile = profile.ok_or_else(|| {
        SnmpError::ResolveOid(format!("adding an SCN index to {base} requires a device profile"))
    })?;
    let support = profile.scn.ok_or_else(|| {
        SnmpError::ResolveOid(format!("the selected profile has no SCN index format for {base}"))
    })?;
    Ok(PlannedAddress::WithScn { base, support })
}

impl ReadPlan {
    /// Preparation can execute this step when the caller has no SCN to supply.
    pub(super) fn scn_discovery(&self) -> Option<ScnDiscovery> {
        match self.address {
            PlannedAddress::Instance(_) => None,
            PlannedAddress::WithScn { support, .. } => support.discovery,
        }
    }

    pub(super) fn instance_oid(&self, scn: Option<&Scn>) -> Result<SnmpOid, SnmpError> {
        match &self.address {
            PlannedAddress::Instance(oid) => Ok(oid.clone()),
            PlannedAddress::WithScn { base, support } => {
                let scn =
                    scn.ok_or_else(|| SnmpError::ResolveOid(format!("{base} requires an SCN")))?;
                let suffix = match support.index {
                    ScnIndex::UtcNow => SnmpOid::parse(&scn.to_utc_index())?,
                };
                Ok(base.with_suffix(&suffix))
            }
        }
    }

    pub(super) fn read_result(&self, raw: SnmpValue) -> Result<ReadResult, ParseError> {
        let interpreted = self
            .read
            .interpret
            .map(|interpret| interpret(&raw))
            .transpose()?;
        Ok(ReadResult { raw, interpreted })
    }
}
