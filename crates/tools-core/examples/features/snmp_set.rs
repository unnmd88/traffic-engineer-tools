//! Write `sysContact.0` on a local writable SNMPv2c test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_set`.

use tools_core::snmp::{Operation, ScenarioOutcome, ScenarioSpec, SetItemSpec, TargetSpec};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    // The value is "Traffic lab" in hexadecimal octets.
    let contact = SetItemSpec::typed_text(
        "1.3.6.1.2.1.1.4.0",
        "octet_string",
        "54 72 61 66 66 69 63 20 6c 61 62",
    );
    let spec = ScenarioSpec {
        target: TargetSpec::new("127.0.0.1:1163"),
        operation: Operation::Set {
            access: "private".into(),
            items: vec![contact],
        },
    };
    let mut prepared = spec.plan()?.prepare(Default::default()).await?;
    println!("SNMP agent {}", prepared.peer_addr());
    if let Some(scn) = prepared.scn() {
        println!("SCN {scn}");
    }
    let request = prepared
        .as_set()
        .expect("a planned SET prepares a SET request");
    for (oid, value) in request.bindings() {
        println!("Will write {oid} = {value}");
    }

    let ScenarioOutcome::SetAcknowledged = prepared.execute().await? else {
        unreachable!("a SET scenario returns an acknowledgement");
    };
    println!("Agent accepted sysContact.0 = Traffic lab");
    Ok(())
}
