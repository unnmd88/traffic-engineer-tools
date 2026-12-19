use thiserror::Error;

use crate::snmp2::{
    SnmpError, SnmpInputError, SnmpValue, SnmpValueType,
    client::Client,
    objects::{Object, SetValueError, encode_by_type},
};

use super::model::ReadyItem;

/// A SET request could not be prepared for its client.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PrepareSetError {
    /// An instance OID or the number of bindings is invalid.
    #[error(transparent)]
    Input(#[from] SnmpInputError),
    /// A value cannot be encoded for a binding.
    #[error("cannot prepare SNMP SET item {position} ({oid}): {source}")]
    Value {
        /// Zero-based position in the supplied bindings.
        position: usize,
        /// The resolved instance OID.
        oid: String,
        /// Why the value was rejected.
        #[source]
        source: SetValueError,
    },
}

/// Input for encoding a value to send in a SET.
#[derive(Debug, Clone)]
pub enum SetValue {
    /// An already typed SNMP value.
    Raw(Box<SnmpValue>),
    /// Text interpreted by the named object's codec or declared SNMP type.
    Text(String),
    /// Text interpreted as an explicit SNMP type.
    TypedText {
        /// The SNMP type used to encode the text.
        syntax: SnmpValueType,
        /// The value in the text format for the specified type.
        text: String,
    },
}

impl From<SnmpValue> for SetValue {
    fn from(value: SnmpValue) -> Self {
        Self::Raw(Box::new(value))
    }
}

/// A SET with its client and prepared bindings, ready to execute repeatedly.
#[derive(derive_more::Debug)]
pub struct PreparedSet {
    #[debug(skip)]
    client: Client,
    bindings: Vec<(async_snmp::Oid, async_snmp::Value)>,
}

impl PreparedSet {
    /// Prepares one SET from resolved items paired with their values.
    ///
    /// Checks the bindings and stores them in iteration order. Each item lends
    /// its OID and any object metadata for encoding and checking write access.
    /// The constructor does not send a request.
    ///
    /// # Errors
    ///
    /// Returns an error if there are no bindings, their number exceeds the
    /// client's per-PDU limit, or an OID or value is invalid for the SET.
    pub fn try_new<'a>(
        client: Client,
        bindings: impl IntoIterator<Item = (&'a ReadyItem, SetValue)>,
    ) -> Result<Self, PrepareSetError> {
        let bindings: Vec<_> = bindings.into_iter().collect();
        client.validate_set_binding_count(bindings.len())?;
        let bindings = bindings
            .into_iter()
            .enumerate()
            .map(|(position, (item, input))| {
                item.oid.validate()?;
                let value = prepare_value(item.object, input)
                    .and_then(|value| {
                        async_snmp::Value::try_from(&value)
                            .map_err(|error| SetValueError::Wire(Box::new(error)))
                    })
                    .map_err(|source| PrepareSetError::Value {
                        position,
                        oid: item.oid.to_string(),
                        source,
                    })?;
                Ok((item.oid.inner().clone(), value))
            })
            .collect::<Result<_, PrepareSetError>>()?;
        Ok(Self { client, bindings })
    }

    /// Sends every binding in one SET and verifies the acknowledgement.
    ///
    /// Each call sends the same OIDs and values. A timeout or invalid
    /// acknowledgement can leave the write outcome unknown.
    ///
    /// # Errors
    ///
    /// Returns an error if the SET exchange fails.
    pub async fn execute(&self) -> Result<(), SnmpError> {
        self.client.set_wire_values(&self.bindings).await
    }
}

fn prepare_value(object: Option<&Object>, input: SetValue) -> Result<SnmpValue, SetValueError> {
    let value = match input {
        SetValue::Text(text) => {
            return object
                .ok_or(SetValueError::MissingType)?
                .encode_set_text(&text);
        }
        SetValue::Raw(value) => *value,
        SetValue::TypedText { syntax, text } => encode_by_type(syntax, &text)?,
    };
    if let Some(object) = object {
        object.validate_set_type(&value)?;
    }
    Ok(value)
}
