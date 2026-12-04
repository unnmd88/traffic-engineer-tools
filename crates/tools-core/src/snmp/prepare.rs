use std::{future::Future, net::IpAddr, time::Duration};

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

#[derive(Clone, Copy)]
pub(crate) enum PreparationStep {
    ReadClient,
    WriteClient,
    DiscoverScn,
    ResolveOids,
}

/// Applies the caller's progress and timing policy to preparation steps.
pub(crate) trait PreparationRunner: Sync {
    type Error: Send;

    fn run<T: Send>(
        &self,
        step: PreparationStep,
        execute: impl Future<Output = Result<T, SnmpError>> + Send,
    ) -> impl Future<Output = Result<T, Self::Error>> + Send;

    fn read_scn(
        &self,
        profile: SnmpProfile,
        client: &SnmpClient,
    ) -> impl Future<Output = Result<Scn, Self::Error>> + Send {
        async move {
            self.run(PreparationStep::DiscoverScn, profile.discover_scn(client))
                .await
        }
    }
}

struct DirectPreparation;

impl PreparationRunner for DirectPreparation {
    type Error = SnmpError;

    fn run<T: Send>(
        &self,
        _step: PreparationStep,
        execute: impl Future<Output = Result<T, SnmpError>> + Send,
    ) -> impl Future<Output = Result<T, Self::Error>> + Send {
        execute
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
    prepare_get_with(spec, options, &DirectPreparation).await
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
    prepare_set_with(spec, options, &DirectPreparation).await
}

pub(crate) async fn prepare_get_with<R: PreparationRunner>(
    spec: SnmpGetSpec,
    options: SnmpRequestOptions,
    runner: &R,
) -> Result<PreparedGet, R::Error> {
    let (host, port, community, profile, items) = spec.into_parts();
    let plan = resolve::plan_get(profile, items);
    let client = runner
        .run(PreparationStep::ReadClient, connect(host, port, community, options))
        .await?;
    let scn = discover_scn(plan.scn_profile(), &client, None, runner).await?;
    runner
        .run(PreparationStep::ResolveOids, async {
            Ok(PreparedGet::new(client, plan.resolve(scn.as_ref())?))
        })
        .await
}

pub(crate) async fn prepare_set_with<R: PreparationRunner>(
    spec: SnmpSetSpec,
    options: SnmpRequestOptions,
    runner: &R,
) -> Result<PreparedSet, R::Error> {
    let (host, port, community_r, community_w, profile, items) = spec.into_parts();
    let plan = resolve::plan_set(profile, items);
    let client = runner
        .run(PreparationStep::WriteClient, connect(host, port, community_w, options))
        .await?;
    let scn = discover_scn(plan.scn_profile(), &client, community_r, runner).await?;
    runner
        .run(PreparationStep::ResolveOids, async {
            Ok(PreparedSet::new(client, plan.resolve(scn.as_ref())?))
        })
        .await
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

async fn discover_scn<R: PreparationRunner>(
    profile: Option<SnmpProfile>,
    client: &SnmpClient,
    read_community: Option<Community>,
    runner: &R,
) -> Result<Option<Scn>, R::Error> {
    let Some(profile) = profile else {
        return Ok(None);
    };

    let reader = match read_community {
        Some(community) if community != client.config().community => {
            runner
                .run(
                    PreparationStep::ReadClient,
                    SnmpClient::new(SnmpClientConfig {
                        community,
                        ..client.config().clone()
                    }),
                )
                .await?
        }
        _ => client.clone(),
    };
    runner.read_scn(profile, &reader).await.map(Some)
}
