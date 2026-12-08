use super::{
    GetDecoder, GetItemsPlan, OidValueDisplayFn, SnmpClient, SnmpError, SnmpGetSample, SnmpOid,
};

/// An SNMP GET with its client, instance OIDs, and response parsers prepared.
#[derive(derive_more::Debug)]
pub struct PreparedGet {
    #[debug(skip)]
    client: SnmpClient,
    oids: Vec<async_snmp::Oid>,
    fields: Vec<PreparedGetFields>,
}

#[derive(Debug)]
struct PreparedGetFields {
    name: Option<String>,
    decoder: Option<OidValueDisplayFn>,
}

impl PreparedGet {
    pub(super) fn new(client: SnmpClient, plan: GetItemsPlan) -> Self {
        let profile = plan.profile();
        let (oids, fields) = plan
            .into_items()
            .into_iter()
            .map(|item| {
                let (oid, label, decoding) = item.into_parts();
                let object = profile.and_then(|profile| profile.find_instance(&oid));
                let decoder = match decoding {
                    GetDecoder::Raw => None,
                    GetDecoder::Profile => object.and_then(|object| object.read?.interpret),
                    GetDecoder::Custom(decoder) => Some(decoder),
                };
                let name = label.or_else(|| object?.mib_name.map(str::to_owned));
                (oid.inner().clone(), PreparedGetFields { name, decoder })
            })
            .unzip();
        Self {
            client,
            oids,
            fields,
        }
    }

    /// Reads the prepared OIDs, returning raw values and any parsed values.
    ///
    /// Each sample retains its raw value and reports a parser failure in
    /// [`SnmpGetSample::decode_error`]. This operation can be called repeatedly.
    ///
    /// # Errors
    ///
    /// Returns an error if the GET exchange fails.
    pub async fn execute(&self) -> Result<Vec<SnmpGetSample>, SnmpError> {
        let varbinds = self.client.get_wire_oids(&self.oids).await?;

        Ok(varbinds
            .into_iter()
            .zip(&self.fields)
            .map(|(varbind, fields)| {
                let (value, decode_error) =
                    match fields.decoder.map(|decode| decode(&varbind.value)) {
                        Some(Ok(value)) => (Some(value), None),
                        Some(Err(error)) => (None, Some(Box::new(error))),
                        None => (None, None),
                    };
                SnmpGetSample {
                    oid_name: fields.name.clone(),
                    oid: varbind.oid,
                    raw_value: varbind.value,
                    value,
                    decode_error,
                }
            })
            .collect())
    }
}

/// An SNMP SET with its client and instance OIDs prepared.
#[derive(derive_more::Debug)]
pub struct PreparedSet {
    #[debug(skip)]
    client: SnmpClient,
    oids: Vec<SnmpOid>,
    bindings: Vec<(async_snmp::Oid, async_snmp::Value)>,
}

impl PreparedSet {
    pub(super) fn new(client: SnmpClient, items: Vec<(SnmpOid, async_snmp::Value)>) -> Self {
        let (oids, bindings) = items
            .into_iter()
            .map(|(oid, value)| {
                let binding = (oid.inner().clone(), value);
                (oid, binding)
            })
            .unzip();
        Self {
            client,
            oids,
            bindings,
        }
    }

    /// Returns the OIDs that will be written, in request order.
    pub fn resolved_oids(&self) -> &[SnmpOid] {
        &self.oids
    }

    /// Sends the prepared OIDs and values. Each call issues a new SET operation.
    ///
    /// # Errors
    ///
    /// Returns an error if the SET exchange fails or the agent rejects it.
    pub async fn execute(&self) -> Result<(), SnmpError> {
        self.client.set_wire_values(&self.bindings).await
    }
}
