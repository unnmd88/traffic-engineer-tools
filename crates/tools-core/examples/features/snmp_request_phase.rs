//! Request one phase on a Peek UG405, Potok UG405, or Swarco controller.
//!
//! Set `SNMP_WRITE_COMMUNITY` and, if reads use a separate community,
//! `SNMP_READ_COMMUNITY`. Supply the profile, controller address, and phase number.
//!
//! `cargo run -p tools-core --example snmp_request_phase -- peek 127.0.0.1:1163 2`

use std::{env, net::SocketAddr};

use anyhow::{Context, Result, bail};
use tools_core::{
    snmp::{
        DeviceProfile, ScnSource, SnmpPhaseControlSpec, SnmpTarget, SnmpWriteAccess,
        prepare_phase_control,
    },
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
    let profile = DeviceProfile::by_name(profile)
        .with_context(|| format!("unknown SNMP profile '{profile}'"))?;
    let target: SocketAddr = target.parse().context("invalid controller address")?;
    let stage: Stage = stage.parse().context("invalid phase number")?;
    let write_community = env::var("SNMP_WRITE_COMMUNITY")
        .context("set SNMP_WRITE_COMMUNITY to the controller's write community")?;
    let access = SnmpWriteAccess::new(write_community);
    let access = match env::var("SNMP_READ_COMMUNITY") {
        Ok(community) => access.with_read_community(community),
        Err(env::VarError::NotPresent) => access,
        Err(error) => return Err(error).context("could not read SNMP_READ_COMMUNITY"),
    };
    let mut device = SnmpTarget::new(target).with_profile(profile);
    if profile.supports_scn_discovery() {
        device = device.with_scn_source(ScnSource::Discover);
    }
    let spec = SnmpPhaseControlSpec::try_new(device, access)?;
    let mut controller = prepare_phase_control(spec, Default::default()).await?;
    controller.request_phase(&stage).await?;
    println!("{target} acknowledged the request for phase {stage}");
    Ok(())
}
