//! Try any of the built-in scenarios with an SNMP agent on a test bench.

use anyhow::{Context, bail};
use std::time::Duration;
use tools_core::{
    snmp2::{
        Target,
        client::{ReadSession, WriteSession},
        objects::{Address, ObjectIndex},
        profiles,
        scenarios::{self, Get, PhaseCycle, PhaseStep, RequestPhase, Set, SetItem},
    },
    stage::Stage,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        for scenario in scenarios::catalog() {
            println!("{}  {}", scenario.id, scenario.description);
        }
        println!(
            "Usage: snmp2_scenarios <scenario> <profile> <test-agent:port> <community> [inputs]"
        );
        return Ok(());
    }

    let [id, profile, agent, community, inputs @ ..] = args.as_slice() else {
        bail!("supply a scenario, profile, test agent, and community");
    };
    let descriptor = scenarios::find(id).context("unknown scenario")?;
    let profile = profiles::find(profile).context("unknown profile")?;
    if !descriptor.supports(Some(profile)) {
        bail!("{id} is unsupported for {}", profile.name());
    }

    let target = Target::new(agent.as_str()).with_profile(profile);
    match (id.as_str(), inputs) {
        ("get", inputs) => {
            let address = match inputs {
                [] => Address::named("stage"),
                [address] => Address::parse(address, None)?,
                [object, ring] => {
                    Address::named_with_index(object, ObjectIndex::ring(ring.parse()?)?)
                }
                _ => bail!("get accepts an optional address and ring number"),
            };
            let plan = Get::new(target, [address]).plan()?;
            let prepared = plan.prepare(&ReadSession::new(community.as_str())).await?;
            for sample in prepared.execute().await? {
                println!("{} = {}", sample.oid, sample.raw_value);
                if let Some(decoded) = sample.decoded {
                    println!("Decoded: {}", decoded?);
                }
            }
        }
        ("set", [object, text]) => {
            let plan =
                Set::new(target, [SetItem::profile_text(Address::named(object), text)]).plan()?;
            let mut prepared = plan.prepare(&WriteSession::new(community.as_str())).await?;
            for (oid, value) in prepared.bindings() {
                println!("SET {oid} = {value}");
            }
            prepared.execute().await?;
            println!("SET acknowledged");
        }
        ("request_phase", [stage]) => {
            let plan = RequestPhase::new(target, stage.parse()?).plan()?;
            let mut prepared = plan.prepare(&WriteSession::new(community.as_str())).await?;
            let reply = prepared.execute().await?;
            println!("Phase {} request acknowledged", reply.stage);
        }
        ("phase_cycle", [first, second]) => {
            let steps = [first, second].map(|stage| {
                Ok::<_, anyhow::Error>(PhaseStep {
                    stage: stage.parse::<Stage>()?,
                    duration: Duration::from_secs(1),
                })
            });
            let [first, second] = steps;
            let plan = PhaseCycle::new(target, [first?, second?]).plan()?;
            let mut prepared = plan.prepare(&WriteSession::new(community.as_str())).await?;
            prepared.execute().await?;
            println!("Both phase requests acknowledged and their waits elapsed");
        }
        _ => bail!(
            "Pass an object and value for set, one phase for request_phase, or two phases for phase_cycle"
        ),
    }
    Ok(())
}
