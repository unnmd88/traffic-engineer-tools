//! Read a controller's SCN using an existing SNMP client.

use crate::{Scn, ScnError, snmp::mib};

use super::{
    SnmpError, SnmpOid, SnmpValueType,
    client::SnmpClient,
    objects::{UtcTimestamp, definitions::POTOK_SCN},
    plan::{PlannedOid, plan_default_object_oid},
    profiles::{PEEK_UG405, POTOK_UG405},
};

#[derive(Debug, Clone, Copy)]
pub(super) enum ScnDiscovery {
    Potok,
    Peek,
}

impl ScnDiscovery {
    pub(super) async fn read(self, client: &SnmpClient) -> Result<Scn, SnmpError> {
        match self {
            Self::Potok => discover_potok_scn(client).await,
            Self::Peek => discover_peek_scn(client).await,
        }
    }
}

/// Reads the SCN from a Potok UG405 controller with `GET utcReplySiteID.0`.
///
/// Uses the supplied client's endpoint, community, and exchange settings.
///
/// # Errors
///
/// Returns an error if the GET exchange fails or its value does not contain a valid SCN.
async fn discover_potok_scn(client: &SnmpClient) -> Result<Scn, SnmpError> {
    let profile = POTOK_UG405.name();
    let oid = plan_default_object_oid(&POTOK_SCN)
        .map_err(|error| discovery_error(profile, None, error.to_string()))?;
    let PlannedOid::Ready(oid) = oid else {
        return Err(discovery_error(profile, None, "invalid SCN object".into()));
    };
    let reply = client.get(&oid).await?;
    let invalid_reply = |reason| discovery_error(profile, Some(&reply.oid), reason);
    let bytes = reply.value.as_bytes().ok_or_else(|| {
        invalid_reply(format!(
            "expected OctetString or Opaque, got {}",
            SnmpValueType::from(&reply.value)
        ))
    })?;
    Scn::from_bytes(bytes).map_err(|error| invalid_reply(error.to_string()))
}

/// Reads the SCN from a Peek UG405 controller using `GETNEXT` from `utcReplyGn`.
///
/// Uses the supplied client's endpoint, community, and exchange settings.
/// The SCN comes from the UTC index in the returned instance OID.
///
/// # Errors
///
/// Returns an error if the GETNEXT exchange fails or the reply is not a valid
/// `utcReplyGn` instance with an SCN.
async fn discover_peek_scn(client: &SnmpClient) -> Result<Scn, SnmpError> {
    let column = SnmpOid::new(async_snmp::Oid::new(mib::UTC_REPLY_GN.iter().copied()));
    column.validate()?;
    let reply = client.get_next(&column).await?;
    let invalid_reply = |reason| discovery_error(PEEK_UG405.name(), Some(&reply.oid), reason);
    let index = reply
        .oid
        .inner()
        .arcs()
        .strip_prefix(column.inner().arcs())
        .ok_or_else(|| {
            invalid_reply(format!("GETNEXT returned an OID outside the SCN column {column}"))
        })?;
    if !reply.value.is_octet_string() {
        return Err(invalid_reply(format!(
            "expected OctetString, got {}",
            SnmpValueType::from(&reply.value)
        )));
    }
    scn_from_utc_index(index).map_err(|error| invalid_reply(format!("invalid SCN index: {error}")))
}

fn scn_from_utc_index(arcs: &[u32]) -> Result<Scn, ScnError> {
    let Some((&utc, scn_index)) = arcs.split_first() else {
        return Err(ScnError::InvalidFormat);
    };
    UtcTimestamp::from_arc(utc).map_err(|_| ScnError::InvalidFormat)?;
    let suffix = async_snmp::Oid::new(scn_index.iter().copied());
    Scn::from_scn_index(&suffix.to_string())
}

fn discovery_error(profile: &str, oid: Option<&SnmpOid>, reason: String) -> SnmpError {
    SnmpError::ScnDiscovery {
        profile: profile.to_owned(),
        oid: oid.map(ToString::to_string),
        reason,
    }
}
