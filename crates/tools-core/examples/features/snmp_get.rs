//! Read the current stage and site identifier from a local Potok UG405 test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_get`.

use tools_core::snmp::{GetItemSpec, SnmpGetScenarioSpecification, UtcIndexSpec};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    let mut request = SnmpGetScenarioSpecification::new(
        "127.0.0.1:1162",
        "public",
        [
            GetItemSpec::new("stage"),
            GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.2.0"),
            GetItemSpec {
                label: Some("stage by numeric base".into()),
                utc_index: Some(UtcIndexSpec::default()),
                ..GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.3")
            },
        ],
    );
    request.profile = Some("potok_ug405".into());

    let plan = request.plan()?;

    // Both indexed items share one SCN discovery during preparation.
    let prepared = plan.prepare().await?;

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
