//! Resolve Potok UG405 and Signal SXTP instance OIDs for use in a MIB browser.

use std::num::NonZeroU32;

use anyhow::bail;
use tools_core::{
    Scn,
    snmp2::{
        objects::Address,
        plan::{Plan, PlanItem, plan},
        profiles::{POTOK_UG405, SIGNAL_SXTP},
    },
};

fn main() -> anyhow::Result<()> {
    let names = ["mode", "stage"];
    let planned = plan(
        Some(&POTOK_UG405),
        names.map(|name| PlanItem::from(Address::Named { object: name.into() })),
    )?;
    let Plan::NeedsScn(pending) = planned else {
        bail!("Potok UTC objects should require a site");
    };
    let scn = Scn::from_str("CO101")?;
    let ready = pending.with_scn(&scn)?;
    for (name, item) in names.into_iter().zip(ready.items()) {
        println!("{name} = {}", item.oid);
    }

    let address = Address::NamedRing {
        object: "ring_stage".into(),
        ring: NonZeroU32::new(2).expect("non-zero ring"),
    };
    let planned = plan(Some(&SIGNAL_SXTP), [PlanItem::from(address)])?;
    let Plan::Ready(ready) = planned else {
        bail!("a ring address should be complete after planning");
    };
    for item in ready.items() {
        println!("Current Signal phase for ring 2 is at {}", item.oid);
    }
    Ok(())
}
