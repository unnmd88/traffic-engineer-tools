use crate::snmp2::{
    BusinessValue, ParseError, SnmpError, SnmpOid, SnmpValue,
    client::{Client, Varbind},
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
    fn from_varbind(field: &GetField, varbind: Varbind) -> Self {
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

/// The result name and decoder for one requested OID.
#[derive(Debug)]
struct GetField {
    name: Option<String>,
    decoder: Option<Decoder>,
}

/// A GET with its client and prepared context, ready to execute repeatedly.
#[derive(derive_more::Debug)]
pub struct PreparedGet {
    #[debug(skip)]
    client: Client,
    oids: Vec<async_snmp::Oid>,
    fields: Vec<GetField>,
}

impl PreparedGet {
    /// Prepares a GET from a ready plan.
    ///
    /// Stores the transport OIDs, result names, and any profile decoders for
    /// reuse on each execution.
    pub fn new(ready: Ready, client: Client) -> Self {
        let (oids, fields) = ready
            .into_items()
            .into_iter()
            .map(|item| {
                let field = GetField {
                    name: item.name,
                    decoder: item.object.and_then(Object::decoder),
                };
                (item.oid.inner().clone(), field)
            })
            .unzip();
        Self {
            client,
            oids,
            fields,
        }
    }

    /// Reads every OID and decodes each value with its decoder.
    ///
    /// This operation can be called repeatedly for polling.
    ///
    /// # Errors
    ///
    /// Returns an error if the GET exchange fails.
    pub async fn execute(&self) -> Result<Vec<GetSample>, SnmpError> {
        let varbinds = self.client.get_wire_oids(&self.oids).await?;
        Ok(varbinds
            .into_iter()
            .zip(&self.fields)
            .map(|(varbind, field)| GetSample::from_varbind(field, varbind))
            .collect())
    }
}
