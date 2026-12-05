use std::{mem::discriminant, ptr};

use super::{
    model::{Address, OidInput, ScnDiscovery, plan_read},
    profiles::builtin_profile,
};
use crate::{
    Scn,
    snmp::{
        BusinessValue, SnmpOid, SnmpProfile, SnmpValue, SnmpValueType,
        oid_metadata::{AccessType, OidKind},
    },
    stage::Stage,
};

#[test]
fn draft_carries_the_active_profile_metadata() {
    let active_profiles = [
        (SnmpProfile::PeekUg405, 4),
        (SnmpProfile::PotokUg405, 7),
        (SnmpProfile::Swarco, 3),
        (SnmpProfile::PotokS, 1),
    ];

    for (profile, object_count) in active_profiles {
        let draft = builtin_profile(profile).unwrap();
        assert_eq!(draft.objects.len(), object_count, "{profile}");

        let metadata_profile = match profile {
            SnmpProfile::PeekUg405 => SnmpProfile::PotokUg405,
            _ => profile,
        };
        for object in draft.objects {
            let name = object.mib_name;
            let metadata = metadata_profile
                .get_metadata_by_name_or_alias(name)
                .unwrap_or_else(|| panic!("{metadata_profile} has no active metadata for {name}"));
            let (base, kind) = match object.address {
                Address::Scalar { base } | Address::Fixed { base, index: 0 } => {
                    (base, OidKind::Scalar)
                }
                Address::WithScn { base } => (base, OidKind::ScnIndexed),
                Address::Fixed { index, .. } => {
                    panic!("{profile} {name} has unexpected fixed index {index}")
                }
            };
            let oid = SnmpOid::parse(metadata.oid).unwrap();

            assert_eq!(base, oid.inner().arcs(), "{profile} {name}");
            assert_eq!(kind, metadata.kind, "{profile} {name}");
            assert_eq!(object.aliases, metadata.aliases, "{profile} {name}");
            assert_eq!(object.description, metadata.description, "{profile} {name}");
            assert_eq!(
                discriminant(&object.syntax),
                discriminant(&metadata.syntax),
                "{profile} {name}"
            );
            assert_eq!(
                object.read.is_some(),
                matches!(metadata.access, AccessType::ReadOnly | AccessType::ReadWrite),
                "{profile} {name}"
            );
            assert_eq!(
                object.read.and_then(|read| read.interpret).is_some(),
                metadata.display.is_some(),
                "{profile} {name}"
            );
            assert_eq!(object.write.is_some(), metadata.builder.is_some(), "{profile} {name}");
        }
    }

    assert!(builtin_profile(SnmpProfile::PotokUtmc).is_none());
    assert!(builtin_profile(SnmpProfile::SignalSxtp).is_none());
}

#[test]
fn one_stage_description_works_with_two_scn_discovery_methods() {
    let peek = builtin_profile(SnmpProfile::PeekUg405).unwrap();
    let potok = builtin_profile(SnmpProfile::PotokUg405).unwrap();
    for object in peek.objects {
        assert!(ptr::eq(*object, potok.find(object.mib_name).unwrap()));
    }

    let peek_stage = plan_read(OidInput::Named("stage"), Some(peek)).unwrap();
    let potok_stage = plan_read(OidInput::Named("stage"), Some(potok)).unwrap();
    let site_id = plan_read(OidInput::Named("scn"), Some(potok)).unwrap();
    let site_id_oid = site_id.instance_oid(None).unwrap();

    assert!(matches!(
        peek_stage.scn_discovery(),
        Some(ScnDiscovery::GetNextIndex {
            column: [1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 3]
        })
    ));
    let Some(ScnDiscovery::GetValue { base, index }) = potok_stage.scn_discovery() else {
        panic!("expected a fixed GET instance for Potok SCN discovery");
    };
    let (last, prefix) = site_id_oid.inner().arcs().split_last().unwrap();
    assert_eq!(base, prefix);
    assert_eq!(index, *last);
    assert_eq!(site_id_oid.to_string(), "1.3.6.1.4.1.13267.3.2.5.1.1.2.0");
    assert!(matches!(
        site_id
            .read_result(SnmpValue::OctetString(b"ABC".to_vec()))
            .unwrap()
            .interpreted,
        Some(BusinessValue::SiteId { bytes }) if bytes == b"ABC"
    ));

    let scn = Scn::from_bytes(b"ABC").unwrap();
    let expected = SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3.1.3.65.66.67").unwrap();
    assert_eq!(peek_stage.instance_oid(Some(&scn)).unwrap(), expected);
    assert_eq!(potok_stage.instance_oid(Some(&scn)).unwrap(), expected);

    let result = potok_stage
        .read_result(SnmpValue::OctetString(vec![1]))
        .unwrap();
    assert_eq!(result.raw.as_bytes(), Some(&[1][..]));
    assert!(matches!(
        result.interpreted,
        Some(BusinessValue::StageUg405 { number, .. }) if number == Stage::new(1)
    ));
}

#[test]
fn numeric_oid_can_be_used_exactly_or_with_an_explicit_scn_index() {
    let potok = builtin_profile(SnmpProfile::PotokUg405).unwrap();
    let swarco = builtin_profile(SnmpProfile::Swarco).unwrap();
    let base = SnmpOid::parse("1.3.6.1.4.1.32473.42").unwrap();
    let exact = plan_read(OidInput::Exact(base.clone()), Some(potok)).unwrap();
    assert_eq!(exact.instance_oid(None).unwrap(), base);
    assert_eq!(exact.scn_discovery(), None);

    let with_scn = || OidInput::WithScn { base: base.clone() };
    let indexed = plan_read(with_scn(), Some(potok)).unwrap();
    let scn = Scn::from_bytes(b"ABC").unwrap();
    let expected = SnmpOid::parse("1.3.6.1.4.1.32473.42.1.3.65.66.67").unwrap();
    assert_eq!(indexed.instance_oid(Some(&scn)).unwrap(), expected);
    assert!(indexed.instance_oid(None).is_err());
    assert!(plan_read(with_scn(), None).is_err());
    assert!(plan_read(with_scn(), Some(swarco)).is_err());
    assert!(
        indexed
            .read_result(SnmpValue::Integer(1))
            .unwrap()
            .interpreted
            .is_none()
    );
}

#[test]
fn operation_mode_can_be_read_as_a_plain_integer_and_has_a_write_encoder() {
    let peek = builtin_profile(SnmpProfile::PeekUg405).unwrap();
    let object = peek.find("operation_mode").unwrap();
    assert!(matches!(object.syntax, SnmpValueType::Integer));
    let encode_text = object.write.as_ref().unwrap().encode_text;
    assert!(matches!(encode_text("1").unwrap(), SnmpValue::Integer(1)));

    let plan = plan_read(OidInput::Named("operation_mode"), Some(peek)).unwrap();
    assert_eq!(plan.instance_oid(None).unwrap().to_string(), "1.3.6.1.4.1.13267.3.2.4.1.0");
    assert_eq!(plan.scn_discovery(), None);
    let result = plan.read_result(SnmpValue::Integer(1)).unwrap();
    assert!(matches!(result.raw, SnmpValue::Integer(1)));
    assert!(result.interpreted.is_none());
}
