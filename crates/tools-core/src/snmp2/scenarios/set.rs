use std::net::SocketAddr;

use crate::{
    Scn,
    snmp::{builders::encode_by_type, validate_set_item_count},
    snmp2::{
        SnmpError, SnmpOid, SnmpValue, SnmpValueType, Target,
        client::{PrepareError, Session, WriteSession, validate_set_value},
        objects::{Address, AddressPlan, plan_address},
    },
};

use super::{PlanError, RequestPlan, ScenarioDescriptor};

#[derive(Debug)]
enum SetValue {
    Raw(Box<SnmpValue>),
    ProfileText(String),
    TypedText { syntax: SnmpValueType, text: String },
}

/// An address and value to write.
#[derive(Debug)]
pub struct SetItem {
    address: Address,
    value: SetValue,
}

impl SetItem {
    /// Creates a binding with an already typed SNMP value.
    pub fn new(address: impl Into<Address>, value: SnmpValue) -> Self {
        Self {
            address: address.into(),
            value: SetValue::Raw(Box::new(value)),
        }
    }

    /// Creates a binding to encode with the named object's codec.
    pub fn profile_text(address: Address, text: impl Into<String>) -> Self {
        Self {
            address,
            value: SetValue::ProfileText(text.into()),
        }
    }

    /// Creates a binding to parse as the specified SNMP value type.
    pub fn typed_text(
        address: impl Into<Address>,
        syntax: SnmpValueType,
        text: impl Into<String>,
    ) -> Self {
        Self {
            address: address.into(),
            value: SetValue::TypedText {
                syntax,
                text: text.into(),
            },
        }
    }
}

/// Writes a batch of values in one SET exchange.
#[derive(Debug)]
pub struct Set {
    target: Target,
    items: Vec<SetItem>,
}

impl Set {
    /// Built-in catalog entry for this scenario.
    pub const DESCRIPTOR: &'static ScenarioDescriptor = &ScenarioDescriptor {
        id: "set",
        description: "Write a batch of SNMP bindings in one exchange.",
        requires_phase_control: false,
    };

    /// Describes a batch of bindings in wire order.
    pub fn new(target: Target, items: impl IntoIterator<Item = SetItem>) -> Self {
        Self {
            target,
            items: items.into_iter().collect(),
        }
    }

    /// Validates the address and encodes the value for each binding offline.
    pub fn plan(self) -> Result<SetPlan, PlanError> {
        let target = self.target.validate()?;
        validate_set_item_count(self.items.len())?;
        let bindings = self
            .items
            .into_iter()
            .enumerate()
            .map(|(position, item)| {
                let address = plan_address(target.profile(), item.address, target.scn())
                    .map_err(|source| PlanError::Address { position, source })?;
                let value = encode_value(position, &address, item.value)?;
                Ok((address, value))
            })
            .collect::<Result<_, PlanError>>()?;
        Ok(SetPlan(RequestPlan::new(target, bindings)?))
    }
}

fn encode_value(
    position: usize,
    address: &AddressPlan,
    input: SetValue,
) -> Result<SnmpValue, PlanError> {
    let object = address.object();
    if let Some(object) = object.filter(|object| !object.writable()) {
        return Err(PlanError::ReadOnly {
            position,
            object: object.name(),
        });
    }

    let value = match input {
        SetValue::Raw(value) => Ok(*value),
        SetValue::ProfileText(text) => {
            let encode = object
                .and_then(|object| object.encode)
                .ok_or(PlanError::MissingEncoder(position))?;
            encode(&text)
        }
        SetValue::TypedText { syntax, text } => encode_by_type(syntax, &text),
    }
    .map_err(|source| PlanError::Value { position, source })?;
    if let Some(object) = object {
        let actual = SnmpValueType::from(&value);
        let expected = object.syntax();
        if actual != expected {
            return Err(PlanError::ValueType {
                position,
                expected,
                actual,
            });
        }
    }
    validate_set_value(&value).map_err(|source| PlanError::WireValue { position, source })?;
    Ok(value)
}

/// An offline SET plan with encoded values and any pending SCN indices.
#[derive(Debug)]
pub struct SetPlan(RequestPlan<SnmpValue>);

impl SetPlan {
    /// Returns the planned addresses and their encoded values.
    pub fn bindings(&self) -> &[(AddressPlan, SnmpValue)] {
        &self.0.bindings
    }

    /// Opens a write session and completes any pending OIDs with a read if needed.
    pub async fn prepare(self, options: &WriteSession) -> Result<PreparedSet, PrepareError> {
        let (session, bindings) = self.0.prepare(options.options()).await?;
        Ok(PreparedSet { session, bindings })
    }
}

/// A SET session and the resolved bindings it will send.
pub struct PreparedSet {
    session: Session,
    bindings: Vec<(SnmpOid, SnmpValue)>,
}

impl PreparedSet {
    /// Returns the agent address used by the session.
    pub fn peer_addr(&self) -> SocketAddr {
        self.session.peer_addr()
    }

    /// Returns the supplied or discovered SCN.
    pub const fn scn(&self) -> Option<&Scn> {
        self.session.scn.as_ref()
    }

    /// Returns the instance OIDs and encoded values in wire order.
    pub fn bindings(&self) -> &[(SnmpOid, SnmpValue)] {
        &self.bindings
    }

    /// Sends the prepared SET once and checks the agent's acknowledgement.
    ///
    /// An exchange failure can leave the result of the write unknown.
    pub async fn execute(&mut self) -> Result<(), SnmpError> {
        self.session.client.set_many(&self.bindings).await
    }
}
