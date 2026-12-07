use crate::{
    Scn,
    snmp::{
        SnmpClient, SnmpError, SnmpOid, SnmpProfile,
        registry::device_profiles::{ScnDiscovery, ScnIndex, builtin_profile, oid_from_arcs},
    },
};

impl SnmpProfile {
    /// Returns whether this profile can discover an SCN over SNMP.
    pub fn supports_scn_discovery(self) -> bool {
        builtin_profile(self)
            .and_then(|profile| profile.scn)
            .is_some_and(|support| support.discovery.is_some())
    }

    /// Reads the controller's site identifier with the profile's SNMP discovery algorithm.
    ///
    /// # Errors
    ///
    /// Returns an error if discovery is unsupported, the SNMP request fails, or the
    /// response does not contain a valid site identifier for this profile.
    pub async fn discover_scn(&self, client: &SnmpClient) -> Result<Scn, SnmpError> {
        let support = builtin_profile(*self).and_then(|profile| profile.scn);
        match support.and_then(|support| {
            support
                .discovery
                .map(|discovery| (support.index, discovery))
        }) {
            Some((_, ScnDiscovery::GetValue { base, index })) => {
                discover_from_value(client, oid_from_arcs(base).child(index)).await
            }
            Some((index, ScnDiscovery::GetNextIndex { column })) => {
                discover_from_index(*self, client, oid_from_arcs(column), index).await
            }
            None => Err(SnmpError::ScnError {
                profile: self.to_string(),
                message: "SCN discovery is unsupported".to_string(),
            }),
        }
    }
}

async fn discover_from_value(client: &SnmpClient, oid: SnmpOid) -> Result<Scn, SnmpError> {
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

async fn discover_from_index(
    profile: SnmpProfile,
    client: &SnmpClient,
    column: SnmpOid,
    encoding: ScnIndex,
) -> Result<Scn, SnmpError> {
    let reply = client.get_next(&column).await?;
    let index = reply
        .oid
        .inner()
        .strip_prefix(column.inner())
        .ok_or_else(|| SnmpError::ScnError {
            profile: profile.to_string(),
            message: format!("GETNEXT for {column} returned OID {} outside the column", reply.oid),
        })?;
    if !reply.value.is_octet_string() {
        return Err(SnmpError::UnexpectedValueType {
            expected: "OctetString".to_string(),
            actual: reply.value.as_string(),
        });
    }
    encoding
        .decode(&SnmpOid::new(index))
        .map_err(|error| SnmpError::ScnError {
            profile: profile.to_string(),
            message: format!("Invalid UTC index in GETNEXT response OID {}: {error}", reply.oid),
        })
}
