use std::{collections::HashSet, ptr};

use super::{
    model::{Address, DeviceProfile, ScnDiscovery},
    profiles::DEVICE_PROFILES,
};
use crate::snmp::{BusinessValue, SnmpOid, SnmpValue, SnmpValueType};

#[test]
fn profiles_expose_their_configured_objects() {
    let ug405 = [
        "utcReplyGn",
        "utcType2OperationMode",
        "utcControlTO",
        "utcControlFn",
    ];
    let mut potok_ug405 = ug405.to_vec();
    potok_ug405.extend([
        "utcReplySiteID",
        "potokFirmwareVersion",
        "potokGroupStateFrom1To66",
    ]);
    let profiles = [
        ("peek", ug405.as_slice()),
        ("potok_ug405", potok_ug405.as_slice()),
        (
            "swarco",
            &[
                "swarcoUTCTrafftechPhaseStatus",
                "swarcoUTCTrafftechPhaseCommand",
                "swarcoUTCSignalGroupState",
            ],
        ),
        ("potok_s", &["swarcoUTCTrafftechPhaseStatus"]),
        ("potok_utmc", &[]),
    ];

    for (profile, expected) in profiles {
        let device = DeviceProfile::by_name(profile).unwrap();
        assert_eq!(device.name(), profile);
        let names: Vec<_> = device
            .objects
            .iter()
            .filter_map(|object| object.mib_name)
            .collect();
        assert_eq!(names, expected, "{profile}");
    }

    let signal = DeviceProfile::by_name("signal_sxtp").unwrap();
    assert!(
        signal
            .objects
            .iter()
            .all(|object| object.mib_name.is_none())
    );
    assert!(ptr::eq(signal, DeviceProfile::by_name(" SIGNAL_SXTP ").unwrap()));
    assert!(DeviceProfile::by_name("unknown").is_none());
}

#[test]
fn ug405_profiles_share_objects_and_discover_scn_differently() {
    let peek = DeviceProfile::by_name("peek").unwrap();
    let potok = DeviceProfile::by_name("potok_ug405").unwrap();
    for object in peek.objects {
        assert!(ptr::eq(*object, potok.find(object.mib_name.unwrap()).unwrap()));
    }

    assert!(matches!(
        peek.scn.unwrap().discovery,
        Some(ScnDiscovery::GetNextIndex {
            column: [1, 3, 6, 1, 4, 1, 13267, 3, 2, 5, 1, 1, 3]
        })
    ));
    let Some(ScnDiscovery::GetValue { base, index }) = potok.scn.unwrap().discovery else {
        panic!("expected a fixed GET instance for Potok SCN discovery");
    };
    let site_id = potok.find("scn").unwrap();
    assert!(matches!(
        site_id.address,
        Address::Fixed { base: object_base, index: object_index }
            if object_base == base && object_index == index
    ));
}

#[test]
fn operation_mode_can_be_read_as_a_plain_integer_and_has_a_write_encoder() {
    let peek = DeviceProfile::by_name("peek").unwrap();
    let object = peek.find("operation_mode").unwrap();
    assert!(matches!(object.syntax, SnmpValueType::Integer));
    let encode_text = object.write.as_ref().unwrap().encode_text;
    assert!(matches!(encode_text("1").unwrap(), SnmpValue::Integer(1)));
}

#[test]
fn site_id_parser_is_available_for_the_instance() {
    let profile = DeviceProfile::by_name("potok_ug405").unwrap();
    for oid in [
        "1.3.6.1.4.1.13267.3.2.5.1.1.2.0",
        ".1.3.6.1.4.1.13267.3.2.5.1.1.2.0",
    ] {
        let oid = SnmpOid::parse(oid).unwrap();
        let object = profile.find_instance(&oid).unwrap();
        let parser = object.read.unwrap().interpret.unwrap();
        let value = parser(&SnmpValue::OctetString(b"CO101".to_vec())).unwrap();
        assert!(matches!(value, BusinessValue::SiteId { bytes } if bytes == b"CO101"));
    }
}

#[test]
fn scalar_metadata_does_not_match_other_instances_or_indexed_oids() {
    let profile = DeviceProfile::by_name("potok_ug405").unwrap();
    for oid in [
        "1.3.6.1.4.1.13267.3.2.5.1.1.2",
        "1.3.6.1.4.1.13267.3.2.5.1.1.2.1",
        "1.3.6.1.4.1.13267.3.2.5.1.1.2.0.0",
        "1.3.6.1.4.1.13267.3.2.5.1.1.3.0",
    ] {
        let oid = SnmpOid::parse(oid).unwrap();
        assert!(profile.find_instance(&oid).is_none());
    }
}

#[test]
fn aliases_are_unique_and_resolvable_within_profile() {
    for profile in DEVICE_PROFILES {
        let mut seen: HashSet<String> = HashSet::new();
        for object in profile.objects {
            for alias in object.aliases {
                let key = alias.trim().to_lowercase();
                assert!(seen.insert(key), "duplicate alias '{alias}' in profile {profile:?}");
                assert!(
                    matches!(profile.resolve_oid(alias), Ok(oid) if Some(&oid) == object.base_oid().as_ref()),
                    "alias '{alias}' does not resolve to {:?} in profile {profile:?}",
                    object.mib_name,
                );
            }
        }
    }
}
