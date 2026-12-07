//! Plans OID resolution without I/O and binds the plan to a discovered SCN.

use serde::{Deserialize, Serialize};

use crate::{
    scn::Scn,
    snmp::{
        ParseError, SnmpError,
        builders::encode_by_type,
        oid::SnmpOid,
        parsers::OidValueDisplayFn,
        profiles::SnmpProfile,
        registry::device_profiles::{Address, ProfileObject, builtin_profile},
        value::{SnmpValue, SnmpValueType},
    },
};

/// How preparation turns a requested OID into the address sent to the agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OidAddressing {
    /// Applies the selected profile's index rule to a known base OID.
    /// Explicit instances and OIDs outside the profile keep their address.
    #[default]
    Profile,
    /// Sends the supplied numeric OID unchanged and uses any matching profile metadata.
    Exact,
    /// Appends the SCN index to a base OID using the selected profile's encoding.
    /// Requires a profile that supports SCN indexing. For known OIDs, only
    /// SCN-indexed bases are accepted. For unknown OIDs, the caller supplies the base.
    WithScn,
}

impl OidAddressing {
    pub(crate) const fn is_profile(&self) -> bool {
        matches!(self, Self::Profile)
    }
}

#[derive(Debug, Clone)]
pub struct SnmpGetItem {
    pub oid: SnmpOid,
    pub name: Option<String>,
    pub parser: Option<OidValueDisplayFn>,
    /// How to resolve the requested OID.
    pub addressing: OidAddressing,
}

#[derive(Debug, Clone)]
pub struct SnmpSetItem {
    pub name: Option<String>,
    pub oid: SnmpOid,
    pub value: SnmpValue,
    /// How to resolve the requested OID.
    pub addressing: OidAddressing,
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
        .and_then(|profile| {
            profile
                .find_base(oid)
                .or_else(|| profile.find_instance(oid))
        })
        .and_then(|object| object.write.as_ref())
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
) -> Result<ResolutionPlan<GetFields>, SnmpError> {
    let items = items
        .into_iter()
        .map(|item| {
            let (oid, object) = plan_oid(profile, item.oid, item.addressing)?;
            let name = item
                .name
                .or_else(|| object.and_then(|object| object.mib_name).map(str::to_owned));
            let parser = item
                .parser
                .or_else(|| object.and_then(|object| object.read?.interpret));
            Ok(PlannedItem {
                oid,
                fields: GetFields { name, parser },
            })
        })
        .collect::<Result<_, SnmpError>>()?;
    Ok(ResolutionPlan { profile, items })
}

pub(crate) fn plan_set(
    profile: Option<SnmpProfile>,
    items: Vec<SnmpSetItem>,
) -> Result<ResolutionPlan<SetFields>, SnmpError> {
    let items = items
        .into_iter()
        .map(|item| {
            let (oid, _) = plan_oid(profile, item.oid, item.addressing)?;
            Ok(PlannedItem {
                oid,
                fields: SetFields {
                    name: item.name,
                    value: item.value,
                },
            })
        })
        .collect::<Result<_, SnmpError>>()?;
    Ok(ResolutionPlan { profile, items })
}

/// Validates the input OID, plans its address, and returns the matching object, if any.
fn plan_oid(
    profile: Option<SnmpProfile>,
    oid: SnmpOid,
    addressing: OidAddressing,
) -> Result<(OidBinding, Option<&'static ProfileObject>), SnmpError> {
    oid.validate()?;
    let device = profile.and_then(builtin_profile);
    let base = device.and_then(|device| device.find_base(&oid));
    let instance = device.and_then(|device| device.find_instance(&oid));
    let binding = match (addressing, base, instance) {
        (OidAddressing::Profile, Some(object), _) => plan_address(oid, object.address),
        (OidAddressing::Profile | OidAddressing::Exact, _, _) => OidBinding::Instance(oid),
        (
            OidAddressing::WithScn,
            None
            | Some(ProfileObject {
                address: Address::WithScn { .. },
                ..
            }),
            None,
        ) => {
            if device.and_then(|device| device.scn).is_none() {
                return Err(SnmpError::ResolveOid(format!(
                    "with_scn for OID {oid} requires a profile that supports SCN indexing"
                )));
            }
            OidBinding::UtcScn { base: oid }
        }
        (OidAddressing::WithScn, _, _) => {
            return Err(SnmpError::ResolveOid(format!(
                "with_scn requires a base OID with an SCN index, got {oid}"
            )));
        }
    };
    Ok((binding, base.or(instance)))
}

fn plan_address(oid: SnmpOid, address: Address) -> OidBinding {
    match address {
        Address::Scalar { .. } => OidBinding::Instance(oid.child(0)),
        Address::Fixed { index, .. } => OidBinding::Instance(oid.child(index)),
        Address::WithScn { .. } => OidBinding::UtcScn { base: oid },
        Address::SingleArc { .. } => OidBinding::Instance(oid),
    }
}

pub(super) fn resolve_object(
    object: &ProfileObject,
    scn_suffix: Option<&SnmpOid>,
) -> Result<SnmpOid, SnmpError> {
    let base = object
        .base_oid()
        .ok_or_else(|| SnmpError::ResolveOid("object requires an explicit instance OID".into()))?;
    plan_address(base, object.address).bind(scn_suffix)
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
        let oid = match self {
            Self::Instance(oid) => oid,
            Self::UtcScn { base } => {
                let suffix = suffix.ok_or_else(|| {
                    SnmpError::Internal("missing SCN suffix for a planned UTC OID".into())
                })?;
                base.with_suffix(suffix)
            }
        };
        oid.validate()?;
        Ok(oid)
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
            addressing: OidAddressing::Exact,
        })
    }
}

impl ResolutionPlan<SetFields> {
    pub(crate) fn resolve(self, scn: Option<&Scn>) -> Result<Vec<SnmpSetItem>, SnmpError> {
        self.resolve_with(scn, |oid, SetFields { name, value }| SnmpSetItem {
            name,
            oid,
            value,
            addressing: OidAddressing::Exact,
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
                addressing: OidAddressing::default(),
            }],
        )
        .unwrap();

        assert!(plan.scn_profile().is_none());
        let resolved = plan.resolve(None).unwrap();
        assert_eq!(resolved[0].oid, oid);
        assert!(resolved[0].parser.is_none());
    }

    #[test]
    fn with_scn_rejects_missing_support_and_conflicting_addresses() {
        use SnmpProfile::{PotokUg405, Swarco};

        let stage = PotokUg405.resolve_oid("stage").unwrap();
        let unknown = SnmpOid::parse("1.3.6.1.4.1.32473.42").unwrap();
        let scalar = PotokUg405.resolve_oid("operation_mode").unwrap();
        let fixed = PotokUg405.resolve_oid("scn").unwrap();
        let stage_instance = SnmpOid::parse(&format!("{stage}.1.1.65")).unwrap();

        for (profile, oid, message) in [
            (None, unknown.clone(), "requires a profile"),
            (Some(Swarco), unknown, "requires a profile"),
            (Some(PotokUg405), scalar.clone(), "requires a base OID"),
            (Some(PotokUg405), scalar.child(0), "requires a base OID"),
            (Some(PotokUg405), fixed, "requires a base OID"),
            (Some(PotokUg405), stage_instance, "requires a base OID"),
        ] {
            let result = plan_oid(profile, oid.clone(), OidAddressing::WithScn);
            assert!(matches!(
                result,
                Err(SnmpError::ResolveOid(error)) if error.contains(message) && error.contains(&oid.to_string())
            ));
        }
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
            addressing: Default::default(),
        })
        .collect::<Vec<_>>();

        let plan = plan_get(Some(profile), items.clone()).unwrap();
        assert_eq!(plan.scn_profile(), Some(profile));
        assert!(matches!(plan.resolve(None), Err(SnmpError::ScnError { .. })));

        let scn = Scn::from_str("B").unwrap();
        let resolved = plan_get(Some(profile), items)
            .unwrap()
            .resolve(Some(&scn))
            .unwrap();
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
                addressing: Default::default(),
            }],
        )
        .unwrap();

        assert!(plan.scn_profile().is_none());
        let resolved = plan.resolve(None).unwrap();
        assert_eq!(resolved[0].oid, oid);
        assert!(matches!(&resolved[0].value, SnmpValue::OctetString(bytes) if bytes == &[4]));
    }

    #[test]
    fn rejects_an_invalid_typed_base_before_requesting_the_scn() {
        let plan = plan_get(
            Some(SnmpProfile::PotokUg405),
            vec![SnmpGetItem {
                oid: SnmpOid::new(async_snmp::Oid::from_slice(&[1])),
                name: None,
                parser: None,
                addressing: OidAddressing::WithScn,
            }],
        );

        assert!(matches!(plan, Err(SnmpError::InvalidOid(oid)) if oid == "1"));
    }

    #[test]
    fn validates_the_complete_oid_after_binding_the_scn() {
        let profile = SnmpProfile::PotokUg405;
        let base = profile.resolve_oid("stage").unwrap();
        let plan = || {
            plan_get(
                Some(profile),
                vec![SnmpGetItem {
                    oid: base.clone(),
                    name: None,
                    parser: None,
                    addressing: Default::default(),
                }],
            )
            .unwrap()
        };
        let max_oid_len = async_snmp::oid::MAX_OID_LEN;
        let max_scn_len = max_oid_len - base.inner().len() - 2;

        let scn = Scn::from_str(&"A".repeat(max_scn_len)).unwrap();
        let resolved = plan().resolve(Some(&scn)).unwrap();
        assert_eq!(resolved[0].oid.inner().len(), max_oid_len);

        let scn = Scn::from_str(&"A".repeat(max_scn_len + 1)).unwrap();
        let error = plan().resolve(Some(&scn)).unwrap_err();
        assert!(matches!(error, SnmpError::InvalidOid(oid) if oid.starts_with(&base.to_string())));
    }
}
