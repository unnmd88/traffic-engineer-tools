use crate::{
    Scn,
    snmp2::{
        SnmpError, SnmpOid, SnmpValueType,
        client::SnmpClient,
        objects::{AddressError, Object, plan_object, scn_from_utc_index},
    },
};

#[derive(Debug, Clone, Copy)]
pub(super) enum ScnDiscovery {
    GetValue(&'static Object),
    GetNextUtcIndex(&'static [u32]),
}

impl ScnDiscovery {
    pub(super) fn plan(self) -> Result<PlannedDiscovery, AddressError> {
        match self {
            Self::GetValue(object) => {
                Ok(PlannedDiscovery::GetValue(plan_object(object, None, None)?.resolve(None)?))
            }
            Self::GetNextUtcIndex(column) => {
                let oid = SnmpOid::new(async_snmp::Oid::new(column.iter().copied()));
                oid.validate()?;
                Ok(PlannedDiscovery::GetNextUtcIndex(oid))
            }
        }
    }
}

#[derive(Debug)]
pub(super) enum PlannedDiscovery {
    GetValue(SnmpOid),
    GetNextUtcIndex(SnmpOid),
}

impl PlannedDiscovery {
    pub(super) async fn read(self, profile: &str, client: &SnmpClient) -> Result<Scn, SnmpError> {
        let discovery_error = |oid: &SnmpOid, reason: String| SnmpError::ScnDiscovery {
            profile: profile.to_owned(),
            oid: Some(oid.to_string()),
            reason,
        };
        match self {
            Self::GetValue(oid) => {
                let reply = client.get(&oid).await?;
                let bytes = reply.value.as_bytes().ok_or_else(|| {
                    discovery_error(
                        &reply.oid,
                        format!(
                            "expected OctetString or Opaque, got {}",
                            SnmpValueType::from(&reply.value)
                        ),
                    )
                })?;
                Scn::from_bytes(bytes)
                    .map_err(|source| discovery_error(&reply.oid, source.to_string()))
            }
            Self::GetNextUtcIndex(column) => {
                let reply = client.get_next(&column).await?;
                let index = reply
                    .oid
                    .inner()
                    .arcs()
                    .strip_prefix(column.inner().arcs())
                    .ok_or_else(|| {
                        discovery_error(
                            &reply.oid,
                            format!("GETNEXT returned an OID outside the SCN column {column}"),
                        )
                    })?;
                if !reply.value.is_octet_string() {
                    return Err(discovery_error(
                        &reply.oid,
                        format!("expected OctetString, got {}", SnmpValueType::from(&reply.value)),
                    ));
                }
                scn_from_utc_index(index).map_err(|source| {
                    discovery_error(&reply.oid, format!("invalid SCN index: {source}"))
                })
            }
        }
    }
}
