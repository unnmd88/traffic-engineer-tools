use itertools::Either::{Left, Right};
use serde::{Deserialize, Serialize};

use crate::{Scn, stage::Stage};

use super::{
    description::{
        OperationDescription, OperationKind, ScenarioDescription, SnmpGetItemDescription,
        SnmpSetItemDescription,
    },
    specifications::{
        GetItemSpec, Operation, ScenarioSpec, SetItemSpec, SnmpSetValueSpecification, UtcIndexSpec,
        ValueDecoder,
    },
    target::{ResolvedTarget, SnmpWriteAccess, Target, parse_scn, resolve_profile},
};
use crate::snmp::{
    Community, DeviceProfile, PhaseCycleError, ScenarioError, SnmpInputError, SnmpOid, SnmpValue,
    builders::{encode_profile_value, encode_typed_value},
    client::validate_set_item_count,
    phase_control::{encode_phase, plan_phase_control},
    phase_cycle::{PlannedPhaseStep, plan_steps},
    registry::device_profiles::{
        Address, PhaseProcedure, ProfileObject, UtcTimestamp, oid_from_arcs,
    },
};

/// An instance OID resolved as far as the scenario inputs allow.
#[derive(Debug, Clone)]
pub struct PlannedOid {
    oid: SnmpOid,
    scn_input: Option<ItemInput>,
    timestamp: UtcTimestamp,
}

impl PlannedOid {
    fn new(
        input: ItemInput,
        address: Result<(SnmpOid, bool), SnmpInputError>,
    ) -> Result<Self, SnmpInputError> {
        let (oid, indexed) = address.map_err(|error| error.at_item(input.pos, &input.oid))?;
        Ok(Self {
            oid,
            scn_input: indexed.then_some(input),
            timestamp: UtcTimestamp::NOW,
        })
    }

    /// Returns the complete instance OID, when available.
    pub fn instance_oid(&self) -> Option<&SnmpOid> {
        self.scn_input.is_none().then_some(&self.oid)
    }

    /// Returns the base OID and wire timestamp if this instance still needs an SCN.
    pub fn pending_scn(&self) -> Option<(&SnmpOid, u32)> {
        self.scn_input
            .as_ref()
            .map(|_| (&self.oid, self.timestamp.index()))
    }

    pub(in crate::snmp) fn bind_utc_scn(&mut self, scn: &Scn) -> Result<(), SnmpInputError> {
        if let Some(input) = &self.scn_input {
            let suffix = self
                .timestamp
                .encode(scn)
                .map_err(|reason| input.invalid_oid(reason))?;
            let instance = self.oid.with_suffix(&suffix);
            instance
                .validate()
                .map_err(|error| error.at_item(input.pos, &input.oid))?;
            self.oid = instance;
            self.scn_input = None;
        }
        Ok(())
    }

    pub(crate) fn into_oid(self) -> SnmpOid {
        assert!(self.scn_input.is_none(), "SCN suffix must be bound before using the OID");
        self.oid
    }
}

#[derive(Debug, Clone)]
struct ItemInput {
    pos: usize,
    oid: String,
}

impl ItemInput {
    fn invalid_oid(&self, reason: impl Into<String>) -> SnmpInputError {
        SnmpInputError::Oid {
            oid: self.oid.clone(),
            pos: Some(self.pos),
            reason: reason.into(),
        }
    }
}

pub(super) fn plan_item_oid(
    profile: Option<&DeviceProfile>,
    pos: usize,
    raw: &str,
    utc_index: Option<&UtcIndexSpec>,
) -> Result<PlannedOid, SnmpInputError> {
    let text = raw.trim();
    let input = ItemInput {
        pos,
        oid: raw.to_owned(),
    };
    let address = if SnmpOid::looks_numeric(text) {
        SnmpOid::parse(text).and_then(|oid| {
            if utc_index.is_some() {
                validate_utc_base(profile, &oid)?;
            }
            Ok((oid, utc_index.is_some()))
        })
    } else {
        let profile = profile
            .ok_or_else(|| input.invalid_oid("a profile is required for catalog addressing"))?;
        profile
            .find_object(text)
            .and_then(|object| object_oid(object, text))
    };
    let mut oid = PlannedOid::new(input, address)?;
    if let Some(index) = utc_index {
        let input = oid.scn_input.as_ref().ok_or_else(|| {
            SnmpInputError::oid(raw, "object does not accept a UTC SCN index").at_item(pos, raw)
        })?;
        if let Some(timestamp) = &index.timestamp {
            oid.timestamp = UtcTimestamp::parse(timestamp)
                .ok_or_else(|| input.invalid_oid("expected a UTC timestamp index in 1..=86401"))?;
        }
    }
    Ok(oid)
}

pub(in crate::snmp) fn plan_profile_oid(
    object: &ProfileObject,
    role: &str,
    position: usize,
) -> Result<PlannedOid, SnmpInputError> {
    let label = object.mib_name.unwrap_or(role);
    let input = ItemInput {
        pos: position,
        oid: label.into(),
    };
    PlannedOid::new(input, object_oid(object, label))
}

fn object_oid(object: &ProfileObject, label: &str) -> Result<(SnmpOid, bool), SnmpInputError> {
    let (oid, indexed) = match object.address {
        Address::Scalar { base } => (oid_from_arcs(base).child(0), false),
        Address::Fixed { base, index } => (oid_from_arcs(base).child(index), false),
        Address::WithScn { base } => (oid_from_arcs(base), true),
        Address::SingleArc { .. } => {
            return Err(SnmpInputError::oid(label, "object requires an explicit instance OID"));
        }
    };
    oid.validate()?;
    Ok((oid, indexed))
}

fn validate_utc_base(
    profile: Option<&DeviceProfile>,
    base: &SnmpOid,
) -> Result<(), SnmpInputError> {
    if let Some(profile) = profile
        && (profile
            .find_base(base)
            .is_some_and(|object| !matches!(object.address, Address::WithScn { .. }))
            || profile.find_instance(base).is_some())
    {
        return Err(SnmpInputError::oid(
            base.to_string(),
            "expected a base OID that accepts an SCN index",
        ));
    }
    Ok(())
}

/// One GET item resolved as far as the supplied parameters allow.
#[derive(Debug, Clone)]
pub struct PlannedGetItem {
    oid: PlannedOid,
    input: GetItemSpec,
}

impl PlannedGetItem {
    /// Returns the final instance OID when all required inputs are available.
    pub fn instance_oid(&self) -> Option<&SnmpOid> {
        self.oid.instance_oid()
    }

    /// Returns the base OID and wire timestamp if this item still needs an SCN.
    pub fn pending_scn(&self) -> Option<(&SnmpOid, u32)> {
        self.oid.pending_scn()
    }

    /// Returns the caller-supplied result label, if any.
    pub fn label(&self) -> Option<&str> {
        self.input.label.as_deref()
    }

    pub(crate) fn into_parts(self) -> (SnmpOid, Option<String>, ValueDecoder) {
        (self.oid.into_oid(), self.input.label, self.input.decoder)
    }
}

/// The result of resolving the items of a GET without network access.
#[derive(Debug, Clone)]
pub struct GetItemsPlan {
    profile: Option<&'static DeviceProfile>,
    items: Vec<PlannedGetItem>,
}

impl GetItemsPlan {
    /// Returns the selected profile, if any.
    pub const fn profile(&self) -> Option<&'static DeviceProfile> {
        self.profile
    }

    /// Returns the items in input order.
    pub fn items(&self) -> &[PlannedGetItem] {
        &self.items
    }

    /// Whether any item still depends on an SCN.
    pub fn needs_scn(&self) -> bool {
        self.items.iter().any(|item| item.oid.scn_input.is_some())
    }

    /// Completes all pending OIDs with a known SCN, without network access.
    ///
    /// # Errors
    ///
    /// Returns an item error if the resulting instance OID is invalid.
    pub fn with_scn(mut self, scn: &Scn) -> Result<Self, SnmpInputError> {
        self.bind_scn(scn)?;
        Ok(self)
    }

    fn bind_scn(&mut self, scn: &Scn) -> Result<(), SnmpInputError> {
        for item in &mut self.items {
            item.oid.bind_utc_scn(scn)?;
        }
        Ok(())
    }

    pub(crate) fn discovery_profile(
        &self,
    ) -> Result<Option<&'static DeviceProfile>, SnmpInputError> {
        discovery_profile(self.profile, self.items.iter().map(|item| &item.oid))
    }

    pub(crate) fn into_items(self) -> Vec<PlannedGetItem> {
        self.items
    }
}

/// Resolves GET items independently of any endpoint, credentials, or network access.
///
/// Numeric OIDs are used as supplied unless an explicit UTC index is requested.
/// Names and aliases use the selected profile. If an item needs an SCN and none
/// is supplied, use [`GetItemsPlan::with_scn`] to finish it.
///
/// # Errors
///
/// Returns an error if the profile, SCN, or any of the items is invalid.
pub fn plan_get_items(
    items: impl IntoIterator<Item: Into<GetItemSpec>>,
    profile: Option<&str>,
    scn: Option<&str>,
) -> Result<GetItemsPlan, SnmpInputError> {
    let profile = resolve_profile(profile)?;
    let scn = scn.map(parse_scn).transpose()?;
    let plan = plan_get(profile, items.into_iter().map(Into::into))?;
    match scn {
        Some(scn) => plan.with_scn(&scn),
        None => Ok(plan),
    }
}

fn plan_get(
    profile: Option<&'static DeviceProfile>,
    items: impl IntoIterator<Item = GetItemSpec>,
) -> Result<GetItemsPlan, SnmpInputError> {
    let items = items
        .into_iter()
        .enumerate()
        .map(|(pos, item)| plan_get_item(profile, pos, item))
        .collect::<Result<_, _>>()?;
    Ok(GetItemsPlan { profile, items })
}

fn plan_get_item(
    profile: Option<&DeviceProfile>,
    pos: usize,
    item: GetItemSpec,
) -> Result<PlannedGetItem, SnmpInputError> {
    Ok(PlannedGetItem {
        oid: plan_item_oid(profile, pos, &item.oid, item.utc_index.as_ref())?,
        input: item,
    })
}

pub(in crate::snmp) fn discovery_profile<'a>(
    profile: Option<&'static DeviceProfile>,
    oids: impl IntoIterator<Item = &'a PlannedOid>,
) -> Result<Option<&'static DeviceProfile>, SnmpInputError> {
    let Some(input) = oids.into_iter().find_map(|oid| oid.scn_input.as_ref()) else {
        return Ok(None);
    };
    match profile {
        Some(profile) if profile.supports_scn_discovery() => Ok(Some(profile)),
        Some(profile) => Err(input.invalid_oid(format!(
            "SCN discovery is unavailable with profile '{}'",
            profile.name()
        ))),
        None => {
            Err(input.invalid_oid("OID requires a known SCN or a profile that can discover it"))
        }
    }
}

impl ScenarioSpec {
    /// Validates the scenario and resolves everything possible without network access.
    ///
    /// Any OIDs that still need an SCN can be completed with [ScenarioPlan::with_scn]
    /// or, if the selected profile supports discovery, [ScenarioPlan::prepare].
    ///
    /// # Errors
    ///
    /// Returns an error for invalid input or an unsupported operation for the profile.
    pub fn plan(self) -> Result<ScenarioPlan, ScenarioError> {
        let ResolvedTarget {
            endpoint,
            profile,
            scn,
        } = self.target.resolve()?;
        let operation = match self.operation {
            Operation::Get { community, items } => {
                if items.is_empty() {
                    return Err(SnmpInputError::EmptyRequest.into());
                }
                PlannedOperation::Get {
                    community,
                    items: plan_get(profile, items)?,
                }
            }
            Operation::Set { access, items } => {
                validate_set_item_count(items.len())?;
                PlannedOperation::Set {
                    access,
                    items: plan_set(profile, items)?,
                }
            }
            Operation::RequestPhase { access, stage } => {
                let procedure = plan_phase_control(profile)?;
                let value = encode_phase(&procedure, &stage)?;
                PlannedOperation::Phase(Box::new(PlannedPhase {
                    access,
                    procedure,
                    phases: PlannedPhases::Single { stage, value },
                }))
            }
            Operation::PhaseCycle { access, steps } => {
                if steps.is_empty() {
                    return Err(PhaseCycleError::Empty.into());
                }
                let procedure = plan_phase_control(profile).map_err(PhaseCycleError::from)?;
                let steps = plan_steps(&procedure, steps)?;
                PlannedOperation::Phase(Box::new(PlannedPhase {
                    access,
                    procedure,
                    phases: PlannedPhases::Cycle(steps),
                }))
            }
        };
        let mut plan = ScenarioPlan {
            target: endpoint,
            profile,
            scn: None,
            operation,
        };
        plan.resolve_scn(scn.as_ref())?;
        plan.scn = scn;
        Ok(plan)
    }
}

/// A scenario validated without network access, with any pending SCN bindings.
#[derive(Debug, Clone)]
pub struct ScenarioPlan {
    pub(super) target: Target,
    profile: Option<&'static DeviceProfile>,
    pub(super) scn: Option<Scn>,
    pub(super) operation: PlannedOperation,
}

#[derive(Debug, Clone)]
pub(super) enum PlannedOperation {
    Get {
        community: Community,
        items: GetItemsPlan,
    },
    Set {
        access: SnmpWriteAccess,
        items: Vec<(PlannedOid, SetBinding)>,
    },
    Phase(Box<PlannedPhase>),
}

#[derive(Debug, Clone)]
pub(super) struct PlannedPhase {
    pub(super) access: SnmpWriteAccess,
    pub(super) procedure: PhaseProcedure<PlannedOid>,
    pub(super) phases: PlannedPhases,
}

#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "The phase plan is already boxed")]
pub(super) enum PlannedPhases {
    Single { stage: Stage, value: SnmpValue },
    Cycle(Vec<PlannedPhaseStep>),
}

impl ScenarioPlan {
    /// Returns the validated endpoint before network resolution.
    pub const fn target(&self) -> &Target {
        &self.target
    }

    /// Returns the kind of operation represented by the plan.
    pub const fn kind(&self) -> OperationKind {
        match &self.operation {
            PlannedOperation::Get { .. } => OperationKind::Get,
            PlannedOperation::Set { .. } => OperationKind::Set,
            PlannedOperation::Phase(phase) => match &phase.phases {
                PlannedPhases::Single { .. } => OperationKind::RequestPhase,
                PlannedPhases::Cycle(_) => OperationKind::PhaseCycle,
            },
        }
    }

    /// Returns configured inputs for display without communities or decoder callbacks.
    pub fn description(&self) -> ScenarioDescription {
        let operation = match &self.operation {
            PlannedOperation::Get { items, .. } => OperationDescription::Get(
                items
                    .items()
                    .iter()
                    .map(|item| SnmpGetItemDescription {
                        name: item.input.label.clone(),
                        oid: item.input.oid.clone(),
                        with_scn: item.input.utc_index.is_some(),
                        utc_timestamp: timestamp(&item.input.utc_index),
                    })
                    .collect(),
            ),
            PlannedOperation::Set { items, .. } => OperationDescription::Set(
                items
                    .iter()
                    .map(|(_, binding)| SnmpSetItemDescription {
                        name: binding.input.label.clone(),
                        oid: binding.input.oid.clone(),
                        value: binding.input.value.clone(),
                        with_scn: binding.input.utc_index.is_some(),
                        utc_timestamp: timestamp(&binding.input.utc_index),
                    })
                    .collect(),
            ),
            PlannedOperation::Phase(phase) => match &phase.phases {
                PlannedPhases::Single { stage, .. } => {
                    OperationDescription::RequestPhase(stage.clone())
                }
                PlannedPhases::Cycle(steps) => OperationDescription::PhaseCycle(
                    steps.iter().map(|step| step.step.clone()).collect(),
                ),
            },
        };
        ScenarioDescription {
            target: self.target.to_string(),
            profile: self.profile.map(|profile| profile.name().to_owned()),
            scn: self.scn.as_ref().map(ToString::to_string),
            discover_scn: self.needs_scn(),
            operation,
        }
    }

    /// Returns the OIDs in item order for GET and SET or procedure order for phases.
    pub fn oids(&self) -> impl Iterator<Item = &PlannedOid> {
        match &self.operation {
            PlannedOperation::Get { items, .. } => Left(items.items.iter().map(|item| &item.oid)),
            PlannedOperation::Set { items, .. } => Right(Left(items.iter().map(|(oid, _)| oid))),
            PlannedOperation::Phase(phase) => Right(Right(phase.procedure.addresses())),
        }
    }

    /// Whether one or more OIDs are waiting for an SCN.
    pub fn needs_scn(&self) -> bool {
        self.oids().any(|oid| oid.scn_input.is_some())
    }

    /// Whether preparation can discover the SCN for the pending OIDs.
    pub fn can_discover_scn(&self) -> bool {
        self.needs_scn()
            && self
                .profile
                .is_some_and(DeviceProfile::supports_scn_discovery)
    }

    /// Completes pending OIDs and any dependent SET values without opening a transport.
    ///
    /// Already resolved OIDs retain their indices.
    ///
    /// # Errors
    ///
    /// Returns an item error if the resulting instance OID or value is invalid.
    pub fn with_scn(mut self, scn: &Scn) -> Result<Self, SnmpInputError> {
        if self.needs_scn() {
            self.resolve_scn(Some(scn))?;
            self.scn = Some(scn.clone());
        }
        Ok(self)
    }

    pub(crate) const fn profile(&self) -> Option<&'static DeviceProfile> {
        self.profile
    }

    /// Checks offline whether preparation can resolve every pending SCN index.
    ///
    /// # Errors
    ///
    /// Returns an item error when a pending OID needs an externally supplied SCN.
    pub fn validate_discovery(&self) -> Result<(), SnmpInputError> {
        discovery_profile(self.profile, self.oids()).map(|_| ())
    }

    fn resolve_scn(&mut self, scn: Option<&Scn>) -> Result<(), SnmpInputError> {
        match &mut self.operation {
            PlannedOperation::Get { items, .. } => {
                if let Some(scn) = scn {
                    items.bind_scn(scn)?;
                }
            }
            PlannedOperation::Set { items, .. } => {
                for (pos, (oid, binding)) in items.iter_mut().enumerate() {
                    if let Some(scn) = scn {
                        oid.bind_utc_scn(scn)?;
                    }
                    binding.encode_available(pos, oid, self.profile)?;
                }
            }
            PlannedOperation::Phase(phase) => {
                if let Some(scn) = scn {
                    for oid in phase.procedure.addresses_mut() {
                        oid.bind_utc_scn(scn)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn timestamp(index: &Option<UtcIndexSpec>) -> Option<String> {
    index.as_ref().and_then(|index| index.timestamp.clone())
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
pub(crate) struct SetBinding {
    pub(crate) input: SetValueBinding,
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
                .or_else(|| profile.is_none().then_some(&oid.oid))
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

    pub(super) fn finish(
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
