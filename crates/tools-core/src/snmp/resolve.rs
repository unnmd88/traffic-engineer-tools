//! Plans OID resolution without I/O and binds the plan to a discovered SCN.

use crate::{
    scn::Scn,
    snmp::{
        ParseError, SnmpError,
        builders::encode_by_type,
        oid::SnmpOid,
        oid_metadata::{OidKind, OidMetadata},
        parsers::OidValueDisplayFn,
        profiles::{OidMatch, SnmpProfile},
        value::{SnmpValue, SnmpValueType},
    },
};

#[derive(Debug, Clone)]
pub struct SnmpGetItem {
    pub oid: SnmpOid,
    pub name: Option<String>,
    pub parser: Option<OidValueDisplayFn>,
}

#[derive(Debug, Clone)]
pub struct SnmpSetItem {
    pub name: Option<String>,
    pub oid: SnmpOid,
    pub value: SnmpValue,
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
        .and_then(|p| p.match_oid(oid))
        .and_then(|matched| matched.metadata().builder)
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
        .map(|SnmpGetItem { oid, name, parser }| {
            let (oid, metadata) = plan_oid(profile, oid);
            let name = name.or_else(|| metadata.map(|metadata| metadata.name.to_string()));
            let parser = parser.or_else(|| metadata.and_then(|metadata| metadata.display));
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
        .map(|SnmpSetItem { name, oid, value }| {
            let (oid, _) = plan_oid(profile, oid);
            PlannedItem {
                oid,
                fields: SetFields { name, value },
            }
        })
        .collect();
    ResolutionPlan { profile, items }
}

fn plan_oid(
    profile: Option<SnmpProfile>,
    oid: SnmpOid,
) -> (OidBinding, Option<&'static OidMetadata>) {
    let matched = profile.and_then(|profile| profile.match_oid(&oid));
    let kind = match &matched {
        Some(OidMatch::Definition(metadata)) => metadata.kind,
        _ => OidKind::Exact,
    };
    let binding = match kind {
        OidKind::Exact => OidBinding::Instance(oid),
        OidKind::Scalar => OidBinding::Instance(oid.child(0)),
        OidKind::ScnIndexed => OidBinding::UtcScn { base: oid },
    };
    (binding, matched.as_ref().map(OidMatch::metadata))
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
                SnmpOid::parse(&scn.to_utc_index())
                    .map_err(|error| SnmpError::ResolveOid(error.to_string()))
            })
            .transpose()?;

        self.items
            .into_iter()
            .map(|PlannedItem { oid, fields }| {
                let oid = match oid {
                    OidBinding::Instance(oid) => oid,
                    OidBinding::UtcScn { base } => {
                        let suffix = suffix.as_ref().ok_or_else(|| {
                            SnmpError::Internal("missing SCN suffix for a planned UTC OID".into())
                        })?;
                        base.with_suffix(suffix)
                    }
                };
                Ok(make_item(oid, fields))
            })
            .collect()
    }
}

impl ResolutionPlan<GetFields> {
    pub(crate) fn resolve(self, scn: Option<&Scn>) -> Result<Vec<SnmpGetItem>, SnmpError> {
        self.resolve_with(scn, |oid, GetFields { name, parser }| SnmpGetItem { oid, name, parser })
    }
}

impl ResolutionPlan<SetFields> {
    pub(crate) fn resolve(self, scn: Option<&Scn>) -> Result<Vec<SnmpSetItem>, SnmpError> {
        self.resolve_with(scn, |oid, SetFields { name, value }| SnmpSetItem { name, oid, value })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snmp::business_value::BusinessValue;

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
            }],
        );

        assert!(plan.scn_profile().is_none());
        let resolved = plan.resolve(None).unwrap();
        assert_eq!(resolved[0].oid, oid);
        assert!(matches!(&resolved[0].value, SnmpValue::OctetString(bytes) if bytes == &[4]));
    }
}
