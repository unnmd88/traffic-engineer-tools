use crate::snmp2::{
    SnmpError, SnmpOid, SnmpValue, SnmpValueType,
    client::SnmpClient,
    objects::{Object, SetValueError, encode_by_type, validate_set_wire_value},
};

use super::model::Ready;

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

/// One SET binding with its encoded value.
#[derive(Debug)]
struct SetBinding {
    oid: SnmpOid,
    value: SnmpValue,
}

/// A SET with its client and prepared bindings, ready to execute repeatedly.
#[derive(derive_more::Debug)]
pub struct PreparedSet {
    #[debug(skip)]
    client: SnmpClient,
    bindings: Vec<SetBinding>,
}

impl PreparedSet {
    /// Prepares a SET from a ready plan, pairing each item with its value.
    ///
    /// `values` must have one entry per planned item, in the same order. Each
    /// value is encoded and validated against its object before any network
    /// access.
    ///
    /// # Errors
    ///
    /// Returns an error if a value cannot be encoded or validated.
    pub fn new(
        ready: Ready,
        client: SnmpClient,
        values: &[SetValue],
    ) -> Result<Self, SetValueError> {
        assert_eq!(
            ready.items().len(),
            values.len(),
            "values must match the planned items"
        );
        let bindings = ready
            .into_items()
            .into_iter()
            .zip(values)
            .map(|(item, value)| {
                let value = prepare_value(item.object, value.clone())?;
                Ok(SetBinding {
                    oid: item.oid,
                    value,
                })
            })
            .collect::<Result<Vec<_>, SetValueError>>()?;
        Ok(Self { client, bindings })
    }

    /// Sends every binding in one SET and verifies the acknowledgement.
    ///
    /// This operation can be called repeatedly for polling.
    ///
    /// # Errors
    ///
    /// Returns an error if the SET exchange fails.
    pub async fn execute(&self) -> Result<(), SnmpError> {
        let sets: Vec<(SnmpOid, SnmpValue)> = self
            .bindings
            .iter()
            .map(|binding| (binding.oid.clone(), binding.value.clone()))
            .collect();
        self.client.set_many(&sets).await
    }
}

fn prepare_value(object: Option<&Object>, input: SetValue) -> Result<SnmpValue, SetValueError> {
    let value = match input {
        SetValue::Text(text) => object
            .ok_or(SetValueError::MissingType)?
            .encode_set_value(&text)?,
        SetValue::Raw(value) => *value,
        SetValue::TypedText { syntax, text } => encode_by_type(syntax, &text)?,
    };
    match object {
        Some(object) => object.validate_set_value(&value)?,
        None => validate_set_wire_value(&value)?,
    }
    Ok(value)
}
