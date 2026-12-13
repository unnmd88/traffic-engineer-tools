use std::net::{Ipv6Addr, SocketAddrV6};

use super::{
    PlannedOperation, ScenarioPlan, SnmpSetValue, plan_get_items,
    specifications::{GetItemSpec, ScenarioSpec, SetItemSpec},
};
use crate::snmp::{
    DeviceProfile, ScenarioError, SnmpInputError, SnmpOid, SnmpValue, SnmpValueType, TargetSpec,
    UtcIndexSpec, addressing::plan_profile_oid, encode_set_value, parse_target, run,
};

fn utc_item(oid: impl Into<String>) -> GetItemSpec {
    GetItemSpec {
        utc_index: Some(UtcIndexSpec::default()),
        ..GetItemSpec::new(oid)
    }
}

fn raw_set(oid: &str, value: &str, value_type: Option<&str>) -> SetItemSpec {
    match value_type {
        Some(syntax) => SetItemSpec::typed_text(oid, syntax, value),
        None => SetItemSpec::profile_text(oid, value),
    }
}

fn set_from_raw(
    profile: Option<&str>,
    oids: impl IntoIterator<Item = SetItemSpec>,
) -> Result<ScenarioPlan, SnmpInputError> {
    let mut spec = ScenarioSpec::set("127.0.0.1", "write", oids);
    spec.target.profile = profile.map(str::to_owned);
    match spec.plan() {
        Ok(plan) => Ok(plan),
        Err(ScenarioError::Input(error)) => Err(error),
        Err(error) => panic!("unexpected error: {error}"),
    }
}

#[test]
fn specs_keep_scoped_addresses() {
    let address: std::net::SocketAddr = SocketAddrV6::new(Ipv6Addr::LOCALHOST, 1161, 0, 3).into();
    let get = ScenarioSpec::get(address, "read", ["1.3.6.1.2.1.1.1.0"])
        .plan()
        .unwrap();
    let item = SetItemSpec::new("1.3.6.1.2.1.1.5.0", SnmpValue::OctetString(b"test".to_vec()));
    let set = ScenarioSpec::set(address, "write", [item]).plan().unwrap();
    for plan in [get, set] {
        assert!(matches!(plan.target(), crate::snmp::Target::Socket(actual) if *actual == address));
    }
}

#[test]
fn set_reports_missing_discovery_support_at_the_indexed_item() {
    let oid = "1.3.6.1.4.1.32473.42";
    let item = SetItemSpec {
        utc_index: Some(UtcIndexSpec::default()),
        ..SetItemSpec::new(oid, SnmpValue::Integer(3))
    };
    assert!(matches!(
        set_from_raw(None, [item]).unwrap().validate_discovery(),
        Err(SnmpInputError::Oid {
            pos: Some(0), oid: input, reason,
        }) if input == oid && reason.contains("requires a known SCN")
    ));
}

#[tokio::test]
async fn discovery_requires_profile_support_only_for_indexed_oids() {
    let base = "1.3.6.1.4.1.32473.42";
    let mut request = ScenarioSpec::get("127.0.0.1", "read", [utc_item(base)]);
    request.target.scn = Some("CO1".into());
    assert!(request.clone().plan().is_ok());

    request.target.scn = None;
    request.target.profile = Some("swarco".into());
    let plan = request.clone().plan().unwrap();
    let error = plan.validate_discovery().unwrap_err();
    assert!(matches!(
        &error,
        SnmpInputError::Oid {
            pos: Some(0), oid, reason,
        } if oid == base && reason.contains("SCN discovery is unavailable")
    ));
    assert!(
        matches!(run(request, Default::default()).await, Err(ScenarioError::Input(actual)) if actual == error)
    );
    let mut request = ScenarioSpec::get("127.0.0.1", "read", [base]);
    request.target.profile = Some("swarco".into());
    assert!(request.plan().is_ok());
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
    for profile in [None, Some("potok_ug405")] {
        for oid in ["", ".", "1", "3.0", "1.40", "1.3..6", &too_long] {
            let get = plan_get_items(["1.3.6.1.2.1.1.1.0", oid], profile, None);
            let set = set_from_raw(
                profile,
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
}

#[test]
fn named_addressing_requires_a_known_name_in_the_selected_profile() {
    for (profile, key, expected_reason) in [
        (None, "stage", "a profile is required for catalog addressing"),
        (Some("potok_ug405"), " unknown_alias ", "unknown profile object or alias"),
    ] {
        let get = plan_get_items([key], profile, None);
        let set = set_from_raw(profile, [raw_set(key, "42", Some("integer"))]);
        for error in [get.unwrap_err(), set.unwrap_err()] {
            assert!(matches!(error, SnmpInputError::Oid {
                pos: Some(0), oid, reason,
            } if oid == key && reason == expected_reason));
        }
    }
}

#[test]
fn validates_raw_phase_target_fields_and_scenario_profiles() {
    let target = TargetSpec {
        profile: Some("potok_ug405".into()),
        scn: Some(String::new()),
        ..TargetSpec::new("127.0.0.1")
    };
    assert!(matches!(
        crate::snmp::SnmpPhaseControlSpec::try_new(target, "write".into()),
        Err(crate::snmp::PhaseControlError::InvalidSpec(SnmpInputError::Target { field, .. }))
            if field == "scn"
    ));
    let mut request = ScenarioSpec::get("127.0.0.1", "read", ["1.3.6.1.2.1.1.1.0"]);
    request.target.profile = Some("unknown".into());
    assert!(matches!(
        request.plan(),
        Err(ScenarioError::Input(SnmpInputError::Target { field, .. })) if field == "profile"
    ));
}

#[test]
fn scenarios_validate_binding_counts_before_preparation() {
    let endpoint = "127.0.0.1";
    let empty_get = ScenarioSpec::get(endpoint, "read", std::iter::empty::<&str>());
    let empty_set = ScenarioSpec::set(endpoint, "write", []);
    for spec in [empty_get, empty_set] {
        assert!(matches!(spec.plan(), Err(ScenarioError::Input(SnmpInputError::EmptyRequest))));
    }

    let item = SetItemSpec::new("1.3.6.1.2.1.1.5.0", SnmpValue::OctetString(b"test".to_vec()));
    assert!(
        ScenarioSpec::set(endpoint, "write", vec![item.clone(); 10])
            .plan()
            .is_ok()
    );
    assert!(matches!(
        ScenarioSpec::set(endpoint, "write", vec![item; 11]).plan(),
        Err(ScenarioError::Input(SnmpInputError::TooManySetItems { count: 11, max: 10 }))
    ));
}

#[test]
fn validates_set_text_ports_and_get_default_port() {
    for port in ["", "snmp", "-1", "0", "65536"] {
        let address = format!("127.0.0.1:{port}");
        assert!(matches!(
            ScenarioSpec::set(address, "write", []).plan(),
            Err(ScenarioError::Input(SnmpInputError::Target { field, value: Some(input), .. }))
                if field == "port" && input == port
        ));
    }

    assert_eq!(parse_target(&"127.0.0.1".into()).unwrap().port(), 161);
    let item = SetItemSpec::new("1.3.6.1.2.1.1.5.0", SnmpValue::OctetString(b"test".to_vec()));
    let set = ScenarioSpec::set("[::1]:65535", "write", [item])
        .plan()
        .unwrap();
    assert_eq!(parse_target(set.target()).unwrap().port(), 65535);
}

#[test]
fn text_set_encodes_explicit_types_and_reports_unsupported_values() {
    let oid = "1.3.6.1.2.1.1.4.0";
    let set = set_from_raw(None, vec![raw_set(oid, "01", Some("octet_string"))]).unwrap();
    let PlannedOperation::Set(plan) = set.into_operation() else {
        panic!("expected SET plan")
    };
    assert!(matches!(
        &plan.inputs().next().unwrap().value,
        SnmpSetValue::Explicit(SnmpValue::OctetString(bytes)) if bytes == &[1]
    ));

    let error = set_from_raw(None, vec![raw_set(oid, "6", Some("time_ticks"))]).unwrap_err();
    assert!(matches!(
        error,
        SnmpInputError::SetValue {
            pos: Some(0),
            reason,
            ..
        } if reason.contains("unsupported SNMP type for SET: TimeTicks")
    ));

    let error = set_from_raw(None, vec![raw_set(oid, "3", None)]).unwrap_err();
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
    let profile_value = SetItemSpec::profile_text(base, "3");
    assert!(matches!(
        set_from_raw(Some("potok_ug405"), [profile_value]),
        Err(SnmpInputError::SetValue {
            pos: Some(0), oid: Some(oid), reason,
        }) if oid == base && reason.contains("no profile encoder")
    ));
    let profile = DeviceProfile::by_name("potok_ug405").unwrap();
    assert!(encode_set_value(&oid, "3", None, Some(profile)).is_err());
    assert!(set_from_raw(Some("potok_ug405"), vec![raw_set(base, "3", Some("integer"))],).is_ok());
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
            set_from_raw(None, [
                SetItemSpec::new(oid, SnmpValue::Integer(1)),
                SetItemSpec::new(oid, value),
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
    let result = set_from_raw(
        None,
        [SetItemSpec::new(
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
    let indexed = GetItemSpec {
        label: Some("phase".into()),
        utc_index: Some(UtcIndexSpec::default()),
        ..GetItemSpec::new(base)
    };
    let direct = plan_get_items([indexed.clone()], None, Some("CO101")).unwrap();
    let plan = plan_get_items([GetItemSpec::new(base), indexed], None, None).unwrap();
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
        ("stage", "24:00:00"),
        ("stage", "00:60:00"),
        ("stage", "23:59:60"),
        ("operation_mode", "2"),
        ("1.3.6.1.4.1.13267.3.2.5.1.1.3.2.1.65", "1"),
    ] {
        let item = GetItemSpec {
            utc_index: Some(UtcIndexSpec {
                timestamp: Some(timestamp.into()),
            }),
            ..GetItemSpec::new(oid)
        };
        assert!(matches!(
            plan_get_items([GetItemSpec::new("operation_mode"), item], profile, Some("A")),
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
