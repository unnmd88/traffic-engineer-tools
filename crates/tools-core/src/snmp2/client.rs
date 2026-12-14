//! Low-level SNMP exchanges and session settings for prepared scenarios.

use std::{net::SocketAddr, time::Duration};

use thiserror::Error;

use crate::Scn;

use super::{
    Community, SnmpError, SnmpInputError, SnmpValue, Target, objects::AddressError,
    site_id::PlannedDiscovery,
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
            read: &self.community,
            timeout: self.timeout,
            retain_reader: false,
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

    /// Uses a separate community for discovery and procedure reads.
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
            read: self.read.as_ref().unwrap_or(&self.write),
            timeout: self.timeout,
            retain_reader: false,
        }
    }
}

pub(super) struct SessionOptions<'a> {
    primary: &'a Community,
    read: &'a Community,
    timeout: Duration,
    retain_reader: bool,
}

impl SessionOptions<'_> {
    pub(super) fn retain_reader(mut self, retain: bool) -> Self {
        self.retain_reader = retain;
        self
    }
}

/// A scenario could not prepare its connection or resolve its pending addresses.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PrepareError {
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
    reader: Option<SnmpClient>,
}

impl Session {
    pub(super) async fn open(
        target: Target,
        options: SessionOptions<'_>,
        discovery: Option<(&'static str, PlannedDiscovery)>,
    ) -> Result<Self, SnmpError> {
        let client = connect(target.endpoint, options.primary, options.timeout).await?;
        let reader =
            if (discovery.is_some() || options.retain_reader) && options.read != options.primary {
                Some(connect(client.socket_addr().into(), options.read, options.timeout).await?)
            } else {
                None
            };
        let scn = if let Some((profile, discovery)) = discovery {
            Some(
                discovery
                    .read(profile, reader.as_ref().unwrap_or(&client))
                    .await?,
            )
        } else {
            target.scn
        };

        let reader = reader.filter(|_| options.retain_reader);
        Ok(Self {
            client,
            scn,
            reader,
        })
    }

    pub(super) fn reader(&self) -> &SnmpClient {
        self.reader.as_ref().unwrap_or(&self.client)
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
