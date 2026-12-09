use serde::{Deserialize, Serialize};

use super::{
    get::{ItemSpec, UtcIndexSpec},
    plan::{RequestPlan, plan_item_oid, plan_oid},
    target::{SnmpTarget, SnmpTargetInput, SnmpWriteAccess},
};
use crate::snmp::{
    DeviceProfile, SnmpInputError, SnmpOid, SnmpValue, builders::{encode_profile_value, encode_typed_value},
};

/// An SNMP SET declaration validated without network access.
#[derive(Debug, Clone)]
pub struct SnmpSetRequest {
    pub(crate) target: SnmpTarget,
    pub(crate) access: SnmpWriteAccess,
    pub(crate) plan: RequestPlan<SetBinding>,
}

impl SnmpSetRequest {
    /// Validates a SET for one agent, preserving item order.
    ///
    /// Pass a write community as text or use [SnmpWriteAccess] for separate reads.
    ///
    /// # Errors
    ///
    /// Returns an error if the target or an item is invalid.
    /// Addresses and value encoders that depend on a discovered SCN are
    /// resolved during preparation.
    pub fn try_new(
        target: impl Into<SnmpTargetInput>,
        access: impl Into<SnmpWriteAccess>,
        oids: impl IntoIterator<Item = SnmpSetItem>,
    ) -> Result<Self, SnmpInputError> {
        let target: SnmpTarget = target.into().try_into()?;
        let items = oids
            .into_iter()
            .enumerate()
            .map(|(pos, item)| {
                let raw_oid = item.oid.text().to_owned();
                let input = item.parse(pos)?;
                let oid = plan_item_oid(target.profile(), &input.target, pos, &raw_oid)?;
                let binding = SetBinding {
                    input,
                    raw_oid,
                    wire_value: None,
                };
                Ok((oid, binding))
            })
            .collect::<Result<Vec<_>, SnmpInputError>>()?;
        let mut plan = RequestPlan::new(&target, items)?;
        for (pos, (oid, binding)) in plan.items_mut().enumerate() {
            binding.encode_available(pos, oid, target.profile())?;
        }
        Ok(Self {
            target,
            access: access.into(),
            plan,
        })
    }

    /// The validated target for this SET.
    pub const fn target(&self) -> &SnmpTarget {
        &self.target
    }

    pub(crate) fn sets(&self) -> impl ExactSizeIterator<Item = &SetValueBinding> {
        self.plan.inputs().map(|binding| &binding.input)
    }
}

/// An unvalidated address for a GET or SET item.
#[derive(Debug, Clone)]
pub enum SnmpOidInput {
    /// An exact numeric OID, profile object name, or alias.
    Reference(String),
    /// An instance to use as supplied, expressed as a numeric OID.
    Exact(String),
    /// A profile object or numeric OID. Known numeric bases use the profile's index rule.
    Profile(String),
    /// A numeric base to which the profile appends an SCN index.
    WithScn(String),
}

impl SnmpOidInput {
    /// Describes a numeric base that needs the profile's SCN index.
    pub fn with_scn(base: impl Into<String>) -> Self {
        Self::WithScn(base.into())
    }

    /// Converts an explicit addressing choice to a declarative GET item.
    ///
    /// Profile addressing resolves known numeric bases using the catalog.
    /// The position is zero-based and is used in error diagnostics.
    ///
    /// # Errors
    ///
    /// Returns an error if the address or profile addressing rule is invalid.
    pub fn into_item_spec(
        self,
        profile: Option<&DeviceProfile>,
        position: usize,
    ) -> Result<ItemSpec, SnmpInputError> {
        let target = self.parse(position)?;
        let (oid, indexed) =
            plan_oid(profile, &target).map_err(|error| error.at_item(position, self.text()))?;
        if let OidTarget::Object(name) = target {
            return Ok(ItemSpec::new(name));
        }
        Ok(ItemSpec {
            utc_index: indexed.then(UtcIndexSpec::default),
            ..ItemSpec::new(oid.to_string())
        })
    }

    fn text(&self) -> &str {
        match self {
            Self::Reference(text)
            | Self::Exact(text)
            | Self::Profile(text)
            | Self::WithScn(text) => text,
        }
    }

    fn parse(&self, pos: usize) -> Result<OidTarget, SnmpInputError> {
        let raw = self.text().trim();
        if matches!(self, Self::Reference(_) | Self::Profile(_)) && !SnmpOid::looks_numeric(raw) {
            return Ok(OidTarget::Object(raw.to_owned()));
        }
        let oid = SnmpOid::parse(raw).map_err(|source| source.at_item(pos, self.text()))?;
        Ok(match self {
            Self::Reference(_) | Self::Exact(_) => OidTarget::Exact(oid),
            Self::Profile(_) => OidTarget::Profile(oid),
            Self::WithScn(_) => OidTarget::WithScn(oid),
        })
    }
}

impl From<&str> for SnmpOidInput {
    fn from(oid: &str) -> Self {
        Self::Reference(oid.into())
    }
}

impl From<String> for SnmpOidInput {
    fn from(oid: String) -> Self {
        Self::Reference(oid)
    }
}

/// An unvalidated input value for a SET item.
#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "Keep typed SNMP values inline")]
pub enum SnmpSetValueInput {
    /// An already typed value, subject to wire encoding checks.
    Explicit(SnmpValue),
    /// Text to parse into the specified SNMP type during validation.
    TypedText {
        /// SNMP type name.
        syntax: String,
        /// Value as text.
        text: String,
    },
    /// Text to encode using the selected instance's profile rule.
    ProfileText(String),
}

impl From<SnmpValue> for SnmpSetValueInput {
    fn from(value: SnmpValue) -> Self {
        Self::Explicit(value)
    }
}

/// An object and value to write.
#[derive(Debug, Clone)]
pub struct SnmpSetItem {
    oid: SnmpOidInput,
    name: Option<String>,
    value: SnmpSetValueInput,
}

impl SnmpSetItem {
    /// Describes a SET item from a typed value or a text encoding choice.
    pub fn new(oid: impl Into<SnmpOidInput>, value: impl Into<SnmpSetValueInput>) -> Self {
        Self {
            oid: oid.into(),
            name: None,
            value: value.into(),
        }
    }

    /// Describes a value to encode using the selected profile.
    pub fn profile_text(oid: impl Into<SnmpOidInput>, text: impl Into<String>) -> Self {
        Self::new(oid, SnmpSetValueInput::ProfileText(text.into()))
    }

    /// Describes text to parse as the given SNMP type.
    pub fn typed_text(
        oid: impl Into<SnmpOidInput>,
        syntax: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self::new(
            oid,
            SnmpSetValueInput::TypedText {
                syntax: syntax.into(),
                text: text.into(),
            },
        )
    }

    /// Sets the item label.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    fn parse(self, pos: usize) -> Result<SetValueBinding, SnmpInputError> {
        let target = self.oid.parse(pos)?;
        let value = match self.value {
            SnmpSetValueInput::Explicit(value) => SnmpSetValue::Explicit(value),
            SnmpSetValueInput::ProfileText(profile_text) => {
                SnmpSetValue::ProfileText { profile_text }
            }
            SnmpSetValueInput::TypedText { syntax, text } => {
                let value = encode_typed_value(&syntax, &text)
                    .map_err(|source| SnmpInputError::set_value_at(pos, self.oid.text(), source))?;
                SnmpSetValue::Explicit(value)
            }
        };
        Ok(SetValueBinding {
            target,
            name: self.name,
            value,
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SetBinding {
    input: SetValueBinding,
    raw_oid: String,
    wire_value: Option<async_snmp::Value>,
}

impl SetBinding {
    fn encode_available(
        &mut self,
        pos: usize,
        instance: Option<&SnmpOid>,
        profile: Option<&DeviceProfile>,
    ) -> Result<(), SnmpInputError> {
        self.wire_value = match &self.input.value {
            SnmpSetValue::Explicit(value) => Some(wire_value(pos, &self.raw_oid, value)?),
            SnmpSetValue::ProfileText { .. } => instance
                .map(|oid| self.encode_at(pos, oid, profile))
                .transpose()?,
        };
        Ok(())
    }

    fn encode_at(
        &self,
        pos: usize,
        oid: &SnmpOid,
        profile: Option<&DeviceProfile>,
    ) -> Result<async_snmp::Value, SnmpInputError> {
        match &self.input.value {
            SnmpSetValue::Explicit(value) => wire_value(pos, &self.raw_oid, value),
            SnmpSetValue::ProfileText { profile_text } => {
                let value = encode_profile_value(oid, profile_text, profile)
                    .map_err(|source| SnmpInputError::set_value_at(pos, oid, source))?;
                async_snmp::Value::try_from(&value).map_err(|error| error.at_item(pos, oid))
            }
        }
    }

    pub(crate) fn finish(
        self,
        pos: usize,
        oid: &SnmpOid,
        profile: Option<&DeviceProfile>,
    ) -> Result<async_snmp::Value, SnmpInputError> {
        match self.wire_value {
            Some(value) => Ok(value),
            None => self.encode_at(pos, oid, profile),
        }
    }
}

fn wire_value(
    pos: usize,
    oid: &str,
    value: &SnmpValue,
) -> Result<async_snmp::Value, SnmpInputError> {
    async_snmp::Value::try_from(value).map_err(|error| error.at_item(pos, oid))
}

/// How a SET item supplies its value.
#[derive(Debug, Clone, derive_more::Display, Serialize, Deserialize)]
#[serde(untagged)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep explicit SNMP values inline"
)]
pub enum SnmpSetValue {
    /// Send an explicitly typed SNMP value.
    Explicit(SnmpValue),
    /// Encode text using the profile entry for the resolved instance OID.
    #[display("{profile_text} (profile)")]
    ProfileText {
        /// Text passed to the instance's profile encoder.
        profile_text: String,
    },
}

/// The address requested by a GET or SET item, before preparation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OidTarget {
    Object(String),
    Exact(SnmpOid),
    Profile(SnmpOid),
    WithScn(SnmpOid),
}

impl OidTarget {
    pub(crate) fn input(&self) -> String {
        match self {
            Self::Object(name) => name.clone(),
            Self::Exact(oid) | Self::Profile(oid) | Self::WithScn(oid) => oid.to_string(),
        }
    }

    pub(crate) const fn requires_scn_index(&self) -> bool {
        matches!(self, Self::WithScn(_))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SetValueBinding {
    pub(crate) target: OidTarget,
    pub(crate) name: Option<String>,
    pub(crate) value: SnmpSetValue,
}
