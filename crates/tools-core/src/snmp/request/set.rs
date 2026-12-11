use serde::{Deserialize, Serialize};

use super::{
    plan::{PlannedOid, discovery_profile, plan_item_oid},
    prepare::{PreparedSet, SnmpRequestOptions, prepare_write_clients},
    specifications::{
        SetItemSpec, SnmpSetScenarioSpecification, SnmpSetValueSpecification, UtcIndexSpec,
    },
    target::{SnmpWriteAccess, Target, parse_scn, resolve_profile, validate_target},
};
use crate::snmp::{
    DeviceProfile, SnmpError, SnmpInputError, SnmpOid, SnmpValue,
    builders::{encode_profile_value, encode_typed_value},
};

impl SnmpSetScenarioSpecification {
    /// Validates the scenario and plans its instance OIDs and write values without network access.
    ///
    /// # Errors
    ///
    /// Returns an input error if an endpoint, profile, SCN, OID, or value is invalid,
    /// or if an indexed item needs discovery and the profile cannot provide it.
    pub fn plan(self) -> Result<SnmpSetScenarioPlan, SnmpInputError> {
        let target = validate_target(self.target)?;
        let profile = resolve_profile(self.profile.as_deref())?;
        let scn = self.scn.as_deref().map(parse_scn).transpose()?;
        let mut items = self
            .items
            .into_iter()
            .enumerate()
            .map(|(pos, item)| {
                let mut oid = plan_item_oid(profile, pos, &item.oid, item.utc_index.as_ref())?;
                if let Some(scn) = &scn {
                    oid.bind_utc_scn(scn)?;
                }
                Ok((oid, SetBinding::new(item, pos)?))
            })
            .collect::<Result<Vec<_>, SnmpInputError>>()?;
        let discovery = discovery_profile(profile, items.iter().map(|(oid, _)| oid))?;
        for (pos, (oid, binding)) in items.iter_mut().enumerate() {
            binding.encode_available(pos, oid.instance_oid(), profile)?;
        }
        Ok(SnmpSetScenarioPlan {
            target,
            profile,
            scn: scn.map(|scn| scn.to_string()),
            items,
            discovery,
            access: self.access,
            options: self.options,
        })
    }
}

/// A validated SNMP SET scenario ready for network preparation.
#[derive(Debug, Clone)]
pub struct SnmpSetScenarioPlan {
    pub(crate) target: Target,
    pub(crate) profile: Option<&'static DeviceProfile>,
    pub(crate) scn: Option<String>,
    items: Vec<(PlannedOid, SetBinding)>,
    discovery: Option<&'static DeviceProfile>,
    access: SnmpWriteAccess,
    options: SnmpRequestOptions,
}

impl SnmpSetScenarioPlan {
    /// Opens the client and resolves any OIDs and encoders that depend on SCN discovery.
    ///
    /// Discovery uses the read community when supplied and the write community otherwise.
    ///
    /// # Errors
    ///
    /// Returns an error if a required client cannot be created, discovery fails,
    /// or a resolved OID or value is invalid.
    pub async fn prepare(self) -> Result<PreparedSet, SnmpError> {
        let options = self.options;
        self.prepare_with_options(options).await
    }

    pub(crate) async fn prepare_with_options(
        mut self,
        options: SnmpRequestOptions,
    ) -> Result<PreparedSet, SnmpError> {
        let clients =
            prepare_write_clients(self.target, self.access, options, self.discovery.is_some())
                .await?;
        if let Some(profile) = self.discovery {
            tracing::info!(profile = profile.name(), "Discovering SNMP site identifier");
            let scn = profile.discover_scn(clients.reader()).await?;
            for (oid, _) in &mut self.items {
                oid.bind_utc_scn(&scn)?;
            }
        }
        let items = self
            .items
            .into_iter()
            .enumerate()
            .map(|(pos, (oid, binding))| {
                let oid = oid.into_oid();
                let value = binding.finish(pos, &oid, self.profile)?;
                Ok((oid, value))
            })
            .collect::<Result<Vec<_>, SnmpInputError>>()?;
        Ok(PreparedSet::new(clients.writer, items))
    }

    pub(crate) const fn needs_discovery(&self) -> bool {
        self.discovery.is_some()
    }

    pub(crate) fn sets(&self) -> impl ExactSizeIterator<Item = &SetValueBinding> {
        self.items.iter().map(|(_, binding)| &binding.input)
    }
}

/// Plans, prepares, and executes a declarative SET scenario.
///
/// # Errors
///
/// Returns an error if validation, preparation, or the SET exchange fails.
pub async fn set(specification: SnmpSetScenarioSpecification) -> Result<(), SnmpError> {
    specification.plan()?.prepare().await?.execute().await
}

#[derive(Debug, Clone)]
struct SetBinding {
    input: SetValueBinding,
    wire_value: Option<async_snmp::Value>,
}

impl SetBinding {
    fn new(item: SetItemSpec, pos: usize) -> Result<Self, SnmpInputError> {
        let value = match item.value {
            SnmpSetValueSpecification::Explicit(value) => SnmpSetValue::Explicit(value),
            SnmpSetValueSpecification::ProfileText(profile_text) => {
                SnmpSetValue::ProfileText { profile_text }
            }
            SnmpSetValueSpecification::TypedText { syntax, text } => {
                let value = encode_typed_value(&syntax, &text)
                    .map_err(|error| SnmpInputError::set_value_at(pos, &item.oid, error))?;
                SnmpSetValue::Explicit(value)
            }
        };
        Ok(Self {
            input: SetValueBinding {
                oid: item.oid,
                label: item.label,
                utc_index: item.utc_index,
                value,
            },
            wire_value: None,
        })
    }

    fn encode_available(
        &mut self,
        pos: usize,
        instance: Option<&SnmpOid>,
        profile: Option<&DeviceProfile>,
    ) -> Result<(), SnmpInputError> {
        self.wire_value = match &self.input.value {
            SnmpSetValue::Explicit(value) => Some(wire_value(pos, &self.input.oid, value)?),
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
            SnmpSetValue::Explicit(value) => wire_value(pos, &self.input.oid, value),
            SnmpSetValue::ProfileText { profile_text } => {
                let value = encode_profile_value(oid, profile_text, profile)
                    .map_err(|source| SnmpInputError::set_value_at(pos, oid, source))?;
                async_snmp::Value::try_from(&value).map_err(|error| error.at_item(pos, oid))
            }
        }
    }

    fn finish(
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

#[derive(Debug, Clone)]
pub(crate) struct SetValueBinding {
    pub(crate) oid: String,
    pub(crate) label: Option<String>,
    pub(crate) utc_index: Option<UtcIndexSpec>,
    pub(crate) value: SnmpSetValue,
}
