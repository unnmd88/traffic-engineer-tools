//! Request phases 1 and 2 on a local Swarco test agent and wait after each
//! acknowledgement.
//!
//! Set `SNMP_WRITE_COMMUNITY` for the agent at 127.0.0.1:1161, then run
//! `cargo run -p tools-core --example snmp_phase_cycle`.

use std::{env, time::Duration};

use tools_core::{
    snmp::{Operation, PhaseStep, ScenarioSpec, TargetSpec},
    stage::Stage,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let community = env::var("SNMP_WRITE_COMMUNITY")?;
    let cycle = ScenarioSpec {
        target: TargetSpec {
            profile: Some("swarco".into()),
            ..TargetSpec::new("127.0.0.1:1161")
        },
        operation: Operation::PhaseCycle {
            access: community.into(),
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
        },
    };

    let mut prepared = cycle.plan()?.prepare(Default::default()).await?;
    prepared.execute().await?;
    println!("The controller acknowledged both commands and the cycle completed");
    Ok(())
}
