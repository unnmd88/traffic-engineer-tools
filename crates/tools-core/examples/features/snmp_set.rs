//! Write `sysContact.0` on a local writable SNMPv2c test agent.
//!
//! Run with `cargo run -p tools-core --example snmp_set`.

use std::net::SocketAddr;

use tools_core::snmp::{OidAddressing, SnmpOid, SnmpSetItem, SnmpSetSpec, SnmpValue, prepare_set};

#[tokio::main]
async fn main() -> Result<(), tools_core::Error> {
    const CONTACT: &str = "Traffic lab";

    let target = SocketAddr::from(([127, 0, 0, 1], 1163));
    let write_community = "private".parse()?;
    let contact = SnmpSetItem {
        name: None,
        oid: SnmpOid::parse("1.3.6.1.2.1.1.4.0")?,
        value: SnmpValue::OctetString(CONTACT.as_bytes().to_vec()),
        addressing: OidAddressing::Exact,
    };

    // The full instance OID is used as supplied.
    let spec = SnmpSetSpec::try_new(target, None, write_community, None, vec![contact])?;
    let prepared = prepare_set(spec, Default::default()).await?;

    prepared.execute().await?;
    println!("Agent accepted sysContact.0 = {CONTACT:?}");
    Ok(())
}
