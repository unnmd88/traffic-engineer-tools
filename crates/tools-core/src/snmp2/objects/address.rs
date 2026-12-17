//! Addressing: how a caller refers to one SNMP instance.

use std::{num::NonZeroU32, str::FromStr, time::Duration};

use thiserror::Error;

use crate::Scn;
use crate::snmp2::{SnmpInputError, SnmpOid};

/// A UTMC UTC timestamp encoded as an OID index arc (`1..=86401`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcTimestamp(u32);

impl UtcTimestamp {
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

/// A reference to an SNMP instance.
///
/// The `Named*` variants hold an `object` selector that names an object either
/// by its canonical name/alias or by its numeric base OID; the resolver looks
/// the object up in the selected profile. The raw variants (`Oid`, `UtcBase`)
/// carry a parsed [`SnmpOid`] and do not require the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Address {
    /// An object selector resolved in the profile to its default instance:
    /// `.0` for a scalar, the current timestamp for a UTC object.
    Named {
        /// Object name/alias or numeric base OID.
        object: String,
    },
    /// A profile object at an explicit UTC timestamp. The site identifier is
    /// read from the agent, so the plan stays pending.
    NamedUtc {
        /// Object name/alias or numeric base OID.
        object: String,
        /// The UTC timestamp.
        timestamp: UtcTimestamp,
    },
    /// A profile object at an explicit UTC timestamp with an explicit site.
    /// The plan is ready immediately.
    NamedUtcSite {
        /// Object name/alias or numeric base OID.
        object: String,
        /// The UTC timestamp.
        timestamp: UtcTimestamp,
        /// The site identifier.
        site: Scn,
    },
    /// A profile object in a specific ring.
    NamedRing {
        /// Object name/alias.
        object: String,
        /// One-based ring number.
        ring: NonZeroU32,
    },
    /// A literal instance OID sent exactly as given; the registry is not consulted.
    Oid(SnmpOid),
    /// A numeric base OID with an appended UTC index. The registry is not
    /// required, and the plan is ready because the site is explicit.
    UtcBase {
        /// Base OID.
        base: SnmpOid,
        /// The UTC timestamp.
        timestamp: UtcTimestamp,
        /// The site identifier.
        site: Scn,
    },
}

impl Address {
    /// Parses a name/alias or a literal numeric OID, trimming surrounding whitespace.
    ///
    /// Inputs beginning with an ASCII digit, `.`, `+`, or `-` are parsed as
    /// literal numeric OIDs. Anything else is treated as an object name/alias.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty input or a malformed numeric OID.
    pub fn parse(text: &str) -> Result<Self, AddressError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(AddressError::Empty);
        }
        if SnmpOid::looks_numeric(text) {
            Ok(Self::Oid(SnmpOid::parse(text)?))
        } else {
            Ok(Self::Named {
                object: text.to_owned(),
            })
        }
    }
}

impl FromStr for Address {
    type Err = AddressError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// An address could not be parsed or resolved.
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
    #[error("profile {profile} has no object named {object}")]
    UnknownObject {
        /// Selected profile.
        profile: &'static str,
        /// Requested name or alias.
        object: String,
    },
    /// The selected profile has no object with the requested numeric base.
    #[error("profile {profile} has no object with base {base}")]
    UnknownBase {
        /// Selected profile.
        profile: &'static str,
        /// Requested numeric base OID.
        base: SnmpOid,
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
    /// The numeric UTC timestamp is outside the permitted range.
    #[error("UTC timestamp {0} must be in 1..=86401")]
    InvalidUtcIndex(u32),
    /// An explicit UTC time must be on a whole second within a UTC day.
    #[error("UTC time {0:?} must be a whole second within a day")]
    InvalidUtcTime(Duration),
    /// The OID is invalid.
    #[error(transparent)]
    InvalidOid(#[from] SnmpInputError),
    /// The base OID and its UTC/SCN index would exceed the SNMP OID limit.
    #[error("OID {0} has no room for the UTC timestamp and a {1}-byte SCN")]
    UtcAddressTooLong(SnmpOid, usize),
}
