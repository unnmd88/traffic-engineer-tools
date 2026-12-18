use crate::snmp2::{
    BusinessValue, ParseError, SnmpError, SnmpOid, SnmpValue,
    client::{SnmpClient, SnmpVarbind},
    objects::{Decoder, Object},
};

use super::model::Ready;

/// One decoded GET result.
#[derive(Debug, Clone)]
pub struct GetSample {
    /// The caller label or the canonical object name, when available.
    pub name: Option<String>,
    /// The OID reported by the agent.
    pub oid: SnmpOid,
    /// The raw SNMP value.
    pub raw: SnmpValue,
    /// The decoded value, when a decoder was available and succeeded.
    pub value: Option<BusinessValue>,
    /// Why decoding failed, when a decoder was available but errored.
    pub decode_error: Option<ParseError>,
}

impl GetSample {
    fn from_varbind(field: &GetField, varbind: SnmpVarbind) -> Self {
        let (value, decode_error) = match field.decoder.map(|decode| decode(&varbind.value)) {
            Some(Ok(value)) => (Some(value), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        Self {
            name: field.name.clone(),
            oid: varbind.oid,
            raw: varbind.value,
            value,
            decode_error,
        }
    }
}

/// One GET binding with its result naming and decoder.
#[derive(Debug)]
struct GetField {
    oid: SnmpOid,
    name: Option<String>,
    decoder: Option<Decoder>,
}

/// A GET with its client and prepared context, ready to execute repeatedly.
#[derive(derive_more::Debug)]
pub struct PreparedGet {
    #[debug(skip)]
    client: SnmpClient,
    fields: Vec<GetField>,
}

impl PreparedGet {
    /// Prepares a GET from a ready plan.
    ///
    /// Each item keeps its resolved result name and, when a profile object was
    /// recognized, its decoder.
    pub fn new(ready: Ready, client: SnmpClient) -> Self {
        let fields = ready
            .into_items()
            .into_iter()
            .map(|item| GetField {
                oid: item.oid,
                name: item.name,
                decoder: item.object.and_then(Object::decoder),
            })
            .collect();
        Self { client, fields }
    }

    /// Reads every OID and decodes each value with its decoder.
    ///
    /// This operation can be called repeatedly for polling.
    ///
    /// # Errors
    ///
    /// Returns an error if the GET exchange fails.
    pub async fn execute(&self) -> Result<Vec<GetSample>, SnmpError> {
        let oids: Vec<SnmpOid> = self.fields.iter().map(|field| field.oid.clone()).collect();
        let varbinds = self.client.get_many(&oids).await?;
        Ok(varbinds
            .into_iter()
            .zip(&self.fields)
            .map(|(varbind, field)| GetSample::from_varbind(field, varbind))
            .collect())
    }
}
