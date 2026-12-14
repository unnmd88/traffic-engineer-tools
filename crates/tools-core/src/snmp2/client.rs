//! Low-level SNMP exchanges and session settings for prepared scenarios.

use std::{net::SocketAddr, time::Duration};

use thiserror::Error;

use crate::Scn;

use super::{
    Community, SnmpError, SnmpInputError, SnmpValue, SnmpValueType, Target,
    objects::{AddressError, plan_object},
};

pub use crate::snmp::{SnmpClient, SnmpClientConfig, SnmpVarbind, Target as Endpoint};

pub(super) fn validate_set_value(value: &SnmpValue) -> Result<(), SnmpInputError> {
    async_snmp::Value::try_from(value).map(|_| ())
}

/// Credentials and per-exchange timeout for a read scenario.
#[derive(Debug, Clone)]
pub struct ReadSession {
    community: Community,
    timeout: Duration,
}

impl ReadSession {
    /// Uses the given community and the client default exchange timeout.
    pub fn new(community: impl Into<Community>) -> Self {
        Self {
            community: community.into(),
            timeout: async_snmp::DEFAULT_TIMEOUT,
        }
    }

    /// Sets the per-exchange timeout, including SCN discovery.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub(super) fn options(&self) -> SessionOptions<'_> {
        SessionOptions {
            primary: &self.community,
            discovery: &self.community,
            timeout: self.timeout,
        }
    }
}

/// Credentials and per-exchange timeout for a write scenario.
#[derive(Debug, Clone)]
pub struct WriteSession {
    write: Community,
    read: Option<Community>,
    timeout: Duration,
}

impl WriteSession {
    /// Uses one community for writes and associated reads and the default exchange timeout.
    pub fn new(community: impl Into<Community>) -> Self {
        Self {
            write: community.into(),
            read: None,
            timeout: async_snmp::DEFAULT_TIMEOUT,
        }
    }

    /// Uses a separate read community for SCN discovery.
    #[must_use]
    pub fn with_read_community(mut self, community: impl Into<Community>) -> Self {
        self.read = Some(community.into());
        self
    }

    /// Sets the per-exchange timeout, including SCN discovery.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub(super) fn options(&self) -> SessionOptions<'_> {
        SessionOptions {
            primary: &self.write,
            discovery: self.read.as_ref().unwrap_or(&self.write),
            timeout: self.timeout,
        }
    }
}

pub(super) struct SessionOptions<'a> {
    primary: &'a Community,
    discovery: &'a Community,
    timeout: Duration,
}

/// A scenario could not prepare its connection or resolve its pending addresses.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PrepareError {
    /// The plan needs an SCN and the target offers no discovery method.
    #[error("the plan needs an SCN; supply one or select a profile with SCN discovery")]
    DiscoveryUnavailable,
    /// An instance address could not be completed.
    #[error(transparent)]
    Address(#[from] AddressError),
    /// Opening a client or reading the SCN failed.
    #[error(transparent)]
    Snmp(#[from] SnmpError),
}

pub(super) struct Session {
    pub(super) client: SnmpClient,
    pub(super) scn: Option<Scn>,
}

impl Session {
    pub(super) async fn open(
        target: Target,
        options: SessionOptions<'_>,
        needs_scn: bool,
    ) -> Result<Self, PrepareError> {
        let discovery = if needs_scn {
            let (name, source) = target
                .profile
                .and_then(|profile| profile.scn_source.map(|source| (profile.name(), source)))
                .ok_or(PrepareError::DiscoveryUnavailable)?;
            Some((name, plan_object(source, None, None)?.resolve(None)?))
        } else {
            None
        };

        let client = connect(target.endpoint, options.primary, options.timeout).await?;
        let scn = if let Some((profile, oid)) = discovery {
            let reader = if options.primary == options.discovery {
                client.clone()
            } else {
                connect(client.socket_addr().into(), options.discovery, options.timeout).await?
            };
            let binding = reader.get(&oid).await?;
            let error = |reason| SnmpError::ScnDiscovery {
                profile: profile.to_owned(),
                oid: Some(oid.to_string()),
                reason,
            };
            let bytes = binding.value.as_bytes().ok_or_else(|| {
                error(format!(
                    "expected OctetString or Opaque, got {}",
                    SnmpValueType::from(&binding.value)
                ))
            })?;
            Some(Scn::from_bytes(bytes).map_err(|source| error(source.to_string()))?)
        } else {
            target.scn
        };

        Ok(Self { client, scn })
    }

    pub(super) fn peer_addr(&self) -> SocketAddr {
        self.client.socket_addr()
    }
}

async fn connect(
    target: Endpoint,
    community: &Community,
    timeout: Duration,
) -> Result<SnmpClient, SnmpError> {
    SnmpClient::new(SnmpClientConfig {
        target,
        community: community.clone(),
        timeout,
        retries: 0,
        retry_delay: Duration::ZERO,
    })
    .await
}
