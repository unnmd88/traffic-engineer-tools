//! Read the current stage and site identifier from a local Potok UG405 test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_get`.

use tools_core::snmp::{
    GetItemSpec, Operation, ScenarioOutcome, ScenarioSpec, TargetSpec, UtcIndexSpec,
};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    let request = ScenarioSpec {
        target: TargetSpec {
            profile: Some("potok_ug405".into()),
            ..TargetSpec::new("127.0.0.1:1162")
        },
        operation: Operation::Get {
            community: "public".into(),
            items: vec![
                GetItemSpec::new("stage"),
                GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.2.0"),
                GetItemSpec {
                    label: Some("stage by numeric base".into()),
                    utc_index: Some(UtcIndexSpec::default()),
                    ..GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.3")
                },
            ],
        },
    };

    let plan = request.plan()?;
    for oid in plan.oids() {
        if let Some((base, timestamp)) = oid.pending_scn() {
            println!("{base} requires an SCN for UTC index {timestamp}");
        }
    }

    // Both indexed items share one SCN discovery during preparation.
    let mut prepared = plan.prepare(Default::default()).await?;

    // Reuse the prepared request for further reads of the same OIDs.
    let ScenarioOutcome::Get(samples) = prepared.execute().await? else {
        unreachable!("a GET scenario returns samples");
    };
    for sample in samples {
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
