use super::{
    ParseError, ScnSource, SnmpClient, SnmpError, SnmpOid, SnmpProfile, SnmpQueryError, SnmpTarget,
    SnmpValue, SnmpValueType,
    builders::encode_by_type,
    item::OidTarget,
    registry::device_profiles::{Address, ProfileObject, ScnIndex, builtin_profile, oid_from_arcs},
};

/// Encodes text with an explicit SNMP type or the profile encoder for the instance OID.
///
/// # Errors
///
/// Returns an error if encoding fails or if neither a type nor an encoder is available.
pub fn encode_set_value(
    oid: &SnmpOid,
    value: &str,
    value_type: Option<&str>,
    profile: Option<&SnmpProfile>,
) -> Result<SnmpValue, ParseError> {
    match value_type {
        Some(ty) => encode_typed_value(ty, value),
        None => encode_profile_value(oid, value, profile.copied()),
    }
}

pub(super) fn encode_typed_value(ty: &str, value: &str) -> Result<SnmpValue, ParseError> {
    let ty: SnmpValueType = ty
        .parse()
        .map_err(|message| ParseError::Common { message })?;
    encode_by_type(ty, value)
}

pub(super) fn encode_profile_value(
    oid: &SnmpOid,
    value: &str,
    profile: Option<SnmpProfile>,
) -> Result<SnmpValue, ParseError> {
    let write = profile
        .and_then(|profile| object_for_instance(profile, oid))
        .and_then(|object| object.write.as_ref())
        .ok_or_else(|| ParseError::Common {
            message: format!("no profile encoder for instance {oid}; specify value_type or supply a typed SNMP value"),
        })?;
    (write.encode_text)(value)
}

pub(super) fn object_for_instance(
    profile: SnmpProfile,
    oid: &SnmpOid,
) -> Option<&'static ProfileObject> {
    builtin_profile(profile)?.find_instance(oid)
}

#[derive(Debug, Clone)]
pub(super) struct PlannedOid {
    oid: SnmpOid,
    scn_input: Option<ItemInput>,
}

impl PlannedOid {
    fn new(
        input: ItemInput,
        address: Result<(SnmpOid, bool), SnmpError>,
    ) -> Result<Self, SnmpQueryError> {
        let (oid, indexed) =
            address.map_err(|error| SnmpQueryError::InvalidOidTarget(input.invalid_oid(error)))?;
        Ok(Self {
            oid,
            scn_input: indexed.then_some(input),
        })
    }

    fn bind_scn(&mut self, suffix: Option<&SnmpOid>) -> Result<(), SnmpError> {
        if let Some(input) = self.scn_input.take() {
            let suffix = suffix.ok_or_else(|| {
                input.invalid_oid(SnmpError::ResolveOid("SCN index has not been resolved".into()))
            })?;
            self.oid = self.oid.with_suffix(suffix);
            self.oid
                .validate()
                .map_err(|error| input.invalid_oid(error))?;
        }
        Ok(())
    }

    pub(super) fn finish(mut self, suffix: Option<&SnmpOid>) -> Result<SnmpOid, SnmpError> {
        self.bind_scn(suffix)?;
        Ok(self.oid)
    }
}

#[derive(Debug, Clone)]
struct ItemInput {
    pos: usize,
    oid: String,
}

impl ItemInput {
    fn invalid_oid(&self, source: SnmpError) -> SnmpError {
        SnmpError::InvalidItemOid {
            pos: self.pos,
            oid: self.oid.clone(),
            source: Box::new(source),
        }
    }
}

pub(super) fn plan_item_oid(
    profile: Option<SnmpProfile>,
    target: &OidTarget,
    pos: usize,
) -> Result<PlannedOid, SnmpQueryError> {
    let input = ItemInput {
        pos,
        oid: target.input(),
    };
    PlannedOid::new(input, plan_oid(profile, target))
}

pub(super) fn plan_profile_oid(
    object: &ProfileObject,
    role: &str,
    position: usize,
) -> Result<PlannedOid, SnmpQueryError> {
    let label = object.mib_name.unwrap_or(role);
    let input = ItemInput {
        pos: position,
        oid: label.into(),
    };
    PlannedOid::new(input, object_oid(object, label))
}

fn object_oid(object: &ProfileObject, label: &str) -> Result<(SnmpOid, bool), SnmpError> {
    let (oid, indexed) = match object.address {
        Address::Scalar { base } => (oid_from_arcs(base).child(0), false),
        Address::Fixed { base, index } => (oid_from_arcs(base).child(index), false),
        Address::WithScn { base } => (oid_from_arcs(base), true),
        Address::SingleArc { .. } => {
            return Err(SnmpError::ResolveOid(format!(
                "object '{label}' requires an explicit instance OID"
            )));
        }
    };
    oid.validate()?;
    Ok((oid, indexed))
}

fn plan_oid(
    profile: Option<SnmpProfile>,
    target: &OidTarget,
) -> Result<(SnmpOid, bool), SnmpError> {
    let catalog = profile.and_then(builtin_profile);
    match target {
        OidTarget::Object(name) => {
            let catalog = catalog.ok_or_else(|| {
                SnmpError::ResolveOid(match profile {
                    Some(profile) => format!("profile {profile} has no OID catalog"),
                    None => "a profile is required for catalog addressing".into(),
                })
            })?;
            let object = catalog.find(name).ok_or_else(|| {
                SnmpError::ResolveOid(format!("unknown profile object or alias '{name}'"))
            })?;
            object_oid(object, name)
        }
        OidTarget::Exact(oid) => {
            oid.validate()?;
            Ok((oid.clone(), false))
        }
        OidTarget::Profile(oid) => {
            let base = catalog.and_then(|catalog| catalog.find_base(oid));
            if let Some(object) = base {
                return object_oid(object, &oid.to_string());
            }
            oid.validate()?;
            Ok((oid.clone(), false))
        }
        OidTarget::WithScn(base) => {
            base.validate()?;
            let catalog = catalog
                .filter(|catalog| catalog.scn.is_some())
                .ok_or_else(|| {
                    SnmpError::ResolveOid("with_scn requires a profile with SCN indexing".into())
                })?;
            let object = catalog.find_base(base);
            if object.is_some_and(|object| !matches!(object.address, Address::WithScn { .. }))
                || catalog.find_instance(base).is_some()
            {
                return Err(SnmpError::ResolveOid(
                    "with_scn requires a base OID that accepts an SCN index".into(),
                ));
            }
            Ok((base.clone(), true))
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ScnDiscoveryPlan {
    profile: SnmpProfile,
    index: ScnIndex,
    first_item: ItemInput,
}

impl ScnDiscoveryPlan {
    /// Binds a supplied SCN or plans one discovery for every indexed OID.
    pub(super) fn for_oids<'a>(
        target: &SnmpTarget,
        oids: impl IntoIterator<Item = &'a mut PlannedOid>,
    ) -> Result<Option<Self>, SnmpQueryError> {
        let mut oids = oids.into_iter();
        while let Some(oid) = oids.next() {
            let Some(input) = &oid.scn_input else {
                continue;
            };
            let (profile, support) = target
                .profile()
                .and_then(|profile| Some((profile, builtin_profile(profile)?.scn?)))
                .ok_or_else(|| {
                    let error =
                        SnmpError::ResolveOid("OID requires a profile with SCN indexing".into());
                    SnmpQueryError::InvalidOidTarget(input.invalid_oid(error))
                })?;

            return match target.scn_source() {
                Some(ScnSource::Known(scn)) => {
                    let suffix = support.index.encode(scn).map_err(|error| {
                        SnmpQueryError::InvalidOidTarget(input.invalid_oid(error))
                    })?;
                    for oid in std::iter::once(oid).chain(oids) {
                        oid.bind_scn(Some(&suffix))
                            .map_err(SnmpQueryError::InvalidOidTarget)?;
                    }
                    Ok(None)
                }
                Some(ScnSource::Discover) if support.discovery.is_some() => Ok(Some(Self {
                    profile,
                    index: support.index,
                    first_item: input.clone(),
                })),
                Some(ScnSource::Discover) => Err(SnmpQueryError::UnsupportedScnDiscovery {
                    pos: input.pos,
                    oid: input.oid.clone(),
                    profile: Some(profile),
                }),
                None => Err(SnmpQueryError::MissingScn {
                    pos: input.pos,
                    oid: input.oid.clone(),
                }),
            };
        }
        Ok(None)
    }

    pub(super) async fn resolve(&self, reader: &SnmpClient) -> Result<SnmpOid, SnmpError> {
        tracing::info!(profile = %self.profile, "Discovering SNMP site identifier");
        let scn = self.profile.discover_scn(reader).await?;
        self.index
            .encode(&scn)
            .map_err(|error| self.first_item.invalid_oid(error))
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
    ) -> Result<Self, SnmpQueryError> {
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

    pub(super) async fn finish(self, reader: &SnmpClient) -> Result<Vec<(SnmpOid, T)>, SnmpError> {
        let suffix = match self.discovery {
            Some(discovery) => Some(discovery.resolve(reader).await?),
            None => None,
        };
        self.items
            .into_iter()
            .map(|(oid, fields)| Ok((oid.finish(suffix.as_ref())?, fields)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_object_address_can_be_planned_without_a_mib_name() {
        let instance = SnmpOid::parse("1.3.6.1.4.1.54182.7.2.1.2.0").unwrap();
        let object = object_for_instance(SnmpProfile::SignalSxtp, &instance).unwrap();
        assert!(object.mib_name.is_none());

        let oid = plan_profile_oid(object, "interface version", 0).unwrap();
        assert_eq!(oid.finish(None).unwrap(), instance);
    }
}
