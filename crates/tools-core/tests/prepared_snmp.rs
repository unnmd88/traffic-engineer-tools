use std::{net::SocketAddr, time::Duration};

use async_snmp::{Pdu, PduType, Value, message::CommunityMessage};
use tokio::{
    net::UdpSocket,
    time::{Instant, sleep, timeout},
};
use tools_core::{
    Scn,
    snmp::{
        BusinessValue, Community, GetItemSpec, Operation, PhaseControlError, PhaseCycle,
        PhaseCycleError, PhaseStep, PreparedScenario, ScenarioError, ScenarioOutcome, ScenarioSpec,
        SetItemSpec, SnmpClient, SnmpClientConfig, SnmpError, SnmpInputError, SnmpOid,
        SnmpPhaseControlSpec, SnmpValue, SnmpWriteAccess, TargetSpec, UtcIndexSpec, ValueDecoder,
        prepare_phase_control, prepare_phase_cycle, run,
    },
    stage::Stage,
};

const REPLY_STAGE: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3";
const REPLY_STAGE_CO1: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.3.67.79.49";
const SITE_ID: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.2.0";
const OPERATION_MODE_BASE: &str = "1.3.6.1.4.1.13267.3.2.4.1";
const OPERATION_MODE: &str = "1.3.6.1.4.1.13267.3.2.4.1.0";
const TAKE_OVER_CO1: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.15.1.3.67.79.49";
const FORCE_BASE: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5";
const FORCE_CO1: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49";
const SWARCO_PHASE_COMMAND: &str = "1.3.6.1.4.1.1618.3.7.2.11.1.0";

#[test]
fn get_planning_and_set_construction_validate_inputs() {
    let spec = ScenarioSpec::get("127.0.0.1", "read", ["1.3..6"]);
    assert!(matches!(
        spec.plan(),
        Err(ScenarioError::Input(SnmpInputError::Oid { pos: Some(0), oid, .. })) if oid == "1.3..6"
    ));

    let set = ScenarioSpec::set(
        "127.0.0.1",
        "write",
        [SetItemSpec::typed_text(
            OPERATION_MODE,
            "integer",
            "not a number",
        )],
    )
    .plan();
    assert!(matches!(
        set,
        Err(ScenarioError::Input(SnmpInputError::SetValue { pos: Some(0), oid: Some(oid), reason }))
            if oid == OPERATION_MODE && reason.contains("invalid i32 for Integer")
    ));
}

#[test]
fn get_scenario_validates_target_and_scn_without_network_access() {
    for (target, invalid_field) in [
        ("invalid target", "host"),
        ("300.0.0.1", "host"),
        ("127.0.0.1:0", "port"),
        ("example.invalid:65536", "port"),
    ] {
        let spec = ScenarioSpec::get(target, "read", [OPERATION_MODE]);
        assert!(matches!(
            spec.plan(),
            Err(ScenarioError::Input(SnmpInputError::Target { field, .. })) if field == invalid_field
        ));
    }

    let mut spec = ScenarioSpec::get("example.invalid:1161", "read", [OPERATION_MODE]);
    assert!(spec.clone().plan().is_ok());
    spec.target.scn = Some(String::new());
    assert!(matches!(
        spec.plan(),
        Err(ScenarioError::Input(SnmpInputError::Target { field, .. })) if field == "scn"
    ));
}

#[tokio::test]
async fn direct_client_reports_invalid_request_oids_with_item_positions() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = SnmpClient::new(SnmpClientConfig {
        target: peer.local_addr().unwrap().into(),
        community: Community::new("public"),
        timeout: Duration::from_secs(1),
        retries: 0,
        retry_delay: Duration::ZERO,
    })
    .await
    .unwrap();
    let valid = SnmpOid::parse(OPERATION_MODE).unwrap();
    let invalid = SnmpOid::new(async_snmp::Oid::new([1]));
    assert!(matches!(
        client.get(&invalid).await,
        Err(SnmpError::Input(SnmpInputError::Oid { oid, pos: None, .. })) if oid == "1"
    ));
    let get = client.get_many(&[valid.clone(), invalid.clone()]).await;
    let set = client
        .set_many(&[
            (valid, SnmpValue::Integer(1)),
            (invalid, SnmpValue::Integer(2)),
        ])
        .await;
    for error in [get.unwrap_err(), set.unwrap_err()] {
        assert!(matches!(
            error,
            SnmpError::Input(SnmpInputError::Oid { oid, pos: Some(1), .. }) if oid == "1"
        ));
    }
}

#[tokio::test]
async fn get_rejects_short_and_reordered_replies_before_decoding() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = ScenarioSpec::get(peer.local_addr().unwrap(), "read", [OPERATION_MODE, SITE_ID]);
    let mut prepared = prepare_request(spec).await.unwrap();

    for short in [true, false] {
        let (result, reply) = tokio::join!(
            prepared.execute(),
            timeout(
                Duration::from_secs(2),
                exchange(
                    &peer,
                    b"read",
                    PduType::GetRequest,
                    &[(OPERATION_MODE, Value::Null), (SITE_ID, Value::Null)],
                    |response| {
                        if short {
                            response.varbinds.pop();
                        } else {
                            response.varbinds.swap(0, 1);
                        }
                    },
                )
            ),
        );
        reply.unwrap();
        assert!(matches!(result, Err(ScenarioError::Snmp(SnmpError::InvalidResponse { .. }))));
    }
}

#[tokio::test]
async fn get_can_return_all_items_across_packets() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let oids: Vec<_> = (0..11)
        .map(|index| format!("1.3.6.1.4.1.32473.{index}"))
        .collect();
    let spec = ScenarioSpec::get(peer.local_addr().unwrap(), "read", oids.clone());
    let prepared = prepare_request(spec).await.unwrap();
    let expected: Vec<_> = oids.iter().map(|oid| (oid.as_str(), Value::Null)).collect();
    let (result, reply) = tokio::join!(
        prepared.as_get().unwrap().execute(),
        timeout(Duration::from_secs(2), async {
            for batch in expected.chunks(10) {
                exchange(&peer, b"read", PduType::GetRequest, batch, |response| {
                    for binding in &mut response.varbinds {
                        binding.value = Value::NoSuchInstance;
                    }
                })
                .await;
            }
        }),
    );
    reply.unwrap();
    let samples = result.unwrap();
    assert_eq!(
        samples
            .iter()
            .map(|sample| sample.oid.to_string())
            .collect::<Vec<_>>(),
        oids
    );
    assert!(
        samples
            .iter()
            .all(|sample| matches!(sample.raw_value, SnmpValue::NoSuchInstance))
    );
}

#[tokio::test]
async fn set_rejects_a_reply_without_the_written_binding() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = ScenarioSpec::set(
        peer.local_addr().unwrap(),
        "write",
        [SetItemSpec::new(OPERATION_MODE, SnmpValue::Integer(3))],
    );
    let mut prepared = prepare_request(spec).await.unwrap();
    let (result, reply) = tokio::join!(
        prepared.execute(),
        timeout(
            Duration::from_secs(2),
            exchange(
                &peer,
                b"write",
                PduType::SetRequest,
                &[(OPERATION_MODE, Value::Integer(3))],
                |response| response.varbinds.clear(),
            )
        ),
    );
    reply.unwrap();
    assert!(matches!(result, Err(ScenarioError::Snmp(SnmpError::InvalidResponse { .. }))));
}

fn target(peer: &UdpSocket, profile: &str) -> TargetSpec {
    TargetSpec {
        profile: Some(profile.into()),
        ..TargetSpec::new(peer.local_addr().unwrap())
    }
}

async fn prepare_request(request: ScenarioSpec) -> Result<PreparedScenario, ScenarioError> {
    request.plan()?.prepare(Default::default()).await
}

fn get_samples(outcome: ScenarioOutcome) -> Vec<tools_core::snmp::SnmpGetSample> {
    let ScenarioOutcome::Get(samples) = outcome else {
        panic!("expected GET samples");
    };
    samples
}

fn write_access() -> SnmpWriteAccess {
    SnmpWriteAccess::new("write").with_read_community("read")
}

#[tokio::test]
async fn swarco_get_uses_the_decoder_only_for_the_final_instance() {
    const BASE: &str = "1.3.6.1.4.1.1618.3.7.2.11.2";
    const INSTANCE: &str = "1.3.6.1.4.1.1618.3.7.2.11.2.0";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut request = ScenarioSpec::get(
        peer.local_addr().unwrap(),
        "",
        [
            GetItemSpec::new("stage"),
            GetItemSpec::new(INSTANCE),
            GetItemSpec::new(BASE),
            GetItemSpec {
                decoder: ValueDecoder::Raw,
                ..GetItemSpec::new(INSTANCE)
            },
        ],
    );
    request.target.profile = Some("swarco".into());
    let mut prepared = prepare_request(request).await.unwrap();
    let (samples, ()) = tokio::join!(
        prepared.execute(),
        exchange(
            &peer,
            b"",
            PduType::GetRequest,
            &[
                (INSTANCE, Value::Null),
                (INSTANCE, Value::Null),
                (BASE, Value::Null),
                (INSTANCE, Value::Null),
            ],
            |response| {
                for item in &mut response.varbinds {
                    item.value = Value::Gauge32(3);
                }
            },
        ),
    );
    let samples = get_samples(samples.unwrap());
    for sample in &samples[..2] {
        assert!(
            matches!(&sample.value, Some(BusinessValue::Stage(stage)) if *stage == Stage::new(2))
        );
    }
    for sample in &samples[2..] {
        assert!(sample.value.is_none());
        assert!(matches!(sample.raw_value, SnmpValue::Gauge32(3)));
    }
}

#[tokio::test]
async fn signal_get_decodes_anonymous_instances_and_an_oid_with_a_ring_index() {
    const VERSION: &str = "1.3.6.1.4.1.54182.7.2.1.2.0";
    const RING_PHASE: &str = "1.3.6.1.4.1.54182.6.6.2.1.3.7.2.11.2.0";
    const UNKNOWN: &str = "1.3.6.1.4.1.54182.3.7.2.11.2.0";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut spec =
        ScenarioSpec::get(peer.local_addr().unwrap(), "read", [VERSION, RING_PHASE, UNKNOWN]);
    spec.target.profile = Some("signal_sxtp".into());
    let mut prepared = prepare_request(spec).await.unwrap();
    let (samples, ()) = tokio::join!(
        prepared.execute(),
        exchange(
            &peer,
            b"read",
            PduType::GetRequest,
            &[
                (VERSION, Value::Null),
                (RING_PHASE, Value::Null),
                (UNKNOWN, Value::Null)
            ],
            |response| {
                response.varbinds[0].value = Value::OctetString(b"v2.1".as_slice().into());
                response.varbinds[1].value = Value::Integer(3);
                response.varbinds[2].value = Value::Integer(4);
            },
        ),
    );
    let samples = get_samples(samples.unwrap());
    assert!(matches!(&samples[0].value, Some(BusinessValue::Text(version)) if version == "v2.1"));
    assert!(
        matches!(&samples[1].value, Some(BusinessValue::Stage(stage)) if *stage == Stage::new(3))
    );
    assert!(samples.iter().all(|sample| sample.oid_name.is_none()));
    assert!(samples[2].value.is_none());
    assert_eq!(samples[2].raw_value.as_i32(), Some(4));
}

#[tokio::test]
async fn exact_get_preserves_known_bases_and_skips_scn_discovery() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut spec =
        ScenarioSpec::get(peer.local_addr().unwrap(), "read", [REPLY_STAGE, OPERATION_MODE_BASE]);
    spec.target.profile = Some("potok_ug405".into());

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut request = prepare_request(spec).await.unwrap();
                let samples = get_samples(request.execute().await.unwrap());
                let sample = &samples[0];
                assert_eq!(sample.oid.to_string(), REPLY_STAGE);
                assert_eq!(sample.raw_value.as_bytes(), Some(&[1][..]));
                assert!(sample.value.is_none());
                assert_eq!(samples[1].oid.to_string(), OPERATION_MODE_BASE);
                assert!(samples[1].value.is_none());
                assert_eq!(samples[1].raw_value.as_i32(), Some(3));
            },
            exchange(
                &peer,
                b"read",
                PduType::GetRequest,
                &[
                    (REPLY_STAGE, Value::Null),
                    (OPERATION_MODE_BASE, Value::Null)
                ],
                |response| {
                    response.varbinds[0].value = Value::OctetString(vec![1].into());
                    response.varbinds[1].value = Value::Integer(3);
                },
            ),
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn prepared_get_resolves_mixed_oids_with_one_scn_lookup() {
    check_prepared_get_with_scn(None).await;
}

#[tokio::test]
async fn declarative_and_manual_get_apply_per_item_timestamps_with_one_lookup_each() {
    const REPLY_STAGE_AT_MIDNIGHT: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3.2.3.67.79.49";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = peer.local_addr().unwrap();
    let mut request = ScenarioSpec::get(
        address,
        "read",
        [
            GetItemSpec::new("stage"),
            GetItemSpec {
                label: Some("midnight".into()),
                utc_index: Some(UtcIndexSpec {
                    timestamp: Some("2".into()),
                }),
                ..GetItemSpec::new(REPLY_STAGE)
            },
            GetItemSpec::new(REPLY_STAGE),
        ],
    );
    request.target.profile = Some("potok_ug405".into());
    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let direct = get_samples(run(request.clone(), Default::default()).await.unwrap());
                let manual = get_samples(
                    prepare_request(request)
                        .await
                        .unwrap()
                        .execute()
                        .await
                        .unwrap(),
                );
                for samples in [direct, manual] {
                    assert_eq!(samples[0].oid.to_string(), REPLY_STAGE_CO1);
                    assert_eq!(samples[1].oid.to_string(), REPLY_STAGE_AT_MIDNIGHT);
                    assert_eq!(samples[1].oid_name.as_deref(), Some("midnight"));
                    assert!(samples[1].decode_error.is_some());
                    assert_eq!(samples[2].oid.to_string(), REPLY_STAGE);
                }
            },
            async {
                for _ in 0..2 {
                    exchange(
                        &peer,
                        b"read",
                        PduType::GetRequest,
                        &[(SITE_ID, Value::Null)],
                        |response| {
                            response.varbinds[0].value =
                                Value::OctetString(b"CO1".as_slice().into());
                        },
                    )
                    .await;
                    exchange(
                        &peer,
                        b"read",
                        PduType::GetRequest,
                        &[
                            (REPLY_STAGE_CO1, Value::Null),
                            (REPLY_STAGE_AT_MIDNIGHT, Value::Null),
                            (REPLY_STAGE, Value::Null),
                        ],
                        |response| response.varbinds[1].value = Value::Integer(3),
                    )
                    .await;
                }
            },
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn prepared_get_binds_mixed_oids_with_supplied_scn() {
    check_prepared_get_with_scn(Some(Scn::from_str("CO1").unwrap())).await;
}

#[tokio::test]
async fn supplied_scn_builds_utc_oid_using_the_profile_without_discovery() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = ScenarioSpec {
        target: TargetSpec {
            profile: Some("potok_ug405".into()),
            ..TargetSpec::new(peer.local_addr().unwrap())
        },
        operation: Operation::Get {
            community: "read".into(),
            items: vec![GetItemSpec {
                utc_index: Some(UtcIndexSpec::default()),
                ..GetItemSpec::new(REPLY_STAGE)
            }],
        },
    };
    let plan = spec.plan().unwrap();
    assert!(plan.can_discover_scn());
    assert_eq!(
        plan.oids().next().unwrap().pending_scn(),
        Some((&SnmpOid::parse(REPLY_STAGE).unwrap(), 1))
    );
    let plan = plan.with_scn(&"CO1".parse().unwrap()).unwrap();
    assert!(!plan.needs_scn());
    assert_eq!(
        plan.oids().next().unwrap().instance_oid(),
        Some(&SnmpOid::parse(REPLY_STAGE_CO1).unwrap())
    );

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut prepared = plan.prepare(Default::default()).await.unwrap();
                for _ in 0..2 {
                    let ScenarioOutcome::Get(samples) = prepared.execute().await.unwrap() else {
                        panic!("expected GET samples");
                    };
                    assert_eq!(samples[0].oid.to_string(), REPLY_STAGE_CO1);
                    assert_eq!(samples[0].raw_value.as_i32(), Some(1));
                }
            },
            async {
                for _ in 0..2 {
                    exchange(
                        &peer,
                        b"read",
                        PduType::GetRequest,
                        &[(REPLY_STAGE_CO1, Value::Null)],
                        |response| response.varbinds[0].value = Value::Integer(1),
                    )
                    .await;
                }
            }
        );
    })
    .await
    .unwrap();
}

async fn check_prepared_get_with_scn(scn: Option<Scn>) {
    const UNKNOWN_BASE: &str = "1.3.6.1.4.1.32473.42";
    const UNKNOWN_CO1: &str = "1.3.6.1.4.1.32473.42.1.3.67.79.49";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let needs_discovery = scn.is_none();
    let mut request = ScenarioSpec::get(
        peer.local_addr().unwrap(),
        "read",
        [
            "stage".into(),
            GetItemSpec {
                utc_index: Some(UtcIndexSpec::default()),
                ..GetItemSpec::new(UNKNOWN_BASE)
            },
            REPLY_STAGE_CO1.into(),
            "operation-mode".into(),
            UNKNOWN_BASE.into(),
            REPLY_STAGE.into(),
        ],
    );
    request.target.scn = scn.map(|scn| scn.to_string());
    request.target.profile = Some("potok_ug405".into());
    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut request = prepare_request(request).await.unwrap();
                assert_eq!(request.peer_addr(), peer.local_addr().unwrap());
                assert_eq!(request.scn().unwrap().to_string(), "CO1");
                assert_eq!(
                    request
                        .oids()
                        .map(|oid| oid.to_string())
                        .collect::<Vec<_>>(),
                    [
                        REPLY_STAGE_CO1,
                        UNKNOWN_CO1,
                        REPLY_STAGE_CO1,
                        OPERATION_MODE,
                        UNKNOWN_BASE,
                        REPLY_STAGE
                    ],
                );
                let samples = get_samples(request.execute().await.unwrap());
                assert_eq!(samples[0].oid.to_string(), REPLY_STAGE_CO1);
                assert_eq!(samples[1].oid.to_string(), UNKNOWN_CO1);
                assert!(samples[1].value.is_none());
                assert!(matches!(&samples[2].raw_value, SnmpValue::Integer(3)));
                assert!(samples[2].value.is_none());
                assert!(samples[2].decode_error.is_some());
                assert!(samples[1].decode_error.is_none());
                assert_eq!(samples[3].oid.to_string(), OPERATION_MODE);
                assert_eq!(samples[4].oid.to_string(), UNKNOWN_BASE);
                assert_eq!(samples[5].oid.to_string(), REPLY_STAGE);
                assert!(samples[5].value.is_none());
                let next_samples = get_samples(request.execute().await.unwrap());
                assert_eq!(
                    next_samples
                        .iter()
                        .map(|sample| &sample.oid)
                        .collect::<Vec<_>>(),
                    samples.iter().map(|sample| &sample.oid).collect::<Vec<_>>(),
                );
            },
            async {
                if needs_discovery {
                    exchange(
                        &peer,
                        b"read",
                        PduType::GetRequest,
                        &[(SITE_ID, Value::Null)],
                        |response| {
                            response.varbinds[0].value =
                                Value::OctetString(b"CO1".as_slice().into())
                        },
                    )
                    .await;
                }
                for _ in 0..2 {
                    exchange(
                        &peer,
                        b"read",
                        PduType::GetRequest,
                        &[
                            (REPLY_STAGE_CO1, Value::Null),
                            (UNKNOWN_CO1, Value::Null),
                            (REPLY_STAGE_CO1, Value::Null),
                            (OPERATION_MODE, Value::Null),
                            (UNKNOWN_BASE, Value::Null),
                            (REPLY_STAGE, Value::Null),
                        ],
                        |response| {
                            response.varbinds[0].value = Value::OctetString(vec![1].into());
                            for item in &mut response.varbinds[1..] {
                                item.value = Value::Integer(3);
                            }
                        },
                    )
                    .await;
                }
            },
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn prepared_set_skips_discovery_but_uses_the_profile_encoder() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut request = ScenarioSpec::set(
        peer.local_addr().unwrap(),
        write_access(),
        [
            SetItemSpec::profile_text(FORCE_CO1, "3"),
            SetItemSpec::new(FORCE_BASE, SnmpValue::OctetString(vec![2])),
            SetItemSpec::new(OPERATION_MODE_BASE, SnmpValue::Integer(3)),
        ],
    );
    request.target.profile = Some("potok_ug405".into());

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut request = request
                    .plan()
                    .unwrap()
                    .prepare(Default::default())
                    .await
                    .unwrap();
                request.execute().await.unwrap();
            },
            async {
                exchange(
                    &peer,
                    b"write",
                    PduType::SetRequest,
                    &[
                        (FORCE_CO1, Value::OctetString(vec![4].into())),
                        (FORCE_BASE, Value::OctetString(vec![2].into())),
                        (OPERATION_MODE_BASE, Value::Integer(3)),
                    ],
                    |_| {},
                )
                .await;
            },
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn set_applies_an_explicit_utc_index_with_a_known_scn_and_no_profile() {
    const FORCE_CO1_AT_MIDNIGHT: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5.2.3.67.79.49";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = ScenarioSpec {
        target: TargetSpec::new(peer.local_addr().unwrap()),
        operation: Operation::Set {
            access: "write".into(),
            items: vec![
                SetItemSpec::new(FORCE_BASE, SnmpValue::Integer(1)),
                SetItemSpec {
                    utc_index: Some(UtcIndexSpec {
                        timestamp: Some("2".into()),
                    }),
                    ..SetItemSpec::new(FORCE_BASE, SnmpValue::Integer(2))
                },
            ],
        },
    };
    let plan = spec.plan().unwrap();
    assert!(plan.needs_scn());
    assert!(!plan.can_discover_scn());
    assert!(matches!(
        plan.clone().prepare(Default::default()).await,
        Err(ScenarioError::Input(SnmpInputError::Oid { pos: Some(1), .. }))
    ));
    let plan = plan.with_scn(&"CO1".parse().unwrap()).unwrap();
    let mut prepared = plan.prepare(Default::default()).await.unwrap();
    let (result, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(
            prepared.execute(),
            exchange(
                &peer,
                b"write",
                PduType::SetRequest,
                &[
                    (FORCE_BASE, Value::Integer(1)),
                    (FORCE_CO1_AT_MIDNIGHT, Value::Integer(2)),
                ],
                |_| {},
            ),
        )
    })
    .await
    .unwrap();
    assert!(matches!(result.unwrap(), ScenarioOutcome::SetAcknowledged));
}

#[test]
fn supplying_scn_validates_the_deferred_set_value_offline() {
    let spec = ScenarioSpec {
        target: TargetSpec {
            profile: Some("potok_ug405".into()),
            ..TargetSpec::new("example.invalid")
        },
        operation: Operation::Set {
            access: "write".into(),
            items: vec![SetItemSpec::profile_text("force_stage", "invalid")],
        },
    };
    let plan = spec.plan().unwrap();
    assert!(plan.needs_scn());
    assert!(matches!(
        plan.with_scn(&"CO1".parse().unwrap()),
        Err(SnmpInputError::SetValue { pos: Some(0), .. })
    ));
}

#[tokio::test]
async fn declarative_and_manual_set_discover_scn_once_with_the_read_community() {
    const WRITE_COMMUNITY: &str = "  тестовая community longer than 32 bytes  ";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut request = ScenarioSpec::set(
        peer.local_addr().unwrap(),
        SnmpWriteAccess::new(WRITE_COMMUNITY).with_read_community(""),
        [SetItemSpec {
            utc_index: Some(UtcIndexSpec::default()),
            ..SetItemSpec::profile_text(FORCE_BASE, "3")
        }],
    );
    request.target.profile = Some("potok_ug405".into());
    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                assert!(matches!(
                    run(request.clone(), Default::default()).await.unwrap(),
                    ScenarioOutcome::SetAcknowledged
                ));
                let mut prepared = request
                    .plan()
                    .unwrap()
                    .prepare(Default::default())
                    .await
                    .unwrap();
                assert_eq!(prepared.peer_addr(), peer.local_addr().unwrap());
                assert_eq!(prepared.scn().unwrap().to_string(), "CO1");
                let bindings = prepared.as_set().unwrap().bindings().collect::<Vec<_>>();
                let [(oid, value)] = bindings.as_slice() else {
                    panic!("expected one prepared binding");
                };
                assert_eq!(oid.to_string(), FORCE_CO1);
                assert_eq!(value.as_bytes(), Some(&[4][..]));
                prepared.execute().await.unwrap();
            },
            async {
                for _ in 0..2 {
                    exchange(
                        &peer,
                        b"",
                        PduType::GetRequest,
                        &[(SITE_ID, Value::Null)],
                        |response| {
                            response.varbinds[0].value =
                                Value::OctetString(b"CO1".as_slice().into());
                        },
                    )
                    .await;
                    exchange(
                        &peer,
                        WRITE_COMMUNITY.as_bytes(),
                        PduType::SetRequest,
                        &[(FORCE_CO1, Value::OctetString(vec![4].into()))],
                        |_| {},
                    )
                    .await;
                }
            }
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn prepared_set_binds_peek_control_oids_from_one_getnext() {
    check_prepared_peek_set_with_scn(None).await;
}

#[tokio::test]
async fn set_preparation_reports_the_resolved_instance_when_profile_encoding_fails() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut request = ScenarioSpec::set(
        peer.local_addr().unwrap(),
        write_access(),
        [
            SetItemSpec::new(OPERATION_MODE, SnmpValue::Integer(3)),
            SetItemSpec::profile_text("set_stage", "65"),
        ],
    );
    request.target.profile = Some("potok_ug405".into());
    let (result, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(
            request.plan().unwrap().prepare(Default::default()),
            exchange(&peer, b"read", PduType::GetRequest, &[(SITE_ID, Value::Null)], |response| {
                response.varbinds[0].value = Value::OctetString(b"CO1".as_slice().into());
            },),
        )
    })
    .await
    .unwrap();
    assert!(matches!(
        result,
        Err(ScenarioError::Input(SnmpInputError::SetValue { pos: Some(1), oid: Some(oid), reason }))
            if oid == FORCE_CO1 && reason.contains("stage must be in range 1..64")
    ));
}

#[tokio::test]
async fn prepared_set_binds_peek_control_oids_with_supplied_scn() {
    check_prepared_peek_set_with_scn(Some(Scn::from_str("CO1").unwrap())).await;
}

async fn check_prepared_peek_set_with_scn(scn: Option<Scn>) {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let needs_discovery = scn.is_none();
    let mut request = ScenarioSpec::set(
        peer.local_addr().unwrap(),
        write_access(),
        [
            ("operation_mode", "3"),
            ("utcControlTO", "1"),
            ("set_stage", "3"),
        ]
        .map(|(oid, value)| SetItemSpec::profile_text(oid, value)),
    );
    request.target.profile = Some("peek".into());
    request.target.scn = scn.map(|scn| scn.to_string());
    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut prepared = request
                    .plan()
                    .unwrap()
                    .prepare(Default::default())
                    .await
                    .unwrap();
                prepared.execute().await.unwrap();
            },
            async {
                if needs_discovery {
                    discover_peek_scn(&peer, b"read").await;
                }
                exchange(
                    &peer,
                    b"write",
                    PduType::SetRequest,
                    &[
                        (OPERATION_MODE, Value::Integer(3)),
                        (TAKE_OVER_CO1, Value::Integer(1)),
                        (FORCE_CO1, Value::OctetString(vec![4].into())),
                    ],
                    |_| {},
                )
                .await;
            }
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn peek_phase_requests_reuse_scn_and_check_mode_before_each_write() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpPhaseControlSpec::try_new(target(&peer, "peek"), write_access()).unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut prepared = prepare_phase_control(spec, Default::default())
                    .await
                    .unwrap();
                for stage in [12, 1, 64] {
                    prepared.request_phase(&Stage::new(stage)).await.unwrap();
                }
            },
            async {
                discover_peek_scn(&peer, b"read").await;
                for (mode, mask) in [
                    (1, vec![8, 0]),
                    (2, vec![1]),
                    (3, vec![128, 0, 0, 0, 0, 0, 0, 0]),
                ] {
                    reply_with_mode(&peer, b"read", mode).await;
                    if mode == 1 {
                        exchange(
                            &peer,
                            b"write",
                            PduType::SetRequest,
                            &[(OPERATION_MODE, Value::Integer(2))],
                            |_| {},
                        )
                        .await;
                        reply_with_mode(&peer, b"read", 2).await;
                    }
                    exchange(
                        &peer,
                        b"write",
                        PduType::SetRequest,
                        &[
                            (OPERATION_MODE, Value::Integer(3)),
                            (TAKE_OVER_CO1, Value::Integer(1)),
                            (FORCE_CO1, Value::OctetString(mask.into())),
                        ],
                        |_| {},
                    )
                    .await;
                }
            }
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn peek_with_known_scn_skips_discovery_but_still_verifies_monitor_mode() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpPhaseControlSpec::try_new(
        TargetSpec {
            scn: Some("CO1".into()),
            ..target(&peer, "peek")
        },
        write_access(),
    )
    .unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut prepared = prepare_phase_control(spec, Default::default())
                    .await
                    .unwrap();
                for invalid in [0, 65] {
                    assert!(matches!(
                        prepared.request_phase(&Stage::new(invalid)).await,
                        Err(PhaseControlError::InvalidStage(_))
                    ));
                }
                assert!(matches!(
                    prepared.request_phase(&Stage::new(1)).await,
                    Err(PhaseControlError::MonitorModeNotConfirmed(SnmpValue::Integer(1)))
                ));
            },
            async {
                reply_with_mode(&peer, b"read", 1).await;
                exchange(
                    &peer,
                    b"write",
                    PduType::SetRequest,
                    &[(OPERATION_MODE, Value::Integer(2))],
                    |_| {},
                )
                .await;
                reply_with_mode(&peer, b"read", 1).await;
            }
        );
    })
    .await
    .unwrap();
    assert_eq!(
        peer.try_recv_from(&mut [0; 2048]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn potok_phase_requests_send_one_set_each_after_discovering_scn() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = TargetSpec {
        profile: Some("potok_ug405".into()),
        ..TargetSpec::new(peer.local_addr().unwrap())
    };
    let spec = |stage| ScenarioSpec {
        target: target.clone(),
        operation: Operation::RequestPhase {
            access: write_access(),
            stage: Stage::new(stage),
        },
    };
    assert!(matches!(
        spec(65).plan(),
        Err(ScenarioError::PhaseControl(PhaseControlError::InvalidStage(_)))
    ));
    let plan = spec(4).plan().unwrap();
    assert!(plan.can_discover_scn());
    let (prepared, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(
            plan.prepare(Default::default()),
            exchange(&peer, b"read", PduType::GetRequest, &[(SITE_ID, Value::Null)], |response| {
                response.varbinds[0].value = Value::OctetString(b"CO1".as_slice().into());
            },),
        )
    })
    .await
    .unwrap();
    let mut prepared = prepared.unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                for _ in 0..2 {
                    assert!(matches!(
                        prepared.execute().await.unwrap(),
                        ScenarioOutcome::PhaseAcknowledged { stage } if stage == Stage::new(4)
                    ));
                }
            },
            async {
                for _ in 0..2 {
                    exchange(
                        &peer,
                        b"write",
                        PduType::SetRequest,
                        &[
                            (OPERATION_MODE, Value::Integer(3)),
                            (TAKE_OVER_CO1, Value::Integer(1)),
                            (FORCE_CO1, Value::OctetString(vec![8].into())),
                        ],
                        |_| {},
                    )
                    .await;
                }
            }
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn swarco_phase_requests_use_only_the_scalar_command() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpPhaseControlSpec::try_new(target(&peer, "swarco"), write_access()).unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut prepared = prepare_phase_control(spec, Default::default())
                    .await
                    .unwrap();
                for invalid in [0, 9] {
                    assert!(matches!(
                        prepared.request_phase(&Stage::new(invalid)).await,
                        Err(PhaseControlError::InvalidStage(_))
                    ));
                }
                for stage in [4, 8] {
                    prepared.request_phase(&Stage::new(stage)).await.unwrap();
                }
            },
            async {
                for code in [4, 1] {
                    exchange(
                        &peer,
                        b"write",
                        PduType::SetRequest,
                        &[(SWARCO_PHASE_COMMAND, Value::Gauge32(code))],
                        |_| {},
                    )
                    .await;
                }
            }
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn phase_cycle_waits_from_each_acknowledgement_and_includes_the_final_wait() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let hold = Duration::from_millis(40);
    let cycle = ScenarioSpec {
        target: TargetSpec {
            profile: Some("swarco".into()),
            ..TargetSpec::new(peer.local_addr().unwrap())
        },
        operation: Operation::PhaseCycle {
            access: write_access(),
            steps: [2, 4]
                .map(|stage| PhaseStep {
                    stage: Stage::new(stage),
                    duration: hold,
                })
                .to_vec(),
        },
    };
    let mut prepared = cycle
        .plan()
        .unwrap()
        .prepare(Default::default())
        .await
        .unwrap();
    let (result, last_acknowledged) = timeout(Duration::from_secs(3), async {
        tokio::join!(prepared.execute(), async {
            let (first, source) = receive(&peer).await;
            let pdu = first.pdu.standard().unwrap();
            assert_eq!(first.community.as_ref(), b"write");
            assert_eq!(pdu.pdu_type, PduType::SetRequest);
            assert_eq!(pdu.varbinds.len(), 1);
            assert_eq!(pdu.varbinds[0].oid.to_string(), SWARCO_PHASE_COMMAND);
            assert_eq!(pdu.varbinds[0].value, Value::Gauge32(2));

            // Delay the acknowledgement past the configured duration.
            sleep(hold * 2).await;
            let response = CommunityMessage::new(first.version, first.community, pdu.to_response());
            let first_acknowledged = Instant::now();
            peer.send_to(&response.encode(), source).await.unwrap();

            let mut last_acknowledged = None;
            exchange(
                &peer,
                b"write",
                PduType::SetRequest,
                &[(SWARCO_PHASE_COMMAND, Value::Gauge32(4))],
                |_| {
                    let now = Instant::now();
                    assert!(now.duration_since(first_acknowledged) >= hold);
                    last_acknowledged = Some(now);
                },
            )
            .await;
            last_acknowledged.unwrap()
        })
    })
    .await
    .unwrap();
    assert!(matches!(result.unwrap(), ScenarioOutcome::PhaseCycleCompleted));
    assert!(last_acknowledged.elapsed() >= hold);
}

#[tokio::test]
async fn phase_cycle_validates_every_step_before_discovering_scn() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = target(&peer, "potok_ug405");
    let step = |stage, duration| PhaseStep {
        stage: Stage::new(stage),
        duration,
    };
    let hold = Duration::from_secs(1);
    for (steps, expected) in [
        (vec![step(1, hold), step(65, hold)], Stage::new(65)),
        (vec![step(1, hold), step(2, Duration::ZERO)], Stage::new(2)),
    ] {
        let cycle = PhaseCycle {
            target: target.clone(),
            access: write_access(),
            steps,
        };
        let error = prepare_phase_cycle(cycle, Default::default())
            .await
            .unwrap_err();
        match error {
            PhaseCycleError::InvalidPhase {
                position: 1, stage, ..
            } if expected == Stage::new(65) => {
                assert_eq!(stage, expected);
            }
            PhaseCycleError::ZeroDuration { position: 1, stage } if expected == Stage::new(2) => {
                assert_eq!(stage, expected);
            }
            other => panic!("unexpected error: {other}"),
        }
    }
}

#[test]
fn phase_control_rejects_an_unsupported_profile() {
    let target = TargetSpec {
        profile: Some("potok_s".into()),
        ..TargetSpec::new("127.0.0.1")
    };
    assert!(matches!(
        SnmpPhaseControlSpec::try_new(target, write_access()),
        Err(PhaseControlError::UnsupportedProfile("potok_s"))
    ));
}

async fn discover_peek_scn(peer: &UdpSocket, community: &[u8]) {
    exchange(
        peer,
        community,
        PduType::GetNextRequest,
        &[(REPLY_STAGE, Value::Null)],
        |response| {
            response.varbinds[0].oid = REPLY_STAGE_CO1.parse().unwrap();
            response.varbinds[0].value = Value::OctetString(vec![1].into());
        },
    )
    .await;
}

async fn reply_with_mode(peer: &UdpSocket, community: &[u8], mode: i32) {
    exchange(
        peer,
        community,
        PduType::GetRequest,
        &[(OPERATION_MODE, Value::Null)],
        |response| {
            response.varbinds[0].value = Value::Integer(mode);
        },
    )
    .await;
}

async fn exchange(
    peer: &UdpSocket,
    community: &[u8],
    pdu_type: PduType,
    expected: &[(&str, Value)],
    prepare_response: impl FnOnce(&mut Pdu),
) {
    let (message, source) = receive(peer).await;
    let pdu = message.pdu.standard().unwrap();
    assert_eq!(message.community.as_ref(), community);
    assert_eq!(pdu.pdu_type, pdu_type);
    assert_eq!(pdu.varbinds.len(), expected.len());
    for (binding, (oid, value)) in pdu.varbinds.iter().zip(expected) {
        assert_eq!(binding.oid.to_string(), *oid);
        assert_eq!(&binding.value, value);
    }

    let mut response = pdu.to_response();
    prepare_response(&mut response);
    let reply = CommunityMessage::new(message.version, message.community, response);
    peer.send_to(&reply.encode(), source).await.unwrap();
}

async fn receive(peer: &UdpSocket) -> (CommunityMessage, SocketAddr) {
    let mut buffer = [0; 2048];
    let (size, source) = peer.recv_from(&mut buffer).await.unwrap();
    let message = CommunityMessage::decode(buffer[..size].to_vec().into()).unwrap();
    (message, source)
}
