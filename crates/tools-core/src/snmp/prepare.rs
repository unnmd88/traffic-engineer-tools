use std::{net::SocketAddr, time::Duration};

use super::{
    Community, PreparedGet, PreparedSet, SnmpClient, SnmpClientConfig, SnmpError, SnmpGetRequest,
    SnmpSetRequest, SnmpWriteAccess,
};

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

/// Opens the client and resolves the remaining instance OIDs for a validated GET.
///
/// Call [PreparedGet::execute] to read the selected OIDs.
///
/// # Errors
///
/// Returns an error if the client cannot be created or SCN discovery or address
/// resolution fails.
pub async fn prepare_get(
    request: SnmpGetRequest,
    options: SnmpRequestOptions,
) -> Result<PreparedGet, SnmpError> {
    tracing::info!("Creating SNMP read client");
    let client = connect(request.target.address(), request.community, options).await?;
    let items = request.plan.finish(&client).await?;
    Ok(PreparedGet::new(client, request.target.profile(), items))
}

/// Opens the client and resolves any remaining OIDs and values for a validated SET.
///
/// Discovery uses the read community when supplied and the write community otherwise.
/// Call [PreparedSet::execute] to send the SET.
///
/// # Errors
///
/// Returns an error if a required client cannot be created, SCN discovery fails,
/// or the resolved address or value is invalid.
pub async fn prepare_set(
    request: SnmpSetRequest,
    options: SnmpRequestOptions,
) -> Result<PreparedSet, SnmpError> {
    let profile = request.target.profile();
    let clients = prepare_write_clients(
        request.target.address(),
        request.access,
        options,
        request.plan.needs_discovery(),
    )
    .await?;
    let items = request
        .plan
        .finish(clients.reader())
        .await?
        .into_iter()
        .enumerate()
        .map(|(pos, (oid, binding))| {
            let value = binding.finish(pos, &oid, profile)?;
            Ok((oid, value))
        })
        .collect::<Result<Vec<_>, SnmpError>>()?;
    Ok(PreparedSet::new(clients.writer, items))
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
    target: SocketAddr,
    access: SnmpWriteAccess,
    options: SnmpRequestOptions,
    needs_reader: bool,
) -> Result<WriteClients, SnmpError> {
    tracing::info!("Creating SNMP write client");
    let writer = connect(target, access.write, options).await?;
    let reader = match access.read {
        Some(community) if needs_reader && community != writer.config().community => {
            tracing::info!("Creating a separate SNMP read client");
            Some(connect(target, community, options).await?)
        }
        _ => None,
    };
    Ok(WriteClients { writer, reader })
}

async fn connect(
    target: SocketAddr,
    community: Community,
    options: SnmpRequestOptions,
) -> Result<SnmpClient, SnmpError> {
    SnmpClient::new(SnmpClientConfig {
        target,
        community,
        timeout: options.timeout,
        retries: 0,
        retry_delay: Duration::ZERO,
    })
    .await
}
