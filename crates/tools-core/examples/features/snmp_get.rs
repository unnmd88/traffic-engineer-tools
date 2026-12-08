//! Read the current stage and site identifier from a local Potok UG405 test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_get`.

use tools_core::snmp::{
    ItemSpec, SnmpGetRequest, UtcIndexSpec, parse_target, plan_get_items, prepare_get,
};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    let mut request = SnmpGetRequest::new(
        "127.0.0.1:1162",
        "public",
        [
            ItemSpec::new("stage"),
            ItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.2.0"),
            ItemSpec {
                label: Some("stage by numeric base".into()),
                utc_index: Some(UtcIndexSpec::default()),
                ..ItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.3")
            },
        ],
    );
    request.profile = Some("potok_ug405".into());

    let address = parse_target(&request.target)?;
    let plan = plan_get_items(request.items, request.profile.as_deref(), request.scn.as_deref())?;

    // Both indexed items share one SCN discovery during preparation.
    let prepared = prepare_get(address, request.community, plan, request.options).await?;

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
