//! Read the current stage and site identifier from a local Potok UG405 test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_get`.

use tools_core::snmp::{SnmpGetItem, SnmpGetRequest, SnmpOidInput, SnmpTargetInput, prepare_get};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    let target = SnmpTargetInput::new("127.0.0.1")
        .with_port("1162")
        .with_profile("potok_ug405")
        .discover_scn();
    let request = SnmpGetRequest::try_new(
        target,
        "public",
        [
            SnmpGetItem::new("stage"),
            SnmpGetItem::new("1.3.6.1.4.1.13267.3.2.5.1.1.2.0"),
            SnmpGetItem::new(SnmpOidInput::with_scn("1.3.6.1.4.1.13267.3.2.5.1.1.3"))
                .with_name("stage by numeric base"),
        ],
    )?;

    // Both indexed items share the same SCN discovery during preparation.
    let prepared = prepare_get(request, Default::default()).await?;

    // Reuse the prepared request for further reads of the same OIDs.
    for sample in prepared.execute().await? {
        let name = sample.oid_name.as_deref().unwrap_or("OID");
        println!("{name} ({}): {:?}", sample.oid, sample.raw_value);
        if let Some(value) = sample.value {
            println!("Decoded value: {value}");
        }
        if let Some(error) = sample.decode_error {
            println!("Decode error: {error}");
        }
    }
    Ok(())
}
