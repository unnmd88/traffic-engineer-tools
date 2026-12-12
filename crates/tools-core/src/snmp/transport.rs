use std::time::Duration;

use super::{Community, SnmpClient, SnmpClientConfig, SnmpError, SnmpWriteAccess, Target};

/// Transport settings for preparing and executing an SNMP request.
#[derive(Debug, Clone, Copy)]
pub struct SnmpRequestOptions {
    /// Timeout for each SNMP exchange, including SCN discovery when required.
    pub timeout: Duration,
}

impl Default for SnmpRequestOptions {
    fn default() -> Self {
        Self {
            timeout: async_snmp::DEFAULT_TIMEOUT,
        }
    }
}

pub(super) struct WriteClients {
    pub(super) writer: SnmpClient,
    pub(super) reader: Option<SnmpClient>,
}

impl WriteClients {
    pub(super) fn reader(&self) -> &SnmpClient {
        self.reader.as_ref().unwrap_or(&self.writer)
    }
}

pub(super) async fn prepare_write_clients(
    target: impl Into<Target>,
    access: SnmpWriteAccess,
    options: SnmpRequestOptions,
    needs_reader: bool,
) -> Result<WriteClients, SnmpError> {
    tracing::info!("Creating SNMP write client");
    let writer = connect(target, access.write, options).await?;
    let reader = match access.read {
        Some(community) if needs_reader && community != writer.config().community => {
            tracing::info!("Creating a separate SNMP read client");
            Some(connect(writer.socket_addr(), community, options).await?)
        }
        _ => None,
    };
    Ok(WriteClients { writer, reader })
}

pub(super) async fn connect(
    target: impl Into<Target>,
    community: Community,
    options: SnmpRequestOptions,
) -> Result<SnmpClient, SnmpError> {
    SnmpClient::new(SnmpClientConfig {
        target: target.into(),
        community,
        timeout: options.timeout,
        retries: 0,
        retry_delay: Duration::ZERO,
    })
    .await
}
