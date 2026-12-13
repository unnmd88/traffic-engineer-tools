//! Write `sysContact.0` on a local writable SNMPv2c test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_set`.

use tools_core::snmp::{SetItemSpec, SetRequest};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    // The value is "Traffic lab" in hexadecimal octets.
    let contact = SetItemSpec::typed_text(
        "1.3.6.1.2.1.1.4.0",
        "octet_string",
        "54 72 61 66 66 69 63 20 6c 61 62",
    );
    let request = SetRequest::new("127.0.0.1:1163", "private", [contact]);
    let prepared = request.plan()?.prepare(Default::default()).await?;
    println!("SNMP agent {}", prepared.peer_addr());
    if let Some(scn) = prepared.scn() {
        println!("SCN {scn}");
    }
    for (oid, value) in prepared.bindings() {
        println!("Will write {oid} = {value}");
    }

    prepared.execute().await?;
    println!("Agent accepted sysContact.0 = Traffic lab");
    Ok(())
}
