//! Read the current stage from a local Potok UG405 test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_get`.

use std::net::SocketAddr;

use tools_core::snmp::{SnmpGetItem, SnmpGetSpec, SnmpProfile, prepare_get};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    let target = SocketAddr::from(([127, 0, 0, 1], 1162));
    let community = "public".parse()?;
    let profile = SnmpProfile::PotokUg405;
    let stage = SnmpGetItem {
        name: None,
        oid: profile.resolve_oid("stage")?,
        parser: None,
        addressing: Default::default(),
    };
    let spec = SnmpGetSpec::new(target, community, Some(profile), vec![stage]);

    // Preparation discovers the SCN and resolves the indexed OID and its parser.
    let prepared = prepare_get(spec, Default::default()).await?;

    // Reuse the prepared request for further reads of the same OID.
    for sample in prepared.execute().await? {
        println!("{} = {:?}", sample.oid, sample.raw_value);
        if let Some(value) = sample.value {
            println!("Decoded value: {value}");
        }
    }
    Ok(())
}
