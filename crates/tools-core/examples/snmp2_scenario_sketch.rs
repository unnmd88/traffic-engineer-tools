//! Scratch example for drafting an SNMP scenario.

use std::time::Duration;

use tools_core::{
    snmp::{SnmpClient, SnmpClientConfig, Target},
    snmp2::{
        objects::{Address, UtcTimestamp},
        plan::{Plan, PlanItem, plan},
        profiles::POTOK_UG405,
    },
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let profile = Some(&POTOK_UG405);
    let config = SnmpClientConfig {
        target: Target::Address("127.0.0.1:161".to_string()),
        community: "public".into(),
        timeout: Duration::from_secs(1),
        retries: 1,
        retry_delay: Duration::from_millis(200),
    };
    let _transport = SnmpClient::new(config).await?;

    let addresses = vec![
        Address::Named {
            object: "mode".into(),
        },
        Address::NamedUtc {
            object: "stage".into(),
            timestamp: UtcTimestamp::at_time(Duration::from_secs(3600))?,
        },
    ];

    let planned = plan(profile, addresses.into_iter().map(PlanItem::from))?;
    match planned {
        Plan::Ready(ready) => {
            let _ = ready.items();
        }
        Plan::NeedsScn(pending) => {
            // TODO: pending.resolve(&client).await or pending.with_scn(&scn).
            let _ = pending;
        }
    }
    Ok(())
}
