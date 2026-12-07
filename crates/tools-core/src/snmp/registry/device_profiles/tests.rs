use std::ptr;

use super::{
    model::{Address, ScnDiscovery},
    profiles::builtin_profile,
};
use crate::snmp::{SnmpProfile, SnmpValue, SnmpValueType};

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
        (SnmpProfile::PeekUg405, ug405.as_slice()),
        (SnmpProfile::PotokUg405, potok_ug405.as_slice()),
        (
            SnmpProfile::Swarco,
            &[
                "swarcoUTCTrafftechPhaseStatus",
                "swarcoUTCTrafftechPhaseCommand",
                "swarcoUTCSignalGroupState",
            ],
        ),
        (SnmpProfile::PotokS, &["swarcoUTCTrafftechPhaseStatus"]),
    ];

    for (profile, expected) in profiles {
        let device = builtin_profile(profile).unwrap();
        let names: Vec<_> = device
            .objects
            .iter()
            .filter_map(|object| object.mib_name)
            .collect();
        assert_eq!(names, expected, "{profile}");
    }

    assert!(builtin_profile(SnmpProfile::PotokUtmc).is_none());
    let signal = builtin_profile(SnmpProfile::SignalSxtp).unwrap();
    assert!(
        signal
            .objects
            .iter()
            .all(|object| object.mib_name.is_none())
    );
}

#[test]
fn ug405_profiles_share_objects_and_discover_scn_differently() {
    let peek = builtin_profile(SnmpProfile::PeekUg405).unwrap();
    let potok = builtin_profile(SnmpProfile::PotokUg405).unwrap();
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
    let peek = builtin_profile(SnmpProfile::PeekUg405).unwrap();
    let object = peek.find("operation_mode").unwrap();
    assert!(matches!(object.syntax, SnmpValueType::Integer));
    let encode_text = object.write.as_ref().unwrap().encode_text;
    assert!(matches!(encode_text("1").unwrap(), SnmpValue::Integer(1)));
}
