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
            let address = text.parse().or_else(|_| parse_host(text, 161));
            (address, Some(raw))
        }
    };
    let address = address.map_err(|source| SnmpInputError::Target {
        field: "host".into(),
        value: value.cloned(),
        reason: source.to_string(),
    })?;
    if address.port() == 0 {
        return Err(invalid_port("0".into()));
    }
    Ok(address)
}

pub(crate) fn validate_target(target: Target) -> Result<Target, SnmpInputError> {
    let address_error = match parse_target(&target) {
        Ok(address) => return Ok(address.into()),
        Err(error) => error,
    };

    // Keep hostnames available for transport-time resolution.
    let (host, port) = match &target {
        Target::Address(address) => match address.trim().split_once(':') {
            Some((host, port)) => (host, parse_port(port)),
            None => (address.trim(), Ok(161)),
        },
        Target::HostPort(host, port) => (
            host.trim(),
            NonZeroU16::new(*port)
                .map(NonZeroU16::get)
                .ok_or_else(|| invalid_port(port.to_string())),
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

    Ok(Target::HostPort(host.to_owned(), port?))
}

fn parse_host(host: &str, port: u16) -> Result<SocketAddr, std::net::AddrParseError> {
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    if host.contains(':') {
        format!("[{host}]:{port}").parse()
    } else {
        host.parse().map(|ip| SocketAddr::new(ip, port))
    }
}

fn invalid_port(value: String) -> SnmpInputError {
    SnmpInputError::Target {
        field: "port".into(),
        value: Some(value),
        reason: "expected an integer in 1..=65535".into(),
    }
}

fn parse_port(port: &str) -> Result<u16, SnmpInputError> {
    port.trim()
        .parse::<NonZeroU16>()
        .map(NonZeroU16::get)
        .map_err(|_| invalid_port(port.to_owned()))
}

/// An SNMP agent and the inputs that determine its instance OIDs.
#[derive(Debug, Clone)]
pub struct TargetSpec {
    /// An IP address or hostname. The default port is 161.
    pub endpoint: Target,
    /// The name of the device profile, when needed for addressing or encoding.
    pub profile: Option<String>,
    /// A known SCN. When omitted, indexed OIDs can use an SCN supplied to the
    /// plan or discovered during preparation.
    pub scn: Option<String>,
}

impl TargetSpec {
    /// Describes an agent by its endpoint.
    pub fn new(endpoint: impl Into<Target>) -> Self {
        Self {
            endpoint: endpoint.into(),
            profile: None,
            scn: None,
        }
    }

    /// Selects the device profile by name. Planning resolves the name.
    #[must_use]
    pub fn with_profile(mut self, profile: impl Into<String>) -> Self {
        self.profile = Some(profile.into());
        self
    }

    /// Supplies a known SCN. Planning validates it and uses it to form indexed OIDs.
    #[must_use]
    pub fn with_scn(mut self, scn: impl Into<String>) -> Self {
        self.scn = Some(scn.into());
        self
    }

    /// Describes an agent from separate host and optional port fields.
    ///
    /// A missing port defaults to 161. Planning validates the host, and DNS
    /// resolution happens during preparation.
    ///
    /// # Errors
    ///
    /// Returns an input error if the explicit port is invalid.
    pub fn from_host(host: impl Into<String>, port: Option<&str>) -> Result<Self, SnmpInputError> {
        let port = port.map(parse_port).transpose()?.unwrap_or(161);
        Ok(Self::new(Target::HostPort(host.into(), port)))
    }

    pub(in crate::snmp) fn resolve(self) -> Result<ResolvedTarget, SnmpInputError> {
        Ok(ResolvedTarget {
            endpoint: validate_target(self.endpoint)?,
            profile: resolve_profile(self.profile.as_deref())?,
            scn: self.scn.as_deref().map(parse_scn).transpose()?,
        })
    }
}

impl<T: Into<Target>> From<T> for TargetSpec {
    fn from(endpoint: T) -> Self {
        Self::new(endpoint)
    }
}

#[derive(Debug, Clone)]
pub(in crate::snmp) struct ResolvedTarget {
    pub(in crate::snmp) endpoint: Target,
    pub(in crate::snmp) profile: Option<&'static DeviceProfile>,
    pub(in crate::snmp) scn: Option<Scn>,
}

pub(super) fn resolve_profile(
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

pub(super) fn parse_scn(raw: &str) -> Result<Scn, SnmpInputError> {
    raw.parse()
        .map_err(|source: crate::scn::ScnError| SnmpInputError::Target {
            field: "scn".into(),
            value: Some(raw.to_owned()),
            reason: source.to_string(),
        })
}

/// Communities for SET and any associated reads, including SCN discovery.
#[derive(Debug, Clone)]
pub struct SnmpWriteAccess {
    pub(super) write: Community,
    pub(super) read: Option<Community>,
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
