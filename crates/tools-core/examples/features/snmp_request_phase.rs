//! Request one phase on a Peek UG405, Potok UG405, or Swarco controller.
//!
//! Set `SNMP_WRITE_COMMUNITY` and, if reads use a separate community,
//! `SNMP_READ_COMMUNITY`. Supply the profile, controller address, and phase number.
//!
//! `cargo run -p tools-core --example snmp_request_phase -- peek 127.0.0.1:1163 2`

use std::env;

use anyhow::{Context, Result, bail};
use tools_core::{
    snmp::{Operation, ScenarioOutcome, ScenarioSpec, SnmpWriteAccess, TargetSpec, run},
    stage::Stage,
};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [profile, target, stage] = args.as_slice() else {
        bail!(
            "usage: snmp_request_phase <peek|potok_ug405|swarco> <controller-ip:port> <phase-number>"
        );
    };
    let stage: Stage = stage.parse().context("invalid phase number")?;
    let write_community = env::var("SNMP_WRITE_COMMUNITY")
        .context("set SNMP_WRITE_COMMUNITY to the controller's write community")?;
    let access = SnmpWriteAccess::new(write_community);
    let access = match env::var("SNMP_READ_COMMUNITY") {
        Ok(community) => access.with_read_community(community),
        Err(env::VarError::NotPresent) => access,
        Err(error) => return Err(error).context("could not read SNMP_READ_COMMUNITY"),
    };
    let spec = ScenarioSpec {
        target: TargetSpec {
            profile: Some(profile.clone()),
            ..TargetSpec::new(target.as_str())
        },
        operation: Operation::RequestPhase { access, stage },
    };
    if let ScenarioOutcome::PhaseAcknowledged { stage } = run(spec, Default::default()).await? {
        println!("{target} acknowledged the request for phase {stage}");
    }
    Ok(())
}
