use super::{
    BusinessValue, SnmpClient, SnmpError, SnmpGetItem, SnmpGetSample, SnmpOid, SnmpSetItem,
    SnmpValue,
};

/// An SNMP GET with its client, instance OIDs, and response parsers prepared.
#[derive(derive_more::Debug)]
pub struct PreparedGet {
    #[debug(skip)]
    client: SnmpClient,
    items: Vec<SnmpGetItem>,
}

impl PreparedGet {
    pub(crate) fn new(client: SnmpClient, items: Vec<SnmpGetItem>) -> Self {
        Self { client, items }
    }

    /// Reads the prepared OIDs, returning raw values and any parsed values.
    ///
    /// Parser failures are logged and represented as `BusinessValue::Text("parse error")`.
    /// Each sample retains its raw value. This operation can be called repeatedly.
    ///
    /// # Errors
    ///
    /// Returns an error if the GET exchange fails.
    pub async fn execute(&self) -> Result<Vec<SnmpGetSample>, SnmpError> {
        let oids: Vec<_> = self.items.iter().map(|item| item.oid.clone()).collect();
        let varbinds = self.client.get_many(&oids).await?;

        Ok(varbinds
            .into_iter()
            .zip(&self.items)
            .map(|(varbind, item)| {
                let value = item.parser.map(|parser| {
                    parser(&varbind.value).unwrap_or_else(|error| {
                        tracing::error!(target: "snmp_reader", value = ?varbind.value, "{error}");
                        BusinessValue::Text("parse error".to_string())
                    })
                });
                SnmpGetSample {
                    oid_name: item.name.clone(),
                    oid: varbind.oid,
                    raw_value: varbind.value,
                    value,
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
    bindings: Vec<(SnmpOid, SnmpValue)>,
}

impl PreparedSet {
    pub(crate) fn new(client: SnmpClient, items: Vec<SnmpSetItem>) -> Self {
        Self {
            client,
            bindings: items
                .into_iter()
                .map(|item| (item.oid, item.value))
                .collect(),
        }
    }

    /// Sends the prepared OIDs and values. Each call issues a new SET operation.
    ///
    /// # Errors
    ///
    /// Returns an error if the SET exchange fails or the agent rejects it.
    pub async fn execute(&self) -> Result<(), SnmpError> {
        self.client.set_many(&self.bindings).await
    }
}
