use super::{
    DeviceProfile, ScnSource, SnmpClient, SnmpError, SnmpInputError, SnmpOid, SnmpTarget,
    item::OidTarget,
    registry::device_profiles::{Address, ProfileObject, ScnIndex, oid_from_arcs},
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

fn plan_oid(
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
            let object = profile.find_base(base);
            if object.is_some_and(|object| !matches!(object.address, Address::WithScn { .. }))
                || profile.find_instance(base).is_some()
            {
                return Err(SnmpInputError::oid(
                    base.to_string(),
                    "with_scn requires a base OID that accepts an SCN index",
                ));
            }
            Ok((base.clone(), true))
        }
    }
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
