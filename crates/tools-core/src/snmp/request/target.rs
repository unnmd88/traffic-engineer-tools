use std::{fmt, net::SocketAddr, num::NonZeroU16};

use crate::{
    Scn,
    snmp::{Community, DeviceProfile, SnmpInputError},
};

/// An SNMP endpoint before validation.
#[derive(Debug, Clone)]
pub enum Target {
    /// An IP address or hostname with an optional port. IPv6 with a port uses brackets.
    Address(String),
    /// A separate IP address or hostname and port.
    HostPort(String, u16),
    /// An address supplied by the caller, including any IPv6 scope ID.
    Socket(SocketAddr),
}

impl From<&str> for Target {
    fn from(address: &str) -> Self {
        Self::Address(address.to_owned())
    }
}

impl From<String> for Target {
    fn from(address: String) -> Self {
        Self::Address(address)
    }
}

impl From<SocketAddr> for Target {
    fn from(address: SocketAddr) -> Self {
        Self::Socket(address)
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(address) => f.write_str(address),
            Self::HostPort(host, port) => {
                if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
                    write!(f, "[{host}]:{port}")
                } else {
                    write!(f, "{host}:{port}")
                }
            }
            Self::Socket(address) => address.fmt(f),
        }
    }
}

impl From<Target> for async_snmp::Target {
    fn from(target: Target) -> Self {
        match target {
            Target::Address(address) => Self::Address(address),
            Target::HostPort(host, port) => Self::HostPort(host, port),
            Target::Socket(address) => {
                // Preserve an IPv6 scope ID that async-snmp drops when it
                // converts a `SocketAddr` itself.
                let host = match address {
                    SocketAddr::V6(v6) if v6.scope_id() != 0 => {
                        format!("{}%{}", v6.ip(), v6.scope_id())
                    }
                    _ => address.ip().to_string(),
                };
                Self::HostPort(host, address.port())
            }
        }
    }
}

/// Validates an IP endpoint without opening a socket. The default port is 161.
///
/// # Errors
///
/// Returns an input error if the IP address or port is invalid.
pub fn parse_target(target: &Target) -> Result<SocketAddr, SnmpInputError> {
    let (address, value) = match target {
        Target::Socket(address) => (Ok(*address), None),
        Target::HostPort(host, port) => (parse_host(host.trim(), *port), Some(host)),
        Target::Address(raw) => {
            let text = raw.trim();
            let address = text.parse().or_else(|_| {
                let host = text
                    .strip_prefix('[')
                    .and_then(|host| host.strip_suffix(']'))
                    .unwrap_or(text);
                parse_host(host, 161)
            });
            (address, Some(raw))
        }
    };
    let address = address.map_err(|source| SnmpInputError::Target {
        field: "host".into(),
        value: value.cloned(),
        reason: source.to_string(),
    })?;
    if address.port() == 0 {
        return Err(SnmpInputError::Target {
            field: "port".into(),
            value: Some("0".into()),
            reason: "expected an integer in 1..=65535".into(),
        });
    }
    Ok(address)
}

pub(super) fn validate_target(target: Target) -> Result<Target, SnmpInputError> {
    let address_error = match parse_target(&target) {
        Ok(address) => return Ok(address.into()),
        Err(error) => error,
    };

    // Keep hostnames available for transport-time resolution.
    let (host, port) = match &target {
        Target::Address(address) => match address.trim().split_once(':') {
            Some((host, port)) => (
                host,
                port.parse::<NonZeroU16>()
                    .map(NonZeroU16::get)
                    .map_err(|_| port.to_owned()),
            ),
            None => (address.trim(), Ok(161)),
        },
        Target::HostPort(host, port) => (
            host.trim(),
            NonZeroU16::new(*port)
                .map(NonZeroU16::get)
                .ok_or_else(|| port.to_string()),
        ),
        Target::Socket(_) => return Err(address_error),
    };
    let hostname = host.strip_suffix('.').unwrap_or(host);
    if hostname.len() > 253
        || !hostname.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
        || (hostname.contains('.')
            && hostname
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
            && hostname.parse::<std::net::Ipv4Addr>().is_err())
    {
        return Err(address_error);
    }

    let port = port.map_err(|value| SnmpInputError::Target {
        field: "port".into(),
        value: Some(value),
        reason: "expected an integer in 1..=65535".into(),
    })?;
    Ok(Target::HostPort(host.to_owned(), port))
}

fn parse_host(host: &str, port: u16) -> Result<SocketAddr, std::net::AddrParseError> {
    if host.contains(':') {
        format!("[{host}]:{port}").parse()
    } else {
        host.parse().map(|ip| SocketAddr::new(ip, port))
    }
}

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
    type Error = SnmpInputError;

    fn try_from(raw: SnmpTargetInput) -> Result<Self, Self::Error> {
        let host = raw.host.trim();
        let port = match raw.port {
            Some(port) => port
                .trim()
                .parse::<NonZeroU16>()
                .map(NonZeroU16::get)
                .map_err(|_| SnmpInputError::Target {
                    field: "port".into(),
                    value: Some(port),
                    reason: "expected an integer in 1..=65535".into(),
                })?,
            None => 161,
        };
        let address = parse_host(host, port).map_err(|source| SnmpInputError::Target {
            field: "host".into(),
            value: Some(raw.host),
            reason: source.to_string(),
        })?;
        let profile = resolve_profile(raw.profile.as_deref())?;
        let scn_source = match (raw.scn, raw.discover_scn) {
            (Some(_), true) => {
                return Err(SnmpInputError::Target {
                    field: "scn".into(),
                    value: None,
                    reason: "set either scn or discover_scn".into(),
                });
            }
            (Some(scn), false) => Some(ScnSource::Known(parse_scn(&scn)?)),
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

pub(crate) fn resolve_profile(
    name: Option<&str>,
) -> Result<Option<&'static DeviceProfile>, SnmpInputError> {
    name.map(|name| {
        DeviceProfile::by_name(name).ok_or_else(|| SnmpInputError::Target {
            field: "profile".into(),
            value: Some(name.to_owned()),
            reason: "unknown SNMP profile".into(),
        })
    })
    .transpose()
}

pub(crate) fn parse_scn(raw: &str) -> Result<Scn, SnmpInputError> {
    raw.parse()
        .map_err(|source: crate::scn::ScnError| SnmpInputError::Target {
            field: "scn".into(),
            value: Some(raw.to_owned()),
            reason: source.to_string(),
        })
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
    profile: Option<&'static DeviceProfile>,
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
    pub const fn with_profile(mut self, profile: &'static DeviceProfile) -> Self {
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
    pub const fn profile(&self) -> Option<&'static DeviceProfile> {
        self.profile
    }

    /// Returns the selected SCN source, if any.
    pub const fn scn_source(&self) -> Option<&ScnSource> {
        self.scn_source.as_ref()
    }
}

/// Communities for SET and any associated reads, including SCN discovery.
#[derive(Debug, Clone)]
pub struct SnmpWriteAccess {
    pub(crate) write: Community,
    pub(crate) read: Option<Community>,
}

impl SnmpWriteAccess {
    /// Uses the supplied community for both writes and associated reads.
    pub fn new(community: impl Into<Community>) -> Self {
        Self {
            write: community.into(),
            read: None,
        }
    }

    /// Selects a separate community for associated reads.
    /// An empty community is sent as an empty value on reads.
    #[must_use]
    pub fn with_read_community(mut self, community: impl Into<Community>) -> Self {
        self.read = Some(community.into());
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

impl From<&str> for SnmpWriteAccess {
    fn from(community: &str) -> Self {
        Self::new(community)
    }
}

impl From<String> for SnmpWriteAccess {
    fn from(community: String) -> Self {
        Self::new(community)
    }
}
