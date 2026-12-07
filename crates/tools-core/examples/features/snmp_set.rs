//! Write `sysContact.0` on a local writable SNMPv2c test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_set`.

use tools_core::snmp::{SnmpSetItem, SnmpSetRequest, SnmpTargetInput, prepare_set};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    let target = SnmpTargetInput::new("127.0.0.1").with_port("1163");
    // The value is "Traffic lab" in hexadecimal octets.
    let contact = SnmpSetItem::typed_text(
        "1.3.6.1.2.1.1.4.0",
        "octet_string",
        "54 72 61 66 66 69 63 20 6c 61 62",
    );
    let request = SnmpSetRequest::try_new(target, "private", [contact])?;
    let prepared = prepare_set(request, Default::default()).await?;

    prepared.execute().await?;
    println!("Agent accepted sysContact.0 = Traffic lab");
    Ok(())
}
