use std::net::{Ipv6Addr, SocketAddrV6};

use super::{
    get::{ItemSpec, SnmpGetRequest, UtcIndexSpec},
    plan::{plan_get_items, plan_profile_oid},
    set::{SnmpOidInput, SnmpSetItem, SnmpSetRequest, SnmpSetValue},
    target::{SnmpTargetInput, parse_target},
};
use crate::snmp::{
    DeviceProfile, SnmpError, SnmpInputError, SnmpOid, SnmpValue, SnmpValueType, encode_set_value,
    get,
};

fn profiled() -> SnmpTargetInput {
    raw_target(Some("potok_ug405"))
}

fn raw_target(profile: Option<&str>) -> SnmpTargetInput {
    SnmpTargetInput {
        profile: profile.map(str::to_owned),
        ..SnmpTargetInput::new("127.0.0.1")
    }
}

fn utc_item(oid: impl Into<String>) -> ItemSpec {
    ItemSpec {
        utc_index: Some(UtcIndexSpec::default()),
        ..ItemSpec::new(oid)
    }
}

fn raw_set(oid: &str, value: &str, value_type: Option<&str>) -> SnmpSetItem {
    match value_type {
        Some(syntax) => SnmpSetItem::typed_text(oid, syntax, value),
        None => SnmpSetItem::profile_text(oid, value),
    }
}

fn set_from_raw(
    target: SnmpTargetInput,
    oids: Vec<SnmpSetItem>,
) -> Result<SnmpSetRequest, SnmpInputError> {
    SnmpSetRequest::try_new(target, "write", oids)
}

#[test]
fn specs_keep_scoped_addresses_and_allow_empty_items() {
    let address: std::net::SocketAddr =
        SocketAddrV6::new(Ipv6Addr::LOCALHOST, 1161, 0, 3).into();
    let get = SnmpGetRequest::new(address, "read", std::iter::empty::<&str>());
    let set = SnmpSetRequest::try_new(address, "write", []).unwrap();
    assert_eq!(parse_target(&get.target).unwrap(), address);
    assert_eq!(set.target().address(), address);
}

#[test]
fn set_requires_scn_source_at_the_indexed_item() {
    assert!(matches!(
        set_from_raw(raw_target(Some("potok_ug405")), vec![raw_set("set_stage", "3", None)]),
        Err(SnmpInputError::Oid {
            pos: Some(0), oid, reason,
        }) if oid == "set_stage" && reason.contains("requires a known SCN")
    ));
}

#[test]
fn profile_addressing_indexes_known_bases_and_preserves_instances() {
    let profile = DeviceProfile::by_name("potok_ug405");
    let scalar = "1.3.6.1.4.1.13267.3.2.4.1";
    let instance = "1.3.6.1.4.1.13267.3.2.4.1.0";
    let indexed = "1.3.6.1.4.1.13267.3.2.5.1.1.3";
    let unknown = "1.3.6.1.4.1.32473.42";
    let items = [scalar, instance, indexed, unknown]
        .into_iter()
        .enumerate()
        .map(|(position, oid)| {
            SnmpOidInput::Profile(oid.into())
                .into_item_spec(profile, position)
                .unwrap()
        });
    let plan = plan_get_items(items, profile.map(DeviceProfile::name), None).unwrap();
    assert!(plan.needs_scn());
    let addresses: Vec<_> = plan
        .items()
        .iter()
        .map(|item| item.instance_oid().map(ToString::to_string))
        .collect();
    assert_eq!(
        addresses,
        [
            Some(instance.into()),
            Some(instance.into()),
            None,
            Some(unknown.into())
        ]
    );
}

#[tokio::test]
async fn discovery_requires_profile_support_only_for_indexed_oids() {
    let base = "1.3.6.1.4.1.32473.42";
    let mut request = SnmpGetRequest::new("127.0.0.1", "read", [utc_item(base)]);
    request.scn = Some("CO1".into());
    assert!(!request.plan().unwrap().1.needs_scn());

    request.scn = None;
    request.profile = Some("swarco".into());
    assert!(request.plan().unwrap().1.needs_scn());
    assert!(matches!(
        get(request.clone()).await,
        Err(SnmpError::Input(SnmpInputError::Oid {
            pos: Some(0), oid, reason,
        })) if oid == base && reason.contains("SCN discovery is unavailable")
    ));
    request.items = vec![ItemSpec::new(base)];
    assert!(!request.plan().unwrap().1.needs_scn());
}

#[test]
fn invalid_explicit_scn_binding_reports_the_item_during_planning() {
    let base = SnmpOid::parse("1.3.6.1.4.1.32473.42").unwrap();
    let size = async_snmp::oid::MAX_OID_LEN - base.inner().len() - 2;
    let item = utc_item(base.to_string());
    assert!(plan_get_items([item.clone()], None, Some(&"A".repeat(size))).is_ok());
    assert!(matches!(
        plan_get_items([item], None, Some(&"A".repeat(size + 1))),
        Err(SnmpInputError::Oid {
            pos: Some(0), oid, ..
        }) if oid == base.to_string()
    ));
}

#[test]
fn scn_addressing_rejects_conflicting_catalog_addresses() {
    let profile = DeviceProfile::by_name("potok_ug405").unwrap();
    for invalid in [
        profile.resolve_oid("operation_mode").unwrap(),
        profile.resolve_oid("scn").unwrap(),
        SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3.1.1.65").unwrap(),
    ] {
        let item = utc_item(invalid.to_string());
        assert!(matches!(
            plan_get_items([item], Some(profile.name()), Some("CO1")),
            Err(SnmpInputError::Oid {
                pos: Some(0),
                reason,
                ..
            }) if reason.contains("base OID that accepts an SCN index")
        ));
    }
}

#[test]
fn malformed_numeric_oids_report_their_position() {
    let too_long = format!("1.3{}", ".0".repeat(async_snmp::oid::MAX_OID_LEN - 1));
    for target in [raw_target(None), raw_target(Some("potok_ug405"))] {
        for oid in ["", ".", "1", "3.0", "1.40", "1.3..6", &too_long] {
            let get =
                plan_get_items(["1.3.6.1.2.1.1.1.0", oid], target.profile.as_deref(), None);
            let set = set_from_raw(
                target.clone(),
                vec![
                    raw_set("1.3.6.1.2.1.1.4.0", "42", Some("integer")),
                    raw_set(oid, "42", Some("integer")),
                ],
            );
            for error in [get.unwrap_err(), set.unwrap_err()] {
                assert!(matches!(error, SnmpInputError::Oid {
                        pos: Some(1), oid: input, ..
                    } if input == oid));
            }
        }
    }
    let get = SnmpOidInput::with_scn("stage")
        .into_item_spec(DeviceProfile::by_name("potok_ug405"), 0);
    assert!(matches!(get, Err(SnmpInputError::Oid { pos: Some(0), .. })));
}

#[test]
fn named_addressing_requires_a_known_name_in_the_selected_profile() {
    for (profile, key, expected_reason) in [
        (None, "stage", "a profile is required for catalog addressing"),
        (Some("potok_ug405"), " unknown_alias ", "unknown profile object or alias"),
    ] {
        let target = raw_target(profile);
        let get = plan_get_items([key], profile, None);
        let set = set_from_raw(target, vec![raw_set(key, "42", Some("integer"))]);
        for error in [get.unwrap_err(), set.unwrap_err()] {
            assert!(matches!(error, SnmpInputError::Oid {
                pos: Some(0), oid, reason,
            } if oid == key && reason == expected_reason));
        }
    }
}

#[test]
fn raw_request_rejects_conflicting_scn_sources_and_invalid_target_fields() {
    let target = SnmpTargetInput {
        scn: Some("CO1".into()),
        discover_scn: true,
        ..raw_target(Some("potok_ug405"))
    };
    assert!(matches!(
        set_from_raw(target, vec![]),
        Err(SnmpInputError::Target { field, value: None, reason })
            if field == "scn" && reason.contains("scn or discover_scn")
    ));
    assert!(matches!(
        SnmpGetRequest::new("invalid", "read", std::iter::empty::<&str>()).plan(),
        Err(SnmpInputError::Target { field, .. }) if field == "host"
    ));
    let mut request = SnmpGetRequest::new("127.0.0.1", "read", std::iter::empty::<&str>());
    request.profile = Some("unknown".into());
    assert!(matches!(
        request.plan(),
        Err(SnmpInputError::Target { field, .. }) if field == "profile"
    ));
}

#[test]
fn validates_set_text_ports_and_get_default_port() {
    for port in ["", "snmp", "-1", "0", "65536"] {
        let target = SnmpTargetInput::new("127.0.0.1").with_port(port);
        assert!(matches!(
            set_from_raw(target, vec![]),
            Err(SnmpInputError::Target { field, value: Some(input), .. })
                if field == "port" && input == port
        ));
    }

    assert_eq!(parse_target(&"127.0.0.1".into()).unwrap().port(), 161);
    assert_eq!(
        set_from_raw(SnmpTargetInput::new("::1").with_port("65535"), vec![])
            .unwrap()
            .target()
            .address()
            .port(),
        65535
    );
}

#[test]
fn text_set_encodes_explicit_types_and_reports_unsupported_values() {
    let oid = "1.3.6.1.2.1.1.4.0";
    let set =
        set_from_raw(raw_target(None), vec![raw_set(oid, "01", Some("octet_string"))]).unwrap();
    assert!(matches!(
        &set.sets().next().unwrap().value,
        SnmpSetValue::Explicit(SnmpValue::OctetString(bytes)) if bytes == &[1]
    ));

    let error = set_from_raw(raw_target(None), vec![raw_set(oid, "6", Some("time_ticks"))])
        .unwrap_err();
    assert!(matches!(
        error,
        SnmpInputError::SetValue {
            pos: Some(0),
            reason,
            ..
        } if reason.contains("unsupported SNMP type for SET: TimeTicks")
    ));

    let error = set_from_raw(raw_target(None), vec![raw_set(oid, "3", None)]).unwrap_err();
    assert!(matches!(
        error,
        SnmpInputError::SetValue {
            pos: Some(0),
            oid: Some(input),
            reason,
        } if input == oid && reason.contains("no profile encoder")
    ));
}

#[test]
fn profile_set_value_requires_an_instance_oid() {
    let base = "1.3.6.1.4.1.13267.3.2.4.1";
    let oid = SnmpOid::parse(base).unwrap();
    let profile_value = SnmpSetItem::profile_text(base, "3");
    assert!(matches!(
        SnmpSetRequest::try_new(profiled(), "write", [profile_value]),
        Err(SnmpInputError::SetValue {
            pos: Some(0), oid: Some(oid), reason,
        }) if oid == base && reason.contains("no profile encoder")
    ));
    let profile = DeviceProfile::by_name("potok_ug405").unwrap();
    assert!(encode_set_value(&oid, "3", None, Some(profile)).is_err());
    assert!(
        set_from_raw(
            raw_target(Some("potok_ug405")),
            vec![raw_set(base, "3", Some("integer"))],
        )
        .is_ok()
    );
}

#[test]
fn typed_set_reports_unsupported_values_with_their_position() {
    let oid = "1.3.6.1.4.1.32473.42";
    for value in [
        SnmpValue::TimeTicks(6),
        SnmpValue::Opaque(vec![1]),
        SnmpValue::NoSuchObject,
        SnmpValue::NoSuchInstance,
        SnmpValue::EndOfMibView,
        SnmpValue::Other("unsupported".into()),
        SnmpValue::Unknown {
            tag: 255,
            data: vec![1],
        },
    ] {
        let value_type = SnmpValueType::from(&value);
        assert!(matches!(
            SnmpSetRequest::try_new("127.0.0.1", "write", [
                SnmpSetItem::new(oid, SnmpValue::Integer(1)),
                SnmpSetItem::new(oid, value),
            ]),
            Err(SnmpInputError::SetValue {
                pos: Some(1), oid: Some(input),
                reason,
            }) if input == oid && reason == format!("unsupported SNMP type for SET: {value_type}")
        ));
    }
}

#[test]
fn validates_an_oid_supplied_as_a_typed_set_value() {
    let invalid = SnmpOid::new(async_snmp::Oid::new([1]));
    let result = SnmpSetRequest::try_new(
        "127.0.0.1",
        "write",
        [SnmpSetItem::new(
            "1.3.6.1.4.1.32473.42",
            SnmpValue::Oid(invalid),
        )],
    );
    assert!(matches!(
        result,
        Err(SnmpInputError::SetValue {
            pos: Some(0),
            reason,
            ..
        }) if reason.contains("must have at least two arcs")
    ));
}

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
