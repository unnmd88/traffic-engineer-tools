//! Read or write SNMP objects on a test agent using an optional device profile.

use std::num::NonZeroU32;

use anyhow::{Context, bail};
use tools_core::{
    Scn,
    snmp2::{
        SnmpOid,
        client::{Session, SessionOptions},
        objects::Address,
        plan::{Plan, PlanItem, PreparedGet, PreparedSet, Ready, SetValue, plan},
        profiles::{self},
    },
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [agent, community, profile, scn, operation, inputs @ ..] = args.as_slice() else {
        println!(
            "Usage: snmp2_requests <test-agent:port> <community> <profile|-> <SCN|-> <operation> [inputs]"
        );
        println!(
            "Operations: get <address> [...], get-ring <object> <ring>, set <object> <value>, set-oid <oid> <type> <value>"
        );
        return Ok(());
    };

    let profile = match profile.as_str() {
        "-" => None,
        name => Some(profiles::find(name).context("unknown profile")?),
    };
    let scn = match scn.as_str() {
        "-" => None,
        value => Some(Scn::from_str(value)?),
    };
    let options = SessionOptions::new(community.as_str());

    match (operation.as_str(), inputs) {
        ("get" | "get-ring", inputs) => {
            let items: Vec<PlanItem> = match (operation.as_str(), inputs) {
                ("get", inputs) => inputs
                    .iter()
                    .map(|value| Address::parse(value).map(PlanItem::from))
                    .collect::<Result<Vec<_>, _>>()?,
                ("get-ring", [object, ring]) => {
                    let ring = NonZeroU32::new(ring.parse::<u32>()?)
                        .context("ring must be positive")?;
                    vec![PlanItem::new(
                        Address::NamedRing {
                            object: object.to_owned(),
                            ring,
                        },
                        Some(format!("Ring {ring}")),
                    )]
                }
                _ => bail!("get-ring requires an object name and ring number"),
            };

            let session = Session::open(agent.as_str(), &options).await?;
            let ready = into_ready(plan(profile, items)?, &session, scn.as_ref()).await?;
            let get = PreparedGet::new(ready, session.read_client().clone());
            let samples = get.execute().await?;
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
        }
        ("set" | "set-oid", inputs) => {
            let (address, value) = match (operation.as_str(), inputs) {
                ("set", [object, text]) => (
                    Address::Named {
                        object: object.to_owned(),
                    },
                    SetValue::Text(text.clone()),
                ),
                ("set-oid", [oid, syntax, text]) => (
                    Address::Oid(SnmpOid::parse(oid)?),
                    SetValue::TypedText {
                        syntax: syntax.parse().map_err(anyhow::Error::msg)?,
                        text: text.clone(),
                    },
                ),
                _ => bail!("supply set <object> <value> or set-oid <oid> <type> <value>"),
            };

            let session = Session::open(agent.as_str(), &options).await?;
            let ready = into_ready(plan(profile, [PlanItem::from(address)])?, &session, scn.as_ref()).await?;
            let set = PreparedSet::new(ready, session.write_client().clone(), &[value])?;
            set.execute().await?;
            println!("SET acknowledged");
        }
        _ => bail!("unknown operation"),
    }
    Ok(())
}

async fn into_ready(plan: Plan, session: &Session, scn: Option<&Scn>) -> anyhow::Result<Ready> {
    match plan {
        Plan::Ready(ready) => Ok(ready),
        Plan::NeedsScn(pending) => match scn {
            Some(scn) => Ok(pending.with_scn(scn)?),
            None => Ok(pending.resolve(session.read_client()).await?),
        },
    }
}
