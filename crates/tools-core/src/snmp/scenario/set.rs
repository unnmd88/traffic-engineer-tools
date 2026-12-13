use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::{
    Scn,
    snmp::{
        DeviceProfile, PlannedOid, SnmpClient, SnmpError, SnmpInputError, SnmpOid,
        SnmpRequestOptions, SnmpValue, SnmpWriteAccess, Target, TargetSpec, UtcIndexSpec,
        addressing::{discovery_profile, plan_item_oid},
        builders::{encode_profile_value, encode_typed_value},
        client::validate_set_item_count,
        site_id::discover_scn,
        target::ResolvedTarget,
        transport::prepare_write_clients,
    },
};

use super::specifications::{SetItemSpec, SnmpSetValueSpecification};

/// A declarative SET request for one SNMP agent.
#[derive(Debug, Clone)]
pub struct SetRequest {
    pub(super) target: TargetSpec,
    pub(super) access: SnmpWriteAccess,
    pub(super) items: Vec<SetItemSpec>,
}

impl SetRequest {
    /// Describes the bindings to write to an endpoint or a configured SNMP target.
    pub fn new(
        target: impl Into<TargetSpec>,
        access: impl Into<SnmpWriteAccess>,
        items: impl IntoIterator<Item = SetItemSpec>,
    ) -> Self {
        Self {
            target: target.into(),
            access: access.into(),
            items: items.into_iter().collect(),
        }
    }

    /// Validates the target, binding count, and any values that can be encoded offline.
    ///
    /// # Errors
    ///
    /// Returns an error if the target, binding count, or any of the items is invalid.
    pub fn plan(self) -> Result<SetPlan, SnmpInputError> {
        let target = self.target.resolve()?;
        validate_set_item_count(self.items.len())?;
        let items = plan_set(target.profile, self.items)?;
        let mut plan = SetPlan {
            target,
            access: self.access,
            items,
        };
        plan.resolve_bindings()?;
        Ok(plan)
    }

    /// Plans, prepares, and sends the request once.
    ///
    /// # Errors
    ///
    /// Returns an error if planning, preparation, or execution fails.
    pub async fn run(self, options: SnmpRequestOptions) -> Result<(), SnmpError> {
        self.plan()?.prepare(options).await?.execute().await
    }
}

/// A SET validated offline, with any pending SCN bindings and encodings.
#[derive(Debug, Clone)]
pub struct SetPlan {
    pub(super) target: ResolvedTarget,
    access: SnmpWriteAccess,
    items: Vec<(PlannedOid, SetBinding)>,
}

impl SetPlan {
    /// Returns the validated endpoint before network resolution.
    pub const fn target(&self) -> &Target {
        &self.target.endpoint
    }

    /// Returns the selected profile, if any.
    pub const fn profile(&self) -> Option<&'static DeviceProfile> {
        self.target.profile
    }

    /// Returns the SCN supplied to the plan, if any.
    pub const fn scn(&self) -> Option<&Scn> {
        self.target.scn.as_ref()
    }

    /// Iterates over instance OIDs and any OIDs waiting for an SCN.
    pub fn oids(&self) -> impl ExactSizeIterator<Item = &PlannedOid> {
        self.items.iter().map(|(oid, _)| oid)
    }

    /// Whether one or more bindings still need an SCN.
    pub fn needs_scn(&self) -> bool {
        self.oids().any(|oid| oid.pending_scn().is_some())
    }

    /// Whether preparation can discover the SCN for the pending bindings.
    pub fn can_discover_scn(&self) -> bool {
        self.needs_scn()
            && self
                .profile()
                .is_some_and(DeviceProfile::supports_scn_discovery)
    }

    /// Completes pending OIDs and dependent encodings with an SCN supplied by the caller.
    ///
    /// Already resolved OIDs retain their indices.
    ///
    /// # Errors
    ///
    /// Returns an item error if the resulting instance OID or value is invalid.
    pub fn with_scn(mut self, scn: &Scn) -> Result<Self, SnmpInputError> {
        if self.needs_scn() {
            self.target.scn = Some(scn.clone());
            self.resolve_bindings()?;
        }
        Ok(self)
    }

    /// Checks offline whether preparation can resolve every pending SCN index.
    ///
    /// # Errors
    ///
    /// Returns an item error when a pending OID needs an externally supplied SCN.
    pub fn validate_discovery(&self) -> Result<(), SnmpInputError> {
        discovery_profile(self.profile(), self.oids()).map(|_| ())
    }

    /// Opens the required clients and finishes the bindings. Writes start in
    /// [PreparedSet::execute].
    ///
    /// # Errors
    ///
    /// Returns an error if an SCN is required and unavailable, the transport or
    /// discovery fails, or the discovered SCN produces invalid addressing or values.
    pub async fn prepare(self, options: SnmpRequestOptions) -> Result<PreparedSet, SnmpError> {
        let profile = self.profile();
        let discovery = discovery_profile(profile, self.oids())?;
        let clients =
            prepare_write_clients(self.target.endpoint, self.access, options, discovery.is_some())
                .await?;
        let discovered_scn = discover_scn(discovery, clients.reader()).await?;
        let mut items = self.items;
        if let Some(scn) = &discovered_scn {
            for (oid, _) in &mut items {
                oid.bind_utc_scn(scn)?;
            }
        }
        let bindings = items
            .into_iter()
            .enumerate()
            .map(|(pos, (oid, binding))| {
                let oid = oid.into_oid();
                let value = binding.finish(pos, &oid, profile)?;
                Ok((oid, value))
            })
            .collect::<Result<Vec<_>, SnmpInputError>>()?;
        Ok(PreparedSet::new(clients.writer, bindings, self.target.scn.or(discovered_scn)))
    }

    pub(crate) fn inputs(&self) -> impl ExactSizeIterator<Item = &SetValueBinding> {
        self.items.iter().map(|(_, item)| &item.input)
    }

    fn resolve_bindings(&mut self) -> Result<(), SnmpInputError> {
        for (pos, (oid, binding)) in self.items.iter_mut().enumerate() {
            if let Some(scn) = &self.target.scn {
                oid.bind_utc_scn(scn)?;
            }
            binding.encode_available(pos, oid, self.target.profile)?;
        }
        Ok(())
    }
}

fn plan_set(
    profile: Option<&DeviceProfile>,
    items: Vec<SetItemSpec>,
) -> Result<Vec<(PlannedOid, SetBinding)>, SnmpInputError> {
    items
        .into_iter()
        .enumerate()
        .map(|(pos, item)| {
            let oid = plan_item_oid(profile, pos, &item.oid, item.utc_index.as_ref())?;
            Ok((oid, SetBinding::new(item, pos)?))
        })
        .collect()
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
        oid: &PlannedOid,
        profile: Option<&DeviceProfile>,
    ) -> Result<(), SnmpInputError> {
        if self.wire_value.is_some() {
            return Ok(());
        }
        self.wire_value = match &self.input.value {
            SnmpSetValue::Explicit(value) => Some(wire_value(pos, &self.input.oid, value)?),
            SnmpSetValue::ProfileText { .. } => oid
                .instance_oid()
                .or_else(|| profile.is_none().then(|| oid.base_or_instance_oid()))
                .map(|instance| self.encode_at(pos, instance, profile))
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

/// An SNMP SET with its client and instance OIDs prepared.
#[derive(derive_more::Debug)]
pub struct PreparedSet {
    #[debug(skip)]
    client: SnmpClient,
    scn: Option<Scn>,
    bindings: Vec<(async_snmp::Oid, async_snmp::Value)>,
}

impl PreparedSet {
    fn new(client: SnmpClient, items: Vec<(SnmpOid, async_snmp::Value)>, scn: Option<Scn>) -> Self {
        let bindings = items
            .into_iter()
            .map(|(oid, value)| (oid.inner().clone(), value))
            .collect();
        Self {
            client,
            scn,
            bindings,
        }
    }

    /// Returns the resolved UDP address of the agent.
    pub fn peer_addr(&self) -> SocketAddr {
        self.client.socket_addr()
    }

    /// Returns the supplied or discovered SCN.
    pub const fn scn(&self) -> Option<&Scn> {
        self.scn.as_ref()
    }

    /// Iterates over final instance OIDs in binding order.
    pub fn oids(&self) -> impl ExactSizeIterator<Item = SnmpOid> + '_ {
        self.bindings
            .iter()
            .map(|(oid, _)| SnmpOid::new(oid.clone()))
    }

    /// Returns the final instance OIDs and encoded values in request order.
    pub fn bindings(&self) -> impl ExactSizeIterator<Item = (SnmpOid, SnmpValue)> + '_ {
        self.bindings
            .iter()
            .map(|(oid, value)| (SnmpOid::new(oid.clone()), SnmpValue::from(value)))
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
