//! Resolve Potok UG405 and Signal SXTP instance OIDs for use in a MIB browser.

use tools_core::{
    Scn,
    snmp2::{
        objects::{Address, ObjectIndex, plan_address},
        profiles::{POTOK_UG405, SIGNAL_SXTP},
    },
};

fn main() -> anyhow::Result<()> {
    let scn = Scn::from_str("CO101")?;
    let address = Address::parse("utcReplyGn", None)?;
    let plan = plan_address(Some(&POTOK_UG405), address, None)?;
    if let Some((base, index)) = plan.pending_scn() {
        println!("Base OID {base} needs an SCN at UTC index {}", index.arc());
    }
    let instance = plan.resolve(Some(&scn))?;
    println!("Current Potok phase for SCN {scn} is at {instance}");

    let address = Address::named_with_index("ring_stage", ObjectIndex::ring(2)?);
    let instance = plan_address(Some(&SIGNAL_SXTP), address, None)?.resolve(None)?;
    println!("Current Signal phase for ring 2 is at {instance}");
    Ok(())
}
