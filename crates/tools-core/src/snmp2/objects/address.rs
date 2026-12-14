use std::{num::NonZeroU32, time::Duration};

use thiserror::Error;

use crate::{Scn, ScnError};

use super::{Object, object::ObjectAddress};
use crate::snmp2::{SnmpInputError, SnmpOid, profiles::DeviceProfile};

/// A UTMC UTC timestamp encoded as an OID index arc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcIndex(u32);

impl UtcIndex {
    /// Selects the current value at the controller.
    pub const CURRENT: Self = Self(1);

    /// Accepts a raw index arc in `1..=86401`.
    pub fn from_arc(arc: u32) -> Result<Self, AddressError> {
        (1..=86_401)
            .contains(&arc)
            .then_some(Self(arc))
            .ok_or(AddressError::InvalidUtcIndex(arc))
    }

    /// Converts the elapsed time since UTC midnight into an index arc.
    pub fn at_time(since_midnight: Duration) -> Result<Self, AddressError> {
        const DAY: Duration = Duration::from_secs(86_400);
        if since_midnight >= DAY || since_midnight.subsec_nanos() != 0 {
            return Err(AddressError::InvalidUtcTime(since_midnight));
        }
        let seconds = u32::try_from(since_midnight.as_secs())
            .map_err(|_| AddressError::InvalidUtcTime(since_midnight))?;
        Ok(Self(seconds + 2))
    }

    /// Returns the index arc.
    pub const fn arc(self) -> u32 {
        self.0
    }
}

/// An explicit index for a named object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectIndex {
    /// UTC timestamp for an object with a UTC/SCN index.
    Utc(UtcIndex),
    /// One-based ring number for a ring-specific object.
    Ring(NonZeroU32),
}

impl ObjectIndex {
    /// Creates a ring index from a one-based ring number.
    pub fn ring(number: u32) -> Result<Self, AddressError> {
        NonZeroU32::new(number)
            .map(Self::Ring)
            .ok_or(AddressError::ZeroRing)
    }
}

/// A reference to an SNMP instance.
#[derive(Debug, Clone)]
pub enum Address {
    /// An already formed instance OID.
    Instance(SnmpOid),
    /// An object name or alias in the selected profile.
    Named {
        /// Object name or profile alias.
        name: String,
        /// Explicit parameters for the object's index.
        index: Option<ObjectIndex>,
    },
    /// A numeric base OID to which a UTC/SCN index will be appended.
    Utc {
        /// Base OID.
        base: SnmpOid,
        /// UTC timestamp index.
        index: UtcIndex,
    },
}

impl Address {
    /// Parses an object name, alias, or numeric OID, trimming surrounding whitespace.
    ///
    /// Inputs beginning with an ASCII digit, `.`, `+`, or `-` are parsed as
    /// numeric OIDs. A numeric OID with an explicit UTC index is treated as a
    /// base. Without the index it is treated as a complete instance.
    /// Use [`Self::named`] or [`Self::named_at`] to explicitly select a name.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty input or a malformed numeric OID.
    /// Profile lookup and index compatibility are checked by [`plan_address`].
    pub fn parse(text: &str, utc_index: Option<UtcIndex>) -> Result<Self, AddressError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(AddressError::Empty);
        }
        if SnmpOid::looks_numeric(text) {
            let oid = SnmpOid::parse(text)?;
            return Ok(match utc_index {
                Some(index) => Self::Utc { base: oid, index },
                None => Self::Instance(oid),
            });
        }

        Ok(Self::Named {
            name: text.to_owned(),
            index: utc_index.map(ObjectIndex::Utc),
        })
    }

    /// Uses an object name or alias and the current index for UTC objects.
    pub fn named(name: impl Into<String>) -> Self {
        Self::Named {
            name: name.into(),
            index: None,
        }
    }

    /// Uses an object name or alias with an explicit UTC timestamp index.
    pub fn named_at(name: impl Into<String>, index: UtcIndex) -> Self {
        Self::named_with_index(name, ObjectIndex::Utc(index))
    }

    /// Uses an object name or alias with an explicit index.
    pub fn named_with_index(name: impl Into<String>, index: ObjectIndex) -> Self {
        Self::Named {
            name: name.into(),
            index: Some(index),
        }
    }
}

impl From<SnmpOid> for Address {
    fn from(oid: SnmpOid) -> Self {
        Self::Instance(oid)
    }
}

/// An address could not be parsed, planned, or resolved.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum AddressError {
    /// The input contains no OID or name.
    #[error("an SNMP address must contain an OID or an object name")]
    Empty,
    /// A named object needs a device profile.
    #[error("select a profile to look up object {0}")]
    MissingProfile(String),
    /// The selected profile does not define the requested name or alias.
    #[error("profile {profile} has no object named {name}")]
    UnknownObject {
        /// Selected profile.
        profile: &'static str,
        /// Requested name or alias.
        name: String,
    },
    /// The requested object does not take a UTC index.
    #[error("object {0} does not take a UTC index")]
    UnexpectedUtcIndex(&'static str),
    /// This object requires a ring number.
    #[error("object {0} needs a ring number")]
    MissingRing(&'static str),
    /// This object does not take a ring index.
    #[error("object {0} does not take a ring index")]
    UnexpectedRing(&'static str),
    /// A ring index starts at one.
    #[error("ring number must be positive")]
    ZeroRing,
    /// The numeric UTC index is outside the permitted range.
    #[error("UTC index {0} must be in 1..=86401")]
    InvalidUtcIndex(u32),
    /// An explicit UTC time must be on a whole second within a UTC day.
    #[error("UTC time {0:?} must be a whole second within a day")]
    InvalidUtcTime(Duration),
    /// The base OID or the final instance is invalid.
    #[error(transparent)]
    InvalidOid(#[from] SnmpInputError),
    /// The OID still needs an SCN.
    #[error("OID {0} needs an SCN")]
    MissingScn(SnmpOid),
    /// The base OID and its UTC/SCN index would exceed the SNMP OID limit.
    #[error("OID {0} has no room for the UTC timestamp and a {1}-byte SCN")]
    UtcAddressTooLong(SnmpOid, usize),
}

/// An offline address plan with a complete OID or a pending SCN index.
#[derive(Debug, Clone)]
pub struct AddressPlan {
    object: Option<&'static Object>,
    oid: SnmpOid,
    index: Option<UtcIndex>,
}

impl AddressPlan {
    /// Returns the profile object selected by name, if any.
    pub const fn object(&self) -> Option<&'static Object> {
        self.object
    }

    /// Returns the final instance OID when it is available offline.
    pub fn oid(&self) -> Option<&SnmpOid> {
        self.index.is_none().then_some(&self.oid)
    }

    /// Returns the base OID and UTC index when the address still needs an SCN.
    pub fn pending_scn(&self) -> Option<(&SnmpOid, UtcIndex)> {
        self.index.map(|index| (&self.oid, index))
    }

    /// Completes the instance OID offline. An already resolved OID is returned as supplied.
    pub fn resolve(self, scn: Option<&Scn>) -> Result<SnmpOid, AddressError> {
        let Some(index) = self.index else {
            return Ok(self.oid);
        };
        let Some(scn) = scn else {
            return Err(AddressError::MissingScn(self.oid));
        };
        check_utc_size(&self.oid, scn.len())?;
        let length = u32::try_from(scn.len())
            .map_err(|_| AddressError::UtcAddressTooLong(self.oid.clone(), scn.len()))?;
        let arcs = self
            .oid
            .inner()
            .arcs()
            .iter()
            .copied()
            .chain([index.arc(), length])
            .chain(scn.iter_bytes().map(u32::from));
        let oid = SnmpOid::new(async_snmp::Oid::new(arcs));
        oid.validate()?;
        Ok(oid)
    }

    fn new(
        object: Option<&'static Object>,
        oid: SnmpOid,
        index: Option<UtcIndex>,
        scn: Option<&Scn>,
    ) -> Result<Self, AddressError> {
        oid.validate()?;
        let plan = Self { object, oid, index };
        match (index, scn) {
            (Some(_), Some(scn)) => Ok(Self {
                object,
                oid: plan.resolve(Some(scn))?,
                index: None,
            }),
            (Some(_), None) => {
                // Every SCN has at least one byte.
                check_utc_size(&plan.oid, 1)?;
                Ok(plan)
            }
            (None, _) => Ok(plan),
        }
    }
}

fn check_utc_size(base: &SnmpOid, scn_len: usize) -> Result<(), AddressError> {
    let remaining = async_snmp::oid::MAX_OID_LEN.saturating_sub(base.inner().len());
    // The index contains the timestamp arc, a length arc, and one arc per SCN byte.
    if scn_len > remaining.saturating_sub(2) {
        return Err(AddressError::UtcAddressTooLong(base.clone(), scn_len));
    }
    Ok(())
}

pub(in crate::snmp2) fn scn_from_utc_index(arcs: &[u32]) -> Result<Scn, ScnError> {
    let Some((&utc, scn_index)) = arcs.split_first() else {
        return Err(ScnError::InvalidFormat);
    };
    UtcIndex::from_arc(utc).map_err(|_| ScnError::InvalidFormat)?;
    let suffix = async_snmp::Oid::new(scn_index.iter().copied());
    Scn::from_scn_index(&suffix.to_string())
}

/// Resolves a named object, explicit instance, or UTC base offline.
///
/// A named address keeps its object definition for later value encoding or
/// decoding. An explicit instance is validated and used as given.
pub fn plan_address(
    profile: Option<&DeviceProfile>,
    address: Address,
    scn: Option<&Scn>,
) -> Result<AddressPlan, AddressError> {
    match address {
        Address::Instance(oid) => AddressPlan::new(None, oid, None, scn),
        Address::Utc { base, index } => AddressPlan::new(None, base, Some(index), scn),
        Address::Named { name, index } => {
            let Some(profile) = profile else {
                return Err(AddressError::MissingProfile(name));
            };
            let object = profile
                .object(&name)
                .ok_or_else(|| AddressError::UnknownObject {
                    profile: profile.name(),
                    name,
                })?;
            plan_object(object, index, scn)
        }
    }
}

pub(in crate::snmp2) fn plan_object(
    object: &'static Object,
    index: Option<ObjectIndex>,
    scn: Option<&Scn>,
) -> Result<AddressPlan, AddressError> {
    let (oid, index) = match (object.address, index) {
        (ObjectAddress::Scalar(base), None) => {
            (SnmpOid::new(async_snmp::Oid::new(base.iter().copied().chain([0]))), None)
        }
        (ObjectAddress::Utc(base), None) => (
            SnmpOid::new(async_snmp::Oid::new(base.iter().copied())),
            Some(UtcIndex::CURRENT),
        ),
        (ObjectAddress::Utc(base), Some(ObjectIndex::Utc(index))) => {
            (SnmpOid::new(async_snmp::Oid::new(base.iter().copied())), Some(index))
        }
        (ObjectAddress::Ring { prefix, suffix }, Some(ObjectIndex::Ring(ring))) => {
            let arcs = prefix
                .iter()
                .copied()
                .chain([ring.get()])
                .chain(suffix.iter().copied());
            (SnmpOid::new(async_snmp::Oid::new(arcs)), None)
        }
        (_, Some(ObjectIndex::Utc(_))) => {
            return Err(AddressError::UnexpectedUtcIndex(object.name()));
        }
        (_, Some(ObjectIndex::Ring(_))) => return Err(AddressError::UnexpectedRing(object.name())),
        (ObjectAddress::Ring { .. }, None) => return Err(AddressError::MissingRing(object.name())),
    };
    AddressPlan::new(Some(object), oid, index, scn)
}
