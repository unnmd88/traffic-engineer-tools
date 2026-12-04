use crate::{
    Scn,
    snmp::{
        SnmpClient, SnmpError, SnmpOid, SnmpProfile,
        registry::oids::{UTC_REPLY_GN_UG405_METADATA, UTC_REPLY_SITE_ID_POTOK_METADATA},
    },
};

impl SnmpProfile {
    /// Reads the controller's site identifier with the profile's SNMP discovery algorithm.
    ///
    /// # Errors
    ///
    /// Returns an error if discovery is unsupported, the SNMP request fails, or the
    /// response does not contain a valid site identifier for this profile.
    pub async fn discover_scn(&self, client: &SnmpClient) -> Result<Scn, SnmpError> {
        match self {
            Self::PotokUg405 => discover_potok_ug405(client).await,
            Self::PeekUg405 => discover_peek_ug405(client).await,
            _ => Err(SnmpError::ScnError {
                profile: self.to_string(),
                message: "SCN discovery is unsupported".to_string(),
            }),
        }
    }
}

async fn discover_potok_ug405(client: &SnmpClient) -> Result<Scn, SnmpError> {
    let oid = SnmpOid::parse(UTC_REPLY_SITE_ID_POTOK_METADATA.oid)?.child(0);
    let reply = client.get(&oid).await?;
    let bytes = reply
        .value
        .as_bytes()
        .ok_or_else(|| SnmpError::UnexpectedValueType {
            expected: "OctetString".to_string(),
            actual: reply.value.as_string(),
        })?;
    Scn::from_bytes(bytes).map_err(|error| SnmpError::ConvertScn(error.to_string()))
}

async fn discover_peek_ug405(client: &SnmpClient) -> Result<Scn, SnmpError> {
    let column = SnmpOid::parse(UTC_REPLY_GN_UG405_METADATA.oid)?;
    let reply = client.get_next(&column).await?;
    let index = reply
        .oid
        .inner()
        .strip_prefix(column.inner())
        .ok_or_else(|| SnmpError::ScnError {
            profile: SnmpProfile::PeekUg405.to_string(),
            message: format!("GETNEXT utcReplyGn returned OID {} outside the column", reply.oid),
        })?;
    if !reply.value.is_octet_string() {
        return Err(SnmpError::UnexpectedValueType {
            expected: "OctetString".to_string(),
            actual: reply.value.as_string(),
        });
    }
    Scn::from_utc_index(&index.to_string()).map_err(|error| SnmpError::ScnError {
        profile: SnmpProfile::PeekUg405.to_string(),
        message: format!("Invalid UTC index in GETNEXT response OID {}: {error}", reply.oid),
    })
}
