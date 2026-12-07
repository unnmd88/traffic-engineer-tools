//! Request phases 1 and 2 on a local Swarco test agent and wait after each
//! acknowledgement.
//!
//! Set `SNMP_WRITE_COMMUNITY` for the agent at 127.0.0.1:1161, then run
//! `cargo run -p tools-core --example snmp_phase_cycle`.

use std::{env, time::Duration};

use tools_core::{
    snmp::{PhaseCycle, PhaseStep, SnmpProfile, SnmpTarget, SnmpWriteAccess, prepare_phase_cycle},
    stage::Stage,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let community = env::var("SNMP_WRITE_COMMUNITY")?.parse()?;
    let cycle = PhaseCycle {
        target: SnmpTarget::new(([127, 0, 0, 1], 1161).into()).with_profile(SnmpProfile::Swarco),
        access: SnmpWriteAccess::new(community),
        steps: vec![
            PhaseStep {
                stage: Stage::new(1),
                duration: Duration::from_secs(10),
            },
            PhaseStep {
                stage: Stage::new(2),
                duration: Duration::from_secs(20),
            },
        ],
    };

    let mut prepared = prepare_phase_cycle(cycle, Default::default()).await?;
    prepared.execute().await?;
    println!("The controller acknowledged both commands and the cycle completed");
    Ok(())
}
