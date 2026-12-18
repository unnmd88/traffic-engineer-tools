//! Sketch of a repeatable SNMP polling scenario built on the offline plan API.

use std::time::Duration;

use tools_core::snmp2::{
    client::{Client, ClientConfig},
    objects::{Address, UtcTimestamp},
    plan::{Plan, PlanItem, PreparedGet, plan},
    profiles::POTOK_UG405,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let client = Client::connect(ClientConfig::new("127.0.0.1:161", "public")).await?;

    // Plan a scalar and a UTC stage at 01:00 for a Potok controller.
    let planned = plan(
        Some(&POTOK_UG405),
        [
            PlanItem::from(Address::Named { object: "mode".into() }),
            PlanItem::from(Address::NamedUtc {
                object: "stage".into(),
                timestamp: UtcTimestamp::at_time(Duration::from_secs(3600))?,
            }),
        ],
    )?;

    // The UTC stage needs a site: discover the SCN to complete the plan.
    let ready = match planned {
        Plan::Ready(ready) => ready,
        Plan::NeedsScn(pending) => pending.resolve(&client).await?,
    };

    // Prepare once, then poll repeatedly at a fixed tempo.
    let get = PreparedGet::new(ready, client.clone());
    for _ in 0..3 {
        for sample in get.execute().await? {
            let name = sample.name.as_deref().unwrap_or("<unnamed>");
            match sample.value {
                Some(value) => println!("{name} = {value}"),
                None => println!("{name} = {}", sample.raw),
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
}
