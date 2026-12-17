//! Low-level SNMP exchanges and reusable clients for one agent.

use std::{net::SocketAddr, time::Duration};

use super::{Community, SnmpError};

pub use crate::snmp::{SnmpClient, SnmpClientConfig, SnmpVarbind, Target as Endpoint};

/// Communities and per-exchange timeout for an SNMP session.
#[derive(Debug, Clone)]
pub struct SessionOptions {
    community: Community,
    read_community: Option<Community>,
    timeout: Duration,
}

impl SessionOptions {
    /// Uses one community for all exchanges and the client default timeout.
    pub fn new(community: impl Into<Community>) -> Self {
        Self {
            community: community.into(),
            read_community: None,
            timeout: async_snmp::DEFAULT_TIMEOUT,
        }
    }

    /// Uses a different community for reads, including SCN discovery.
    #[must_use]
    pub fn with_read_community(mut self, community: impl Into<Community>) -> Self {
        self.read_community = Some(community.into());
        self
    }

    /// Sets the per-exchange timeout.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// Open clients for exchanging SNMP messages with one agent.
pub struct Session {
    primary: SnmpClient,
    reader: Option<SnmpClient>,
}

impl Session {
    /// Opens clients for an agent, using port 161 when no port is supplied.
    ///
    /// Both communities use the same resolved address. Opening the session
    /// does not send an SNMP request.
    pub async fn open(
        endpoint: impl Into<Endpoint>,
        options: &SessionOptions,
    ) -> Result<Self, SnmpError> {
        let endpoint = crate::snmp::target::validate_target(endpoint.into())?;
        let primary = connect(endpoint, &options.community, options.timeout).await?;
        let reader = match &options.read_community {
            Some(community) if community != &options.community => {
                Some(connect(primary.socket_addr().into(), community, options.timeout).await?)
            }
            _ => None,
        };
        Ok(Self { primary, reader })
    }

    /// Returns the client used for reads and SCN discovery.
    pub fn read_client(&self) -> &SnmpClient {
        self.reader.as_ref().unwrap_or(&self.primary)
    }

    /// Returns the client configured with the primary community.
    pub const fn write_client(&self) -> &SnmpClient {
        &self.primary
    }

    /// Returns the resolved agent address.
    pub fn peer_addr(&self) -> SocketAddr {
        self.primary.socket_addr()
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
