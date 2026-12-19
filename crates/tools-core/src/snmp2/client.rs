//! A connected SNMP client for one agent.

use std::{net::SocketAddr, num::NonZeroUsize, time::Duration};

use async_snmp::{Auth, Retry, VarBind};

use crate::snmp2::{Community, SnmpError, SnmpInputError, SnmpOid, SnmpValue};

/// Default timeout per request attempt.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_MAX_BINDINGS_PER_PDU: NonZeroUsize = NonZeroUsize::new(10).unwrap();

/// An SNMP agent address before resolution.
#[derive(Debug, Clone)]
pub enum Target {
    /// `host[:port]`; IPv6 with a port uses brackets. Default port 161.
    Address(String),
    /// Separate host and port.
    HostPort(String, u16),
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
        // Preserve the IPv6 scope ID when passing the host to async-snmp.
        let host = match address {
            SocketAddr::V6(v6) if v6.scope_id() != 0 => {
                format!("{}%{}", v6.ip(), v6.scope_id())
            }
            _ => address.ip().to_string(),
        };
        Self::HostPort(host, address.port())
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Address(address) => f.write_str(address),
            Self::HostPort(host, port) => {
                if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
                    write!(f, "[{host}]:{port}")
                } else {
                    write!(f, "{host}:{port}")
                }
            }
        }
    }
}

impl Target {
    fn to_async_snmp(&self) -> Result<async_snmp::Target, SnmpInputError> {
        match self {
            Self::HostPort(host, port) => {
                let text = host.trim();
                if text.is_empty() {
                    return Err(invalid_host(host));
                }
                if *port == 0 {
                    return Err(invalid_port("0"));
                }
                Ok(async_snmp::Target::HostPort(text.to_owned(), *port))
            }
            Self::Address(raw) => {
                let text = raw.trim();
                if text.is_empty() {
                    return Err(invalid_host(raw));
                }
                if explicit_port(text) == Some(0) {
                    return Err(invalid_port("0"));
                }
                Ok(async_snmp::Target::Address(text.to_owned()))
            }
        }
    }
}

/// Transport settings for one agent.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// The agent address.
    pub target: Target,
    /// The SNMPv2c community.
    pub community: Community,
    /// Timeout for each request attempt, including retries.
    pub timeout: Duration,
    /// Number of retries after a timeout for each request PDU, including SET.
    /// Zero disables retries and is the default.
    pub retries: u32,
    /// Delay between retries.
    pub retry_delay: Duration,
    /// Maximum number of bindings per request PDU. Defaults to 10.
    pub max_bindings_per_pdu: NonZeroUsize,
}

impl ClientConfig {
    /// Builds settings with the default timeout, no retries, and up to 10 bindings per PDU.
    pub fn new(target: impl Into<Target>, community: impl Into<Community>) -> Self {
        Self {
            target: target.into(),
            community: community.into(),
            timeout: DEFAULT_TIMEOUT,
            retries: 0,
            retry_delay: Duration::ZERO,
            max_bindings_per_pdu: DEFAULT_MAX_BINDINGS_PER_PDU,
        }
    }

    /// Sets the timeout for each request attempt.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets the number of retransmissions after a timeout and the delay before each.
    ///
    /// The policy applies to each request PDU, including GET, GETNEXT, and SET.
    /// If the agent applies a SET and its reply is lost, the SET can be sent
    /// again. Use zero retries when the caller manages retries or when the
    /// operation should be transmitted only once.
    pub fn with_retries(mut self, retries: u32, delay: Duration) -> Self {
        self.retries = retries;
        self.retry_delay = delay;
        self
    }

    /// Sets the maximum number of bindings per request PDU.
    ///
    /// GETs above this limit are split into multiple requests. SETs above it
    /// are rejected before sending.
    #[must_use]
    pub fn with_max_bindings_per_pdu(mut self, max: NonZeroUsize) -> Self {
        self.max_bindings_per_pdu = max;
        self
    }
}

/// One OID/value pair from an exchange.
#[derive(Debug, Clone)]
pub struct Varbind {
    /// The OID reported by the agent.
    pub oid: SnmpOid,
    /// The raw SNMP value.
    pub value: SnmpValue,
}

/// A connected client for one agent. Cheap to clone; reusable for polling.
#[derive(Clone)]
pub struct Client {
    inner: async_snmp::Client,
    peer: SocketAddr,
    retries: u32,
    max_bindings_per_pdu: NonZeroUsize,
}

impl Client {
    /// Resolves the target and opens the transport through `async-snmp`.
    pub async fn connect(config: ClientConfig) -> Result<Self, SnmpError> {
        let target = config.target.to_async_snmp()?;
        let inner = async_snmp::Client::builder(target, Auth::v2c(config.community.as_str()))
            .timeout(config.timeout)
            .max_oids_per_request(config.max_bindings_per_pdu.get())
            .retry(if config.retries > 0 {
                Retry::fixed(config.retries, config.retry_delay)
            } else {
                Retry::none()
            })
            .connect()
            .await
            .map_err(|error| SnmpError::OpenTransport {
                target: config.target.to_string(),
                reason: error.to_string(),
            })?;
        Ok(Self {
            peer: inner.peer_addr(),
            inner,
            retries: config.retries,
            max_bindings_per_pdu: config.max_bindings_per_pdu,
        })
    }

    /// Returns the resolved agent address.
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    /// Reads one instance and requires exactly one binding with the requested OID.
    pub async fn get(&self, oid: &SnmpOid) -> Result<Varbind, SnmpError> {
        oid.validate()?;
        let mut reply = self
            .get_wire_oids(std::slice::from_ref(oid.inner()))
            .await?;
        Ok(reply
            .pop()
            .expect("a validated single GET returns one binding"))
    }

    /// Reads the next instance and requires exactly one binding in the reply.
    pub(crate) async fn get_next(&self, oid: &SnmpOid) -> Result<Varbind, SnmpError> {
        oid.validate()?;
        let response = self
            .inner
            .get_next_many(std::slice::from_ref(oid.inner()))
            .await
            .map_err(|error| self.map_error(*error))?;
        let [reply] =
            <[VarBind; 1]>::try_from(response).map_err(|response| SnmpError::InvalidResponse {
                target: self.peer,
                reason: format!("expected 1 binding, got {}", response.len()),
            })?;
        Ok(Varbind {
            oid: SnmpOid::new(reply.oid),
            value: SnmpValue::from(&reply.value),
        })
    }

    /// Reads the requested instances, possibly across multiple packets.
    ///
    /// A successful result contains exactly one binding for each requested OID
    /// in input order. An empty list returns an empty result.
    pub async fn get_many(&self, oids: &[SnmpOid]) -> Result<Vec<Varbind>, SnmpError> {
        let lib_oids: Vec<async_snmp::Oid> = oids
            .iter()
            .map(|oid| {
                oid.validate()?;
                Ok(oid.inner().clone())
            })
            .collect::<Result<_, SnmpError>>()?;
        self.get_wire_oids(&lib_oids).await
    }

    /// Reads already validated OIDs and checks the count and order of the reply.
    pub(super) async fn get_wire_oids(
        &self,
        oids: &[async_snmp::Oid],
    ) -> Result<Vec<Varbind>, SnmpError> {
        let varbinds = self
            .inner
            .get_many(oids)
            .await
            .map_err(|error| self.map_error(*error))?;
        self.validate_response(oids.iter(), &varbinds)?;
        Ok(varbinds
            .into_iter()
            .map(|vb| Varbind {
                oid: SnmpOid::new(vb.oid),
                value: SnmpValue::from(&vb.value),
            })
            .collect())
    }

    /// Sends all bindings in one SET and verifies the acknowledgement.
    ///
    /// A timeout or invalid acknowledgement can leave the result of the write
    /// unknown. When retries are enabled, a timeout can retransmit the SET.
    /// The request must contain at least one binding and fit within
    /// [`ClientConfig::max_bindings_per_pdu`].
    pub async fn set_many(&self, bindings: &[(SnmpOid, SnmpValue)]) -> Result<(), SnmpError> {
        self.validate_set_binding_count(bindings.len())?;
        let varbinds: Vec<(async_snmp::Oid, async_snmp::Value)> = bindings
            .iter()
            .map(|(oid, value)| {
                oid.validate()?;
                let value = async_snmp::Value::try_from(value)?;
                Ok((oid.inner().clone(), value))
            })
            .collect::<Result<_, SnmpError>>()?;
        self.set_wire_values(&varbinds).await
    }

    /// Sends already validated bindings and checks the acknowledgement.
    pub(super) async fn set_wire_values(
        &self,
        varbinds: &[(async_snmp::Oid, async_snmp::Value)],
    ) -> Result<(), SnmpError> {
        let response = self
            .inner
            .set_many(varbinds)
            .await
            .map_err(|error| self.map_error(*error))?;
        self.validate_response(varbinds.iter().map(|(oid, _)| oid), &response)
    }

    pub(super) fn validate_set_binding_count(&self, count: usize) -> Result<(), SnmpInputError> {
        let max = self.max_bindings_per_pdu.get();
        match count {
            0 => Err(SnmpInputError::EmptyRequest),
            count if count > max => Err(SnmpInputError::TooManySetItems { count, max }),
            _ => Ok(()),
        }
    }

    fn validate_response<'a>(
        &self,
        expected: impl ExactSizeIterator<Item = &'a async_snmp::Oid>,
        response: &[VarBind],
    ) -> Result<(), SnmpError> {
        if expected.len() != response.len() {
            return Err(SnmpError::InvalidResponse {
                target: self.peer,
                reason: format!("expected {} bindings, got {}", expected.len(), response.len()),
            });
        }
        for (position, (oid, reply)) in expected.zip(response).enumerate() {
            if oid != &reply.oid {
                return Err(SnmpError::InvalidResponse {
                    target: self.peer,
                    reason: format!(
                        "binding {} expected OID {oid}, got {}",
                        position + 1,
                        reply.oid
                    ),
                });
            }
        }
        Ok(())
    }

    fn map_error(&self, error: async_snmp::Error) -> SnmpError {
        let target = self.peer;
        match error {
            async_snmp::Error::Network { source, .. } => {
                tracing::warn!(target: "snmp network error", "{source}");
                SnmpError::Network {
                    target,
                    reason: source.to_string(),
                }
            }
            // async-snmp 0.13 returns the last UDP receive timeout with zero
            // retries, even though the client has exhausted the retry budget.
            async_snmp::Error::Timeout { .. } => SnmpError::Timeout {
                target,
                retries: self.retries,
            },
            async_snmp::Error::Snmp {
                status, index, oid, ..
            } => SnmpError::Protocol {
                target,
                status: status.to_string(),
                status_code: status.as_i32(),
                index,
                oid: oid.map(|oid| oid.to_string()),
            },
            async_snmp::Error::MalformedResponse { .. } => SnmpError::InvalidResponse {
                target,
                reason: "malformed response".into(),
            },
            other => SnmpError::Client {
                target,
                reason: other.to_string(),
            },
        }
    }
}

/// Returns the explicit port of `host[:port]`, treating `[..]:port` correctly.
fn explicit_port(text: &str) -> Option<u16> {
    if let Some(rest) = text.strip_prefix('[') {
        let close = rest.find(']')?;
        return rest[close + 1..].strip_prefix(':')?.parse().ok();
    }
    if text.matches(':').count() == 1 {
        let (_, port) = text.rsplit_once(':')?;
        return port.parse().ok();
    }
    None
}

fn invalid_host(host: &str) -> SnmpInputError {
    SnmpInputError::Target {
        field: "host".into(),
        value: Some(host.to_owned()),
        reason: "host must not be empty".into(),
    }
}

fn invalid_port(port: &str) -> SnmpInputError {
    SnmpInputError::Target {
        field: "port".into(),
        value: Some(port.to_owned()),
        reason: "expected an integer in 1..=65535".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_trims_text_before_forwarding_it() {
        let address = Target::from("  [::1]:1161  ");
        assert!(matches!(
            address.to_async_snmp().unwrap(),
            async_snmp::Target::Address(address) if address == "[::1]:1161"
        ));

        let host_port = Target::HostPort("  localhost  ".into(), 1161);
        assert!(matches!(
            host_port.to_async_snmp().unwrap(),
            async_snmp::Target::HostPort(host, 1161) if host == "localhost"
        ));
    }

    #[test]
    fn socket_target_preserves_ipv6_scope_id() {
        let address: SocketAddr = "[fe80::1%2]:1161".parse().unwrap();
        let target = Target::from(address);
        assert!(matches!(
            target.to_async_snmp().unwrap(),
            async_snmp::Target::HostPort(host, 1161) if host == "fe80::1%2"
        ));
    }
}
