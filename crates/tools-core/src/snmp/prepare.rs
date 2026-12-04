use std::{net::IpAddr, time::Duration};

use super::{
    Community, PreparedGet, PreparedSet, SnmpClient, SnmpClientConfig, SnmpError, SnmpGetSpec,
    SnmpProfile, SnmpSetSpec, resolve,
};
use crate::Scn;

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

/// Resolves the selected GET items and creates their SNMP client.
///
/// Preparation reads the site identifier when an OID needs an SCN index.
/// Call [`PreparedGet::execute`] to read the selected OIDs.
///
/// # Example
///
/// ```no_run
/// # async fn read() -> Result<(), Box<dyn std::error::Error>> {
/// use tools_core::snmp::{RawSnmpOidItem, SnmpGetSpec, prepare_get};
///
/// let spec = SnmpGetSpec::from_raw(
///     "127.0.0.1".into(),
///     1161,
///     "public".into(),
///     Some("swarco".into()),
///     vec![RawSnmpOidItem { name: None, oid: "group_state".into() }],
/// )?;
/// let request = prepare_get(spec, Default::default()).await?;
/// let samples = request.execute().await?;
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// Returns an error if the client cannot be created, SCN discovery fails,
/// or an OID cannot be resolved.
pub async fn prepare_get(
    spec: SnmpGetSpec,
    options: SnmpRequestOptions,
) -> Result<PreparedGet, SnmpError> {
    let (host, port, community, profile, items) = spec.into_parts();
    let plan = resolve::plan_get(profile, items);
    let client = connect(host, port, community, options).await?;
    let scn = discover_scn(plan.scn_profile(), &client, None).await?;

    Ok(PreparedGet::new(client, plan.resolve(scn.as_ref())?))
}

/// Resolves the selected SET items and creates their SNMP client.
///
/// If an OID needs an SCN index, discovery uses the read community when
/// supplied and the write community otherwise. Call [`PreparedSet::execute`]
/// to send the SET.
///
/// # Errors
///
/// Returns an error if a required client cannot be created, SCN discovery
/// fails, or an OID cannot be resolved.
pub async fn prepare_set(
    spec: SnmpSetSpec,
    options: SnmpRequestOptions,
) -> Result<PreparedSet, SnmpError> {
    let (host, port, community_r, community_w, profile, items) = spec.into_parts();
    let plan = resolve::plan_set(profile, items);
    let client = connect(host, port, community_w, options).await?;
    let scn = discover_scn(plan.scn_profile(), &client, community_r).await?;

    Ok(PreparedSet::new(client, plan.resolve(scn.as_ref())?))
}

async fn connect(
    host: IpAddr,
    port: u16,
    community: Community,
    options: SnmpRequestOptions,
) -> Result<SnmpClient, SnmpError> {
    SnmpClient::new(SnmpClientConfig {
        target: host,
        port,
        community,
        timeout: options.timeout,
        retries: 0,
        retry_delay: Duration::ZERO,
    })
    .await
}

async fn discover_scn(
    profile: Option<SnmpProfile>,
    client: &SnmpClient,
    read_community: Option<Community>,
) -> Result<Option<Scn>, SnmpError> {
    let Some(profile) = profile else {
        return Ok(None);
    };

    let reader = match read_community {
        Some(community) if community != client.config().community => {
            SnmpClient::new(SnmpClientConfig {
                community,
                ..client.config().clone()
            })
            .await?
        }
        _ => client.clone(),
    };
    profile.discover_scn(&reader).await.map(Some)
}
