use crate::{
    Scn,
    snmp::{
        DeviceProfile, SnmpClient, SnmpError, SnmpOid, SnmpValueType,
        registry::device_profiles::{ScnDiscovery, ScnIndex, oid_from_arcs},
    },
};

pub(super) async fn discover_scn(
    profile: Option<&DeviceProfile>,
    client: &SnmpClient,
) -> Result<Option<Scn>, SnmpError> {
    let Some(profile) = profile else {
        return Ok(None);
    };
    tracing::info!(profile = profile.name(), "Discovering SNMP site identifier");
    profile.discover_scn(client).await.map(Some)
}

impl DeviceProfile {
    /// Returns whether this profile can discover an SCN over SNMP.
    pub fn supports_scn_discovery(&self) -> bool {
        self.scn.is_some_and(|support| support.discovery.is_some())
    }

    /// Reads the controller's site identifier with the profile's SNMP discovery algorithm.
    ///
    /// # Errors
    ///
    /// Returns an error if discovery is unsupported, the SNMP request fails, or the
    /// response does not contain a valid site identifier for this profile.
    pub async fn discover_scn(&self, client: &SnmpClient) -> Result<Scn, SnmpError> {
        match self.scn.and_then(|support| {
            support
                .discovery
                .map(|discovery| (support.index, discovery))
        }) {
            Some((_, ScnDiscovery::GetValue { base, index })) => {
                self.discover_from_value(client, oid_from_arcs(base).child(index))
                    .await
            }
            Some((index, ScnDiscovery::GetNextIndex { column })) => {
                self.discover_from_index(client, oid_from_arcs(column), index)
                    .await
            }
            None => Err(self.discovery_error(None, "profile does not support SCN discovery")),
        }
    }

    fn discovery_error(&self, oid: Option<&SnmpOid>, reason: impl Into<String>) -> SnmpError {
        SnmpError::ScnDiscovery {
            profile: self.name().to_owned(),
            oid: oid.map(ToString::to_string),
            reason: reason.into(),
        }
    }

    async fn discover_from_value(
        &self,
        client: &SnmpClient,
        oid: SnmpOid,
    ) -> Result<Scn, SnmpError> {
        let reply = client.get(&oid).await?;
        let bytes = reply.value.as_bytes().ok_or_else(|| {
            self.discovery_error(
                Some(&reply.oid),
                format!(
                    "expected OctetString or Opaque, got {}",
                    SnmpValueType::from(&reply.value)
                ),
            )
        })?;
        Scn::from_bytes(bytes).map_err(|error| {
            self.discovery_error(Some(&reply.oid), format!("invalid SCN value: {error}"))
        })
    }

    async fn discover_from_index(
        &self,
        client: &SnmpClient,
        column: SnmpOid,
        encoding: ScnIndex,
    ) -> Result<Scn, SnmpError> {
        let reply = client.get_next(&column).await?;
        let index = reply
            .oid
            .inner()
            .strip_prefix(column.inner())
            .ok_or_else(|| {
                self.discovery_error(
                    Some(&reply.oid),
                    format!("GETNEXT returned an OID outside the SCN column {column}"),
                )
            })?;
        if !reply.value.is_octet_string() {
            return Err(self.discovery_error(
                Some(&reply.oid),
                format!("expected OctetString, got {}", SnmpValueType::from(&reply.value)),
            ));
        }
        encoding.decode(&SnmpOid::new(index)).map_err(|error| {
            self.discovery_error(Some(&reply.oid), format!("invalid SCN index: {error}"))
        })
    }
}
