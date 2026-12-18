use std::{fs, path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use tools_core::{
    Scn,
    snmp2::{
        client::{SnmpClient, SnmpClientConfig},
        objects::{Address, UtcTimestamp},
        plan::{Plan, PlanItem, PreparedGet, plan},
        profiles,
    },
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    target: String,
    community: String,
    profile: Option<String>,
    scn: Option<String>,
    #[serde(with = "humantime_serde")]
    timeout: Duration,
    oids: Vec<OidConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OidConfig {
    oid: String,
    label: Option<String>,
    #[serde(default, with = "humantime_serde")]
    utc_time: Option<Duration>,
}

pub async fn run(path: &Path) -> Result<()> {
    let yaml = fs::read_to_string(path)
        .with_context(|| format!("Read GET configuration {}", path.display()))?;
    let config: Config =
        serde_path_to_error::deserialize(serde_norway::Deserializer::from_str(&yaml))
            .with_context(|| format!("Parse GET configuration {}", path.display()))?;
    ensure!(!config.timeout.is_zero(), "timeout must be positive");

    let profile = config
        .profile
        .as_deref()
        .map(|name| profiles::find(name).with_context(|| format!("Unknown profile {name}")))
        .transpose()?;
    let scn = config.scn.as_deref().map(Scn::from_str).transpose()?;
    let items: Vec<PlanItem> = config
        .oids
        .into_iter()
        .enumerate()
        .map(|(position, item)| -> Result<_> {
            let timestamp = item
                .utc_time
                .map(UtcTimestamp::at_time)
                .transpose()
                .with_context(|| format!("Read oids[{position}].utc_time"))?;
            let address = match timestamp {
                Some(timestamp) => Address::NamedUtc {
                    object: item.oid.trim().to_owned(),
                    timestamp,
                },
                None => Address::parse(&item.oid)
                    .with_context(|| format!("Read oids[{position}].oid"))?,
            };
            Ok(PlanItem::new(address, item.label))
        })
        .collect::<Result<Vec<_>>>()?;
    let plan = plan(profile, items)?;

    let client = SnmpClient::new(SnmpClientConfig {
        target: config.target.into(),
        community: config.community.into(),
        timeout: config.timeout,
        retries: 0,
        retry_delay: Duration::ZERO,
    })
    .await?;

    let ready = match plan {
        Plan::Ready(ready) => ready,
        Plan::NeedsScn(pending) => {
            let scn = match scn {
                Some(scn) => scn,
                None => pending
                    .discover_scn(&client)
                    .await
                    .context("Discover SCN")?,
            };
            println!("SCN: {scn}");
            pending.with_scn(&scn).context("Resolve SCN")?
        }
    };

    let get = PreparedGet::new(ready, client.clone());
    let samples = get.execute().await.context("Execute SNMP GET")?;

    for sample in samples {
        if let Some(name) = sample.name {
            println!("{name}");
        }
        println!("  {} = {}", sample.oid, sample.raw);
        if let Some(value) = sample.value {
            println!("  Decoded: {value}");
        }
        if let Some(error) = sample.decode_error {
            println!("  Decode error: {error}");
        }
    }
    Ok(())
}
