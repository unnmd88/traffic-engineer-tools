use std::time::Duration;

use anyhow::{Context, Result};
use clap::Args;
use tools_core::{
    scn::Scn,
    snmp::{Community, SnmpClientConfig, SnmpOid, SnmpValue, SnmpValueType, SnmpVarbind},
};

const SITE_ID: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.2.0";
const REPLY_GN: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3";

#[derive(Args)]
pub struct ScanScnArgs {
    /// Controller IP address or hostname.
    #[arg(long)]
    host: String,
    /// SNMP UDP port.
    #[arg(long, default_value_t = 161, value_parser = clap::value_parser!(u16).range(1..))]
    port: u16,
    /// SNMPv2c read community.
    #[arg(long)]
    community: Community,
}

enum Request {
    Get,
    GetNext,
}

pub async fn run(args: ScanScnArgs) -> Result<()> {
    let target = tokio::net::lookup_host((args.host.as_str(), args.port))
        .await
        .with_context(|| format!("Resolve host {}", args.host))?
        .next()
        .with_context(|| format!("No addresses found for {}", args.host))?;
    let client = SnmpClientConfig {
        target,
        community: args.community,
        timeout: Duration::from_secs(2),
        retries: 0,
        retry_delay: Duration::ZERO,
    }
    .connect()
    .await
    .with_context(|| format!("Connect to {target}"))?;

    println!("SCN diagnostics for {target} (SNMPv2c)");
    let query = async |request: Request, label: &str, oid: &SnmpOid| {
        let method = match request {
            Request::Get => "GET",
            Request::GetNext => "GETNEXT",
        };
        println!("\n{method} {label} ({oid})");
        let result = match request {
            Request::Get => client.get(oid.inner()).await,
            Request::GetNext => client.get_next(oid.inner()).await,
        };
        match result {
            Ok(reply) => {
                let reply = SnmpVarbind {
                    oid: SnmpOid::new(reply.oid),
                    value: SnmpValue::from(&reply.value),
                };
                let value_type = SnmpValueType::from(&reply.value);
                println!("  OID: {}", reply.oid);
                println!("  Value ({value_type}): {}", reply.value.as_string());
                Some(reply)
            }
            Err(error) => {
                println!("  Error: {error}");
                None
            }
        }
    };

    let site_id = SnmpOid::parse(SITE_ID)?;
    let reply_gn = SnmpOid::parse(REPLY_GN)?;
    if let Some(reply) = query(Request::Get, "utcReplySiteID.0", &site_id).await {
        if reply.oid != site_id {
            println!("  SCN unavailable: GET returned a different OID");
        } else if let SnmpValue::OctetString(bytes) = reply.value {
            match Scn::from_bytes(&bytes) {
                Ok(scn) => println!("  SCN from value: {:?}", scn.as_str()),
                Err(error) => println!("  Invalid SCN value: {error}"),
            }
        } else {
            println!("  SCN unavailable: expected an OctetString value");
        }
    }

    let mut phase_instances = Vec::new();
    for (label, oid) in [("utcReplySiteID.0", &site_id), ("utcReplyGn", &reply_gn)] {
        if let Some(reply) = query(Request::GetNext, label, oid).await
            && print_phase_index(&reply.oid, &reply_gn)
            && !phase_instances.contains(&reply.oid)
        {
            phase_instances.push(reply.oid);
        }
    }

    if phase_instances.is_empty() {
        println!("\nGET utcReplyGn instance skipped: no valid instance was found");
    }
    for oid in &phase_instances {
        let _ = query(Request::Get, "utcReplyGn instance", oid).await;
    }
    Ok(())
}

fn print_phase_index(oid: &SnmpOid, column: &SnmpOid) -> bool {
    let Some(suffix) = oid.inner().arcs().strip_prefix(column.inner().arcs()) else {
        println!("  SCN unavailable: returned OID is outside utcReplyGn");
        return false;
    };
    let Some((timestamp, scn_index)) = suffix.split_first() else {
        println!("  SCN unavailable: returned OID has no utcReplyGn index");
        return false;
    };
    let scn_index = scn_index
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".");
    println!("  Timestamp: {timestamp}");
    match Scn::from_scn_index(&scn_index) {
        Ok(scn) => {
            println!("  SCN from OID: {:?}", scn.as_str());
            true
        }
        Err(error) => {
            println!("  Invalid SCN index: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use crate::cli::{Cli, Commands};

    #[test]
    fn scan_scn_preserves_the_community_argument() {
        let long = format!(" {} ", "я".repeat(17));
        for value in ["", long.as_str()] {
            let cli = Cli::try_parse_from([
                "tctl",
                "scan-scn",
                "--host",
                "127.0.0.1",
                "--community",
                value,
            ])
            .unwrap();
            let Commands::ScanScn(args) = cli.command else {
                panic!("expected scan-scn command");
            };
            assert_eq!(args.community.as_str(), value);
        }
    }
}
