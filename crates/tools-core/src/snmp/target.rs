use std::{net::SocketAddr, num::NonZeroU16};

use crate::Scn;

use super::{Community, SnmpProfile, SnmpQueryError};

/// Unvalidated endpoint and addressing settings for an SNMP request.
#[derive(Debug, Clone)]
pub struct SnmpTargetInput {
    /// IPv4 or IPv6 address.
    pub host: String,
    /// Remote SNMP port as text. Validation defaults it to 161 when omitted.
    pub port: Option<String>,
    /// Profile name used for catalog lookup and discovery.
    pub profile: Option<String>,
    /// A known site identifier.
    pub scn: Option<String>,
    /// Read the site identifier when an indexed OID needs one.
    pub discover_scn: bool,
}

impl SnmpTargetInput {
    /// Describes a host on the default SNMP port.
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: None,
            profile: None,
            scn: None,
            discover_scn: false,
        }
    }

    /// Supplies a remote port for validation.
    #[must_use]
    pub fn with_port(mut self, port: impl Into<String>) -> Self {
        self.port = Some(port.into());
        self
    }

    /// Supplies a profile name for validation.
    #[must_use]
    pub fn with_profile(mut self, profile: impl Into<String>) -> Self {
        self.profile = Some(profile.into());
        self
    }

    /// Requests SCN discovery when an indexed OID needs it.
    #[must_use]
    pub fn discover_scn(mut self) -> Self {
        self.discover_scn = true;
        self
    }
}

impl From<&str> for SnmpTargetInput {
    fn from(host: &str) -> Self {
        Self::new(host)
    }
}

impl From<String> for SnmpTargetInput {
    fn from(host: String) -> Self {
        Self::new(host)
    }
}

impl From<SocketAddr> for SnmpTargetInput {
    fn from(address: SocketAddr) -> Self {
        let host = match address {
            SocketAddr::V6(address) if address.scope_id() != 0 => {
                format!("{}%{}", address.ip(), address.scope_id())
            }
            _ => address.ip().to_string(),
        };
        Self::new(host).with_port(address.port().to_string())
    }
}

impl TryFrom<SnmpTargetInput> for SnmpTarget {
    type Error = SnmpQueryError;

    fn try_from(raw: SnmpTargetInput) -> Result<Self, Self::Error> {
        let host = raw.host.trim();
        let port = match raw.port {
            Some(port) => port
                .trim()
                .parse::<NonZeroU16>()
                .map(NonZeroU16::get)
                .map_err(|source| SnmpQueryError::InvalidPort { port, source })?,
            None => 161,
        };
        let address = if host.contains(':') {
            format!("[{host}]:{port}").parse()
        } else {
            host.parse().map(|ip| SocketAddr::new(ip, port))
        }
        .map_err(|source| SnmpQueryError::InvalidHost {
            host: raw.host,
            source,
        })?;
        let profile = raw
            .profile
            .map(|name| name.parse().map_err(SnmpQueryError::InvalidProfile))
            .transpose()?;
        let scn_source = match (raw.scn, raw.discover_scn) {
            (Some(_), true) => return Err(SnmpQueryError::ConflictingScnSources),
            (Some(scn), false) => {
                Some(ScnSource::Known(scn.parse().map_err(SnmpQueryError::InvalidScn)?))
            }
            (None, true) => Some(ScnSource::Discover),
            (None, false) => None,
        };
        Ok(Self {
            address,
            profile,
            scn_source,
        })
    }
}

/// The source of the site identifier for all SCN-indexed OIDs in an operation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "An inline SCN avoids a second allocation for a known site identifier"
)]
pub enum ScnSource {
    /// Use the supplied site identifier.
    Known(Scn),
    /// Read the site identifier using the selected profile during preparation.
    Discover,
}

/// The SNMP endpoint and its addressing settings.
#[derive(Debug, Clone)]
pub struct SnmpTarget {
    address: SocketAddr,
    profile: Option<SnmpProfile>,
    scn_source: Option<ScnSource>,
}

impl SnmpTarget {
    /// Creates a target for exact OIDs.
    pub const fn new(address: SocketAddr) -> Self {
        Self {
            address,
            profile: None,
            scn_source: None,
        }
    }

    /// Selects the device profile used for catalog lookup and discovery.
    #[must_use]
    pub const fn with_profile(mut self, profile: SnmpProfile) -> Self {
        self.profile = Some(profile);
        self
    }

    /// Selects where to obtain the SCN when an OID needs one.
    #[must_use]
    pub fn with_scn_source(mut self, source: ScnSource) -> Self {
        self.scn_source = Some(source);
        self
    }

    /// Returns the complete socket address.
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// Returns the selected profile.
    pub const fn profile(&self) -> Option<SnmpProfile> {
        self.profile
    }

    /// Returns the selected SCN source, if any.
    pub const fn scn_source(&self) -> Option<&ScnSource> {
        self.scn_source.as_ref()
    }
}

/// Unvalidated communities for a SET and any associated reads.
#[derive(derive_more::Debug, Clone)]
pub struct SnmpWriteAccessInput {
    #[debug(skip)]
    write: String,
    #[debug(skip)]
    read: Option<String>,
}

impl SnmpWriteAccessInput {
    /// Describes a SET using one community for writes and associated reads.
    pub fn new(write: impl Into<String>) -> Self {
        Self {
            write: write.into(),
            read: None,
        }
    }

    /// Supplies a separate community for associated reads.
    #[must_use]
    pub fn with_read_community(mut self, read: impl Into<String>) -> Self {
        self.read = Some(read.into());
        self
    }
}

impl From<&str> for SnmpWriteAccessInput {
    fn from(write: &str) -> Self {
        Self::new(write)
    }
}

impl From<String> for SnmpWriteAccessInput {
    fn from(write: String) -> Self {
        Self::new(write)
    }
}

impl TryFrom<SnmpWriteAccessInput> for SnmpWriteAccess {
    type Error = SnmpQueryError;

    fn try_from(input: SnmpWriteAccessInput) -> Result<Self, Self::Error> {
        let write = parse_community(input.write, "write_community")?;
        let read = input
            .read
            .map(|community| parse_community(community, "read_community"))
            .transpose()?;
        Ok(Self { write, read })
    }
}

pub(super) fn parse_community(
    value: String,
    field: &'static str,
) -> Result<Community, SnmpQueryError> {
    Community::try_from(value).map_err(|source| SnmpQueryError::InvalidCommunity { field, source })
}

/// Communities for SET and any associated reads, including SCN discovery.
#[derive(Debug, Clone)]
pub struct SnmpWriteAccess {
    pub(super) write: Community,
    pub(super) read: Option<Community>,
}

impl SnmpWriteAccess {
    /// Uses the supplied community for both writes and associated reads.
    pub const fn new(community: Community) -> Self {
        Self {
            write: community,
            read: None,
        }
    }

    /// Selects a separate community for associated reads.
    #[must_use]
    pub fn with_read_community(mut self, community: Community) -> Self {
        self.read = Some(community);
        self
    }

    /// Returns the community used for writes.
    pub const fn write_community(&self) -> &Community {
        &self.write
    }

    /// Returns the community used for associated reads.
    pub fn read_community(&self) -> &Community {
        self.read.as_ref().unwrap_or(&self.write)
    }
}
