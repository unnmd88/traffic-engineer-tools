//! Resolve a Potok UG405 instance OID for use in a MIB browser.

use tools_core::{
    Scn,
    snmp2::{
        objects::{Address, plan_address},
        profiles::POTOK_UG405,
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
    println!("Copy into the MIB browser: {instance}");
    Ok(())
}
