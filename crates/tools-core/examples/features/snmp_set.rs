//! Write `sysContact.0` on a local writable SNMPv2c test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_set`.

use tools_core::snmp::{Operation, ScenarioSpec, SetItemSpec, TargetSpec, run};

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
    run(spec, Default::default()).await?;
    println!("Agent accepted sysContact.0 = Traffic lab");
    Ok(())
}
