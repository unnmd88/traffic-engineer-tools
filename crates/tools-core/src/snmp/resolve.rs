//! Plans OID resolution without I/O and binds the plan to a discovered SCN.

use crate::{
    scn::Scn,
    snmp::{
        ParseError, SnmpError,
        builders::encode_by_type,
        oid::SnmpOid,
        parsers::OidValueDisplayFn,
        profiles::SnmpProfile,
        registry::device_profiles::{Address, ObjectMatch, ProfileObject, builtin_profile},
        value::{SnmpValue, SnmpValueType},
    },
};

#[derive(Debug, Clone)]
pub struct SnmpGetItem {
    pub oid: SnmpOid,
    pub name: Option<String>,
    pub parser: Option<OidValueDisplayFn>,
    /// Overrides SCN indexing. See [`crate::snmp::RawSnmpOidItem::use_scn`].
    pub use_scn: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct SnmpSetItem {
    pub name: Option<String>,
    pub oid: SnmpOid,
    pub value: SnmpValue,
    /// Overrides SCN indexing. See [`crate::snmp::RawSnmpOidItem::use_scn`].
    pub use_scn: Option<bool>,
}

/// Кодирует сырое значение SET в `SnmpValue`:
/// 1) явный `value_type` → 2) builder из реестра профиля → 3) ошибка.
pub fn encode_set_value(
    oid: &SnmpOid,
    value: &str,
    value_type: Option<&str>,
    profile: Option<&SnmpProfile>,
) -> Result<SnmpValue, ParseError> {
    if let Some(ty) = value_type {
        let ty: SnmpValueType = ty.parse().map_err(|e| ParseError::Common { message: e })?;
        return encode_by_type(ty, value);
    }

    if let Some(builder) = profile
        .and_then(|profile| builtin_profile(*profile))
        .and_then(|profile| profile.match_oid(oid))
        .and_then(|matched| matched.object().write.as_ref())
        .map(|write| write.encode_text)
    {
        return builder(value);
    }

    Err(ParseError::Common {
        message: format!("no builder and no value_type for oid {oid}"),
    })
}

enum OidBinding {
    Instance(SnmpOid),
    UtcScn { base: SnmpOid },
}

struct PlannedItem<T> {
    oid: OidBinding,
    fields: T,
}

pub(crate) struct GetFields {
    name: Option<String>,
    parser: Option<OidValueDisplayFn>,
}

pub(crate) struct SetFields {
    name: Option<String>,
    value: SnmpValue,
}

pub(crate) struct ResolutionPlan<T> {
    profile: Option<SnmpProfile>,
    items: Vec<PlannedItem<T>>,
}

pub(crate) fn plan_get(
    profile: Option<SnmpProfile>,
    items: Vec<SnmpGetItem>,
) -> ResolutionPlan<GetFields> {
    let items = items
        .into_iter()
        .map(|item| {
            let (oid, object) = plan_oid(profile, item.oid, item.use_scn);
            let name = item
                .name
                .or_else(|| object.map(|object| object.mib_name.to_string()));
            let parser = item
                .parser
                .or_else(|| object.and_then(|object| object.read?.interpret));
            PlannedItem {
                oid,
                fields: GetFields { name, parser },
            }
        })
        .collect();
    ResolutionPlan { profile, items }
}

pub(crate) fn plan_set(
    profile: Option<SnmpProfile>,
    items: Vec<SnmpSetItem>,
) -> ResolutionPlan<SetFields> {
    let items = items
        .into_iter()
        .map(|item| {
            let (oid, _) = plan_oid(profile, item.oid, item.use_scn);
            PlannedItem {
                oid,
                fields: SetFields {
                    name: item.name,
                    value: item.value,
                },
            }
        })
        .collect();
    ResolutionPlan { profile, items }
}

/// Plans the request address and returns the matching object, if any.
///
/// - A known base follows its address rule. `use_scn: false` keeps an
///   SCN-indexed base as supplied. Scalar and fixed indices are still added.
/// - A known instance keeps its full address and its object's metadata.
/// - An unknown OID is indexed only with a selected profile and
///   `use_scn: true`. Otherwise the address is used as supplied.
///
/// An `OidBinding::UtcScn` defers indexing until preparation obtains the SCN.
/// Preparation reports an error if the selected profile cannot discover it.
fn plan_oid(
    profile: Option<SnmpProfile>,
    oid: SnmpOid,
    use_scn: Option<bool>,
) -> (OidBinding, Option<&'static ProfileObject>) {
    let matched = profile
        .and_then(builtin_profile)
        .and_then(|profile| profile.match_oid(&oid));
    let binding = match matched {
        Some(ObjectMatch::Base(object)) => plan_address(oid, object.address, use_scn),
        None if profile.is_some() && use_scn == Some(true) => OidBinding::UtcScn { base: oid },
        _ => OidBinding::Instance(oid),
    };
    (binding, matched.map(ObjectMatch::object))
}

fn plan_address(oid: SnmpOid, address: Address, use_scn: Option<bool>) -> OidBinding {
    match address {
        Address::Scalar { .. } => OidBinding::Instance(oid.child(0)),
        Address::Fixed { index, .. } => OidBinding::Instance(oid.child(index)),
        Address::WithScn { .. } if use_scn == Some(false) => OidBinding::Instance(oid),
        Address::WithScn { .. } => OidBinding::UtcScn { base: oid },
    }
}

pub(super) fn resolve_object(
    object: &ProfileObject,
    scn_suffix: Option<&SnmpOid>,
) -> Result<SnmpOid, SnmpError> {
    plan_address(object.base_oid(), object.address, None).bind(scn_suffix)
}

pub(super) fn scn_oid_suffix(profile: SnmpProfile, scn: &Scn) -> Result<SnmpOid, SnmpError> {
    builtin_profile(profile)
        .and_then(|profile| profile.scn)
        .ok_or_else(|| SnmpError::ScnError {
            profile: profile.to_string(),
            message: "SCN indexing is unsupported".to_string(),
        })?
        .index
        .encode(scn)
}

impl OidBinding {
    fn bind(self, suffix: Option<&SnmpOid>) -> Result<SnmpOid, SnmpError> {
        match self {
            Self::Instance(oid) => Ok(oid),
            Self::UtcScn { base } => {
                let suffix = suffix.ok_or_else(|| {
                    SnmpError::Internal("missing SCN suffix for a planned UTC OID".into())
                })?;
                Ok(base.with_suffix(suffix))
            }
        }
    }
}

impl<T> ResolutionPlan<T> {
    pub(crate) fn scn_profile(&self) -> Option<SnmpProfile> {
        self.profile.filter(|_| {
            self.items
                .iter()
                .any(|item| matches!(item.oid, OidBinding::UtcScn { .. }))
        })
    }

    fn resolve_with<R>(
        self,
        scn: Option<&Scn>,
        make_item: impl Fn(SnmpOid, T) -> R,
    ) -> Result<Vec<R>, SnmpError> {
        let suffix = self
            .scn_profile()
            .map(|profile| {
                let scn = scn.ok_or_else(|| SnmpError::ScnError {
                    profile: profile.to_string(),
                    message: "SCN is required before resolving these OIDs".to_string(),
                })?;
                scn_oid_suffix(profile, scn)
            })
            .transpose()?;

        self.items
            .into_iter()
            .map(|PlannedItem { oid, fields }| {
                let oid = oid.bind(suffix.as_ref())?;
                Ok(make_item(oid, fields))
            })
            .collect()
    }
}

impl ResolutionPlan<GetFields> {
    pub(crate) fn resolve(self, scn: Option<&Scn>) -> Result<Vec<SnmpGetItem>, SnmpError> {
        self.resolve_with(scn, |oid, GetFields { name, parser }| SnmpGetItem {
            oid,
            name,
            parser,
            use_scn: None,
        })
    }
}

impl ResolutionPlan<SetFields> {
    pub(crate) fn resolve(self, scn: Option<&Scn>) -> Result<Vec<SnmpSetItem>, SnmpError> {
        self.resolve_with(scn, |oid, SetFields { name, value }| SnmpSetItem {
            name,
            oid,
            value,
            use_scn: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snmp::business_value::BusinessValue;

    #[test]
    fn numeric_oid_stays_as_supplied_without_a_profile() {
        let oid = SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3").unwrap();
        let plan = plan_get(
            None,
            vec![SnmpGetItem {
                oid: oid.clone(),
                name: None,
                parser: None,
                use_scn: Some(true),
            }],
        );

        assert!(plan.scn_profile().is_none());
        let resolved = plan.resolve(None).unwrap();
        assert_eq!(resolved[0].oid, oid);
        assert!(resolved[0].parser.is_none());
    }

    #[test]
    fn get_plan_binds_only_definitions_that_need_a_site_identifier() {
        let profile = SnmpProfile::PotokUg405;
        let stage = profile.resolve_oid("stage").unwrap();
        let explicit = SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3.1.1.65").unwrap();
        let site_id = profile.resolve_oid("scn").unwrap();
        let unknown = SnmpOid::parse("1.3.6.1.4.1.999.1").unwrap();
        let items = [
            stage.clone(),
            explicit.clone(),
            site_id.clone(),
            unknown.clone(),
        ]
        .into_iter()
        .map(|oid| SnmpGetItem {
            oid,
            name: None,
            parser: None,
            use_scn: None,
        })
        .collect::<Vec<_>>();

        let plan = plan_get(Some(profile), items.clone());
        assert_eq!(plan.scn_profile(), Some(profile));
        assert!(matches!(plan.resolve(None), Err(SnmpError::ScnError { .. })));

        let scn = Scn::from_str("B").unwrap();
        let resolved = plan_get(Some(profile), items).resolve(Some(&scn)).unwrap();
        assert_eq!(resolved[0].oid.to_string(), format!("{stage}.1.1.66"));
        assert_eq!(resolved[1].oid, explicit);
        assert!(matches!(
            resolved[1].parser.unwrap()(&SnmpValue::OctetString(vec![1])).unwrap(),
            BusinessValue::StageUg405 { .. }
        ));
        assert_eq!(resolved[2].oid, site_id.child(0));
        assert_eq!(resolved[3].oid, unknown);
        assert!(resolved[3].parser.is_none());
    }

    #[test]
    fn explicit_set_instance_still_uses_profile_encoder_without_discovering_scn() {
        let profile = SnmpProfile::PotokUg405;
        let oid = SnmpOid::parse("1.3.6.1.4.1.13267.3.2.4.2.1.5.1.1.65").unwrap();
        let value = encode_set_value(&oid, "3", None, Some(&profile)).unwrap();
        let plan = plan_set(
            Some(profile),
            vec![SnmpSetItem {
                name: None,
                oid: oid.clone(),
                value,
                use_scn: None,
            }],
        );

        assert!(plan.scn_profile().is_none());
        let resolved = plan.resolve(None).unwrap();
        assert_eq!(resolved[0].oid, oid);
        assert!(matches!(&resolved[0].value, SnmpValue::OctetString(bytes) if bytes == &[4]));
    }
}
