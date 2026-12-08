use crate::Scn;

use super::{
    DeviceProfile, ScnSource, SnmpClient, SnmpError, SnmpInputError, SnmpOid, SnmpTarget,
    item::{GetDecoder, ItemSpec, OidTarget},
    registry::device_profiles::{Address, ProfileObject, ScnIndex, UtcTimestamp, oid_from_arcs},
    target::{parse_scn, resolve_profile},
};

#[derive(Debug, Clone)]
pub(super) struct PlannedOid {
    oid: SnmpOid,
    scn_input: Option<ItemInput>,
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
        })
    }

    fn bind_scn(&mut self, suffix: &SnmpOid) -> Result<(), SnmpInputError> {
        if let Some(input) = &self.scn_input {
            let instance = self.oid.with_suffix(suffix);
            instance
                .validate()
                .map_err(|error| error.at_item(input.pos, &input.oid))?;
            self.oid = instance;
            self.scn_input = None;
        }
        Ok(())
    }

    pub(super) fn into_oid(self) -> SnmpOid {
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
    target: &OidTarget,
    pos: usize,
    raw: &str,
) -> Result<PlannedOid, SnmpInputError> {
    let input = ItemInput {
        pos,
        oid: raw.to_owned(),
    };
    PlannedOid::new(input, plan_oid(profile, target))
}

pub(super) fn plan_profile_oid(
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

pub(super) fn plan_oid(
    profile: Option<&DeviceProfile>,
    target: &OidTarget,
) -> Result<(SnmpOid, bool), SnmpInputError> {
    match target {
        OidTarget::Object(name) => {
            let profile = profile.ok_or_else(|| {
                SnmpInputError::oid(name, "a profile is required for catalog addressing")
            })?;
            let object = profile.find_object(name)?;
            object_oid(object, name)
        }
        OidTarget::Exact(oid) => {
            oid.validate()?;
            Ok((oid.clone(), false))
        }
        OidTarget::Profile(oid) => {
            let base = profile.and_then(|profile| profile.find_base(oid));
            if let Some(object) = base {
                return object_oid(object, &oid.to_string());
            }
            oid.validate()?;
            Ok((oid.clone(), false))
        }
        OidTarget::WithScn(base) => {
            base.validate()?;
            let profile = profile
                .filter(|profile| profile.scn.is_some())
                .ok_or_else(|| {
                    SnmpInputError::oid(
                        base.to_string(),
                        "OID requires a profile with SCN indexing",
                    )
                })?;
            validate_utc_base(Some(profile), base)?;
            Ok((base.clone(), true))
        }
    }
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
    timestamp: UtcTimestamp,
    label: Option<String>,
    decoder: GetDecoder,
}

impl PlannedGetItem {
    /// Returns the final instance OID when all required inputs are available.
    pub fn instance_oid(&self) -> Option<&SnmpOid> {
        self.oid.scn_input.is_none().then_some(&self.oid.oid)
    }

    /// Returns the base OID and wire timestamp if this item still needs an SCN.
    pub fn pending_scn(&self) -> Option<(&SnmpOid, u32)> {
        self.oid
            .scn_input
            .as_ref()
            .map(|_| (&self.oid.oid, self.timestamp.index()))
    }

    /// Returns the caller-supplied result label, if any.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    pub(super) fn into_parts(self) -> (SnmpOid, Option<String>, GetDecoder) {
        (self.oid.into_oid(), self.label, self.decoder)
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
        self.first_pending().is_some()
    }

    /// Completes all pending OIDs with a known SCN, without network access.
    ///
    /// # Errors
    ///
    /// Returns an item error if the resulting instance OID is invalid.
    pub fn with_scn(mut self, scn: &Scn) -> Result<Self, SnmpInputError> {
        for item in &mut self.items {
            if let Some(input) = &item.oid.scn_input {
                let suffix = item
                    .timestamp
                    .encode(scn)
                    .map_err(|reason| input.invalid_oid(reason))?;
                item.oid.bind_scn(&suffix)?;
            }
        }
        Ok(self)
    }

    fn first_pending(&self) -> Option<&ItemInput> {
        self.items
            .iter()
            .find_map(|item| item.oid.scn_input.as_ref())
    }

    pub(super) fn discovery_profile(
        &self,
    ) -> Result<Option<&'static DeviceProfile>, SnmpInputError> {
        let Some(input) = self.first_pending() else {
            return Ok(None);
        };
        match self.profile {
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

    pub(super) fn into_items(self) -> Vec<PlannedGetItem> {
        self.items
    }
}

/// Resolves GET items independently of any endpoint, credentials, or network access.
///
/// Numeric OIDs are used as supplied unless an explicit UTC index is requested.
/// Names and aliases use the selected profile. If an item needs an SCN and none
/// is supplied, use [`GetItemsPlan::with_scn`] or [`super::prepare_get`] to finish it.
///
/// # Errors
///
/// Returns an error if the profile, SCN, or any of the items is invalid.
pub fn plan_get_items(
    items: impl IntoIterator<Item: Into<ItemSpec>>,
    profile: Option<&str>,
    scn: Option<&str>,
) -> Result<GetItemsPlan, SnmpInputError> {
    let profile = resolve_profile(profile)?;
    let scn = scn.map(parse_scn).transpose()?;
    let items = items
        .into_iter()
        .enumerate()
        .map(|(pos, item)| plan_get_item(profile, pos, item.into()))
        .collect::<Result<_, _>>()?;
    let plan = GetItemsPlan { profile, items };
    match scn {
        Some(scn) => plan.with_scn(&scn),
        None => Ok(plan),
    }
}

fn plan_get_item(
    profile: Option<&DeviceProfile>,
    pos: usize,
    item: ItemSpec,
) -> Result<PlannedGetItem, SnmpInputError> {
    let text = item.oid.trim();
    let invalid = |reason| SnmpInputError::oid(&item.oid, reason).at_item(pos, &item.oid);
    let address = if SnmpOid::looks_numeric(text) {
        SnmpOid::parse(text).and_then(|oid| {
            if item.utc_index.is_some() {
                validate_utc_base(profile, &oid)?;
            }
            Ok((oid, item.utc_index.is_some()))
        })
    } else {
        let profile =
            profile.ok_or_else(|| invalid("a profile is required for catalog addressing"))?;
        profile
            .find_object(text)
            .and_then(|object| object_oid(object, text))
    };
    let oid = PlannedOid::new(
        ItemInput {
            pos,
            oid: item.oid.clone(),
        },
        address,
    )?;
    if item.utc_index.is_some() && oid.scn_input.is_none() {
        return Err(invalid("object does not accept a UTC SCN index"));
    }
    let timestamp = match item.utc_index.and_then(|index| index.timestamp) {
        Some(value) => UtcTimestamp::parse(&value)
            .ok_or_else(|| invalid("expected a UTC timestamp index in 1..=86401"))?,
        None => UtcTimestamp::NOW,
    };
    Ok(PlannedGetItem {
        oid,
        timestamp,
        label: item.label,
        decoder: item.decoder,
    })
}

#[derive(Debug, Clone)]
pub(super) struct ScnDiscoveryPlan {
    profile: &'static DeviceProfile,
    index: ScnIndex,
    first_item: ItemInput,
}

impl ScnDiscoveryPlan {
    /// Binds a supplied SCN or plans one discovery for every indexed OID.
    pub(super) fn for_oids<'a>(
        target: &SnmpTarget,
        oids: impl IntoIterator<Item = &'a mut PlannedOid>,
    ) -> Result<Option<Self>, SnmpInputError> {
        let mut oids = oids.into_iter();
        while let Some(oid) = oids.next() {
            let Some(input) = &oid.scn_input else {
                continue;
            };
            let (profile, support) = target
                .profile()
                .and_then(|profile| Some((profile, profile.scn?)))
                .ok_or_else(|| input.invalid_oid("OID requires a profile with SCN indexing"))?;

            return match target.scn_source() {
                Some(ScnSource::Known(scn)) => {
                    let suffix = support
                        .index
                        .encode(scn)
                        .map_err(|reason| input.invalid_oid(reason))?;
                    for oid in std::iter::once(oid).chain(oids) {
                        oid.bind_scn(&suffix)?;
                    }
                    Ok(None)
                }
                Some(ScnSource::Discover) if support.discovery.is_some() => Ok(Some(Self {
                    profile,
                    index: support.index,
                    first_item: input.clone(),
                })),
                Some(ScnSource::Discover) => Err(input.invalid_oid(format!(
                    "SCN discovery is unavailable with profile '{}'",
                    profile.name()
                ))),
                None => Err(input.invalid_oid("OID requires a known SCN or explicit discovery")),
            };
        }
        Ok(None)
    }

    pub(super) async fn bind<'a>(
        &self,
        reader: &SnmpClient,
        oids: impl IntoIterator<Item = &'a mut PlannedOid>,
    ) -> Result<(), SnmpError> {
        tracing::info!(profile = self.profile.name(), "Discovering SNMP site identifier");
        let scn = self.profile.discover_scn(reader).await?;
        let suffix = self
            .index
            .encode(&scn)
            .map_err(|reason| self.first_item.invalid_oid(reason))?;
        for oid in oids {
            oid.bind_scn(&suffix)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub(super) struct RequestPlan<T> {
    items: Vec<(PlannedOid, T)>,
    discovery: Option<ScnDiscoveryPlan>,
}

impl<T> RequestPlan<T> {
    pub(super) fn new(
        target: &SnmpTarget,
        mut items: Vec<(PlannedOid, T)>,
    ) -> Result<Self, SnmpInputError> {
        let discovery = ScnDiscoveryPlan::for_oids(target, items.iter_mut().map(|(oid, _)| oid))?;
        Ok(Self { items, discovery })
    }

    pub(super) fn needs_discovery(&self) -> bool {
        self.discovery.is_some()
    }

    pub(super) fn inputs(&self) -> impl ExactSizeIterator<Item = &T> {
        self.items.iter().map(|(_, input)| input)
    }

    pub(super) fn items_mut(&mut self) -> impl Iterator<Item = (Option<&SnmpOid>, &mut T)> {
        self.items.iter_mut().map(|(oid, input)| {
            let instance = oid.scn_input.is_none().then_some(&oid.oid);
            (instance, input)
        })
    }

    pub(super) async fn finish(
        mut self,
        reader: &SnmpClient,
    ) -> Result<Vec<(SnmpOid, T)>, SnmpError> {
        if let Some(discovery) = self.discovery {
            discovery
                .bind(reader, self.items.iter_mut().map(|(oid, _)| oid))
                .await?;
        }
        Ok(self
            .items
            .into_iter()
            .map(|(oid, fields)| (oid.into_oid(), fields))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snmp::UtcIndexSpec;

    #[test]
    fn plans_literal_and_utc_oids_together_without_a_profile() {
        let base = "1.3.6.1.4.1.13267.3.2.5.1.1.3";
        let indexed = ItemSpec {
            label: Some("phase".into()),
            utc_index: Some(UtcIndexSpec::default()),
            ..ItemSpec::new(base)
        };
        let direct = plan_get_items([indexed.clone()], None, Some("CO101")).unwrap();
        let plan = plan_get_items([ItemSpec::new(base), indexed], None, None).unwrap();
        let base = SnmpOid::parse(base).unwrap();
        assert_eq!(plan.items()[0].instance_oid(), Some(&base));
        assert_eq!(plan.items()[1].pending_scn(), Some((&base, 1)));
        assert_eq!(plan.items()[1].label(), Some("phase"));
        let plan = plan.with_scn(&"CO101".parse().unwrap()).unwrap();
        assert!(!plan.needs_scn());
        assert_eq!(plan.items()[1].instance_oid(), direct.items()[0].instance_oid());
        assert_eq!(
            plan.items()[1].instance_oid().unwrap().to_string(),
            "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.5.67.79.49.48.49",
        );
    }

    #[test]
    fn rejects_invalid_utc_timestamps_and_conflicting_addresses_at_the_item() {
        let profile = Some("potok_ug405");
        for (oid, timestamp) in [
            ("stage", "0"),
            ("stage", "86402"),
            ("operation_mode", "2"),
            ("1.3.6.1.4.1.13267.3.2.5.1.1.3.2.1.65", "1"),
        ] {
            let item = ItemSpec {
                utc_index: Some(UtcIndexSpec {
                    timestamp: Some(timestamp.into()),
                }),
                ..ItemSpec::new(oid)
            };
            assert!(matches!(
                plan_get_items([ItemSpec::new("operation_mode"), item], profile, Some("A")),
                Err(SnmpInputError::Oid { oid: input, pos: Some(1), .. }) if input == oid
            ));
        }
    }

    #[test]
    fn profile_object_address_can_be_planned_without_a_mib_name() {
        let instance = SnmpOid::parse("1.3.6.1.4.1.54182.7.2.1.2.0").unwrap();
        let profile = DeviceProfile::by_name("signal_sxtp").unwrap();
        let object = profile.find_instance(&instance).unwrap();
        assert!(object.mib_name.is_none());

        let oid = plan_profile_oid(object, "interface version", 0).unwrap();
        assert_eq!(oid.into_oid(), instance);
    }
}
