use std::{net::SocketAddr, time::Duration};

use async_snmp::{Pdu, PduType, Value, message::CommunityMessage};
use tokio::{net::UdpSocket, time::timeout};
use tools_core::{
    Scn,
    snmp::{
        BusinessValue, OidAddressing, PhaseControlError, RawSnmpOidItem, RawSnmpSetItem,
        SnmpGetSpec, SnmpPhaseControlSpec, SnmpProfile, SnmpSetSpec, SnmpValue, prepare_get,
        prepare_phase_control, prepare_set,
    },
    stage::Stage,
};

const REPLY_STAGE: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3";
const REPLY_STAGE_CO1: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.3.67.79.49";
const SITE_ID: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.2.0";
const OPERATION_MODE_BASE: &str = "1.3.6.1.4.1.13267.3.2.4.1";
const OPERATION_MODE: &str = "1.3.6.1.4.1.13267.3.2.4.1.0";
const TAKE_OVER_CO1: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.15.1.3.67.79.49";
const FORCE_CO1: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49";
const SWARCO_PHASE_COMMAND: &str = "1.3.6.1.4.1.1618.3.7.2.11.1.0";

#[tokio::test]
async fn exact_get_preserves_known_bases_and_skips_scn_discovery() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpGetSpec::from_raw(
        "127.0.0.1".into(),
        peer.local_addr().unwrap().port(),
        "read".into(),
        Some("potok_ug405".into()),
        [REPLY_STAGE, OPERATION_MODE_BASE]
            .into_iter()
            .map(|oid| RawSnmpOidItem {
                name: None,
                oid: oid.into(),
                addressing: OidAddressing::Exact,
            })
            .collect(),
    )
    .unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let request = prepare_get(spec, Default::default()).await.unwrap();
                let samples = request.execute().await.unwrap();
                let sample = &samples[0];
                assert_eq!(sample.oid.to_string(), REPLY_STAGE);
                assert_eq!(sample.raw_value.as_bytes(), Some(&[1][..]));
                assert!(matches!(
                    &sample.value,
                    Some(BusinessValue::StageUg405 { number, .. }) if *number == Stage::new(1)
                ));
                assert_eq!(samples[1].oid.to_string(), OPERATION_MODE_BASE);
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
async fn prepared_get_binds_mixed_oids_with_supplied_scn() {
    check_prepared_get_with_scn(Some(Scn::from_str("CO1").unwrap())).await;
}

async fn check_prepared_get_with_scn(scn: Option<Scn>) {
    const UNKNOWN_BASE: &str = "1.3.6.1.4.1.32473.42";
    const UNKNOWN_CO1: &str = "1.3.6.1.4.1.32473.42.1.3.67.79.49";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let items = [
        (REPLY_STAGE, OidAddressing::Profile),
        (UNKNOWN_BASE, OidAddressing::WithScn),
        (REPLY_STAGE_CO1, OidAddressing::Profile),
        ("operation-mode", OidAddressing::Profile),
        (UNKNOWN_BASE, OidAddressing::Profile),
    ];
    let mut spec = SnmpGetSpec::from_raw(
        "127.0.0.1".into(),
        peer.local_addr().unwrap().port(),
        "read".into(),
        Some("potok_ug405".into()),
        items
            .into_iter()
            .map(|(oid, addressing)| RawSnmpOidItem {
                name: None,
                oid: oid.into(),
                addressing,
            })
            .collect(),
    )
    .unwrap();
    let needs_discovery = scn.is_none();
    if let Some(scn) = scn {
        spec = spec.with_scn(scn);
    }

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let request = prepare_get(spec, Default::default()).await.unwrap();
                let samples = request.execute().await.unwrap();
                assert_eq!(samples[0].oid.to_string(), REPLY_STAGE_CO1);
                assert_eq!(samples[1].oid.to_string(), UNKNOWN_CO1);
                assert!(samples[1].value.is_none());
                assert!(matches!(&samples[2].raw_value, SnmpValue::Integer(3)));
                assert!(matches!(
                    &samples[2].value,
                    Some(BusinessValue::Text(message)) if message == "parse error"
                ));
                assert_eq!(samples[3].oid.to_string(), OPERATION_MODE);
                assert_eq!(samples[4].oid.to_string(), UNKNOWN_BASE);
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
                    ],
                    |response| {
                        response.varbinds[0].value = Value::OctetString(vec![1].into());
                        for item in &mut response.varbinds[1..] {
                            item.value = Value::Integer(3);
                        }
                    },
                )
                .await;
            },
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn prepared_set_skips_discovery_but_uses_the_profile_encoder() {
    const FORCE_BASE: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5";
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpSetSpec::from_raw(
        "127.0.0.1".into(),
        peer.local_addr().unwrap().port(),
        Some("read".into()),
        "write".into(),
        Some("potok_ug405".into()),
        vec![RawSnmpSetItem {
            name: None,
            oid: FORCE_BASE.into(),
            value: "3".into(),
            value_type: None,
            addressing: OidAddressing::Exact,
        }],
    )
    .unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let request = prepare_set(spec, Default::default()).await.unwrap();
                request.execute().await.unwrap();
            },
            async {
                exchange(
                    &peer,
                    b"write",
                    PduType::SetRequest,
                    &[(FORCE_BASE, Value::OctetString(vec![4].into()))],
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
async fn prepared_set_discovers_scn_with_read_community_then_writes_with_write_community() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpSetSpec::from_raw(
        "127.0.0.1".into(),
        peer.local_addr().unwrap().port(),
        Some("read".into()),
        "write".into(),
        Some("potok_ug405".into()),
        vec![RawSnmpSetItem {
            name: None,
            oid: "set_stage".into(),
            value: "3".into(),
            value_type: None,
            addressing: OidAddressing::WithScn,
        }],
    )
    .unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let prepared = prepare_set(spec, Default::default()).await.unwrap();
                prepared.execute().await.unwrap();
            },
            async {
                let (message, source) = receive(&peer).await;
                let pdu = message.pdu.standard().unwrap();
                assert_eq!(message.community.as_ref(), b"read");
                assert_eq!(pdu.pdu_type, PduType::GetRequest);
                assert_eq!(pdu.varbinds[0].oid.to_string(), "1.3.6.1.4.1.13267.3.2.5.1.1.2.0");
                let mut response = pdu.to_response();
                response.varbinds[0].value = Value::OctetString(b"CO1".as_slice().into());
                let reply = CommunityMessage::new(message.version, message.community, response);
                peer.send_to(&reply.encode(), source).await.unwrap();

                let (message, source) = receive(&peer).await;
                let pdu = message.pdu.standard().unwrap();
                assert_eq!(message.community.as_ref(), b"write");
                assert_eq!(pdu.pdu_type, PduType::SetRequest);
                assert_eq!(
                    pdu.varbinds[0].oid.to_string(),
                    "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49"
                );
                assert_eq!(pdu.varbinds[0].value, Value::OctetString(vec![4].into()));
                let reply =
                    CommunityMessage::new(message.version, message.community, pdu.to_response());
                peer.send_to(&reply.encode(), source).await.unwrap();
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
async fn prepared_set_binds_peek_control_oids_with_supplied_scn() {
    check_prepared_peek_set_with_scn(Some(Scn::from_str("CO1").unwrap())).await;
}

async fn check_prepared_peek_set_with_scn(scn: Option<Scn>) {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut spec = SnmpSetSpec::from_raw(
        "127.0.0.1".into(),
        peer.local_addr().unwrap().port(),
        Some("read".into()),
        "write".into(),
        Some("peek".into()),
        [
            ("operation_mode", "3"),
            ("utcControlTO", "1"),
            ("set_stage", "3"),
        ]
        .into_iter()
        .map(|(oid, value)| RawSnmpSetItem {
            name: None,
            oid: oid.into(),
            value: value.into(),
            value_type: None,
            addressing: Default::default(),
        })
        .collect(),
    )
    .unwrap();
    let needs_discovery = scn.is_none();
    if let Some(scn) = scn {
        spec = spec.with_scn(scn);
    }

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let prepared = prepare_set(spec, Default::default()).await.unwrap();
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
    let spec = SnmpPhaseControlSpec::new(
        peer.local_addr().unwrap(),
        SnmpProfile::PeekUg405,
        "write".parse().unwrap(),
    )
    .with_read_community("read".parse().unwrap());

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
async fn peek_validates_phase_and_requires_verified_monitor_mode_before_forcing() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpPhaseControlSpec::new(
        peer.local_addr().unwrap(),
        SnmpProfile::PeekUg405,
        "write".parse().unwrap(),
    );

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
                discover_peek_scn(&peer, b"write").await;
                reply_with_mode(&peer, b"write", 1).await;
                exchange(
                    &peer,
                    b"write",
                    PduType::SetRequest,
                    &[(OPERATION_MODE, Value::Integer(2))],
                    |_| {},
                )
                .await;
                reply_with_mode(&peer, b"write", 1).await;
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
    let spec = SnmpPhaseControlSpec::new(
        peer.local_addr().unwrap(),
        SnmpProfile::PotokUg405,
        "write".parse().unwrap(),
    )
    .with_read_community("read".parse().unwrap());

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let mut prepared = prepare_phase_control(spec, Default::default())
                    .await
                    .unwrap();
                for stage in [4, 12] {
                    prepared.request_phase(&Stage::new(stage)).await.unwrap();
                }
            },
            async {
                exchange(
                    &peer,
                    b"read",
                    PduType::GetRequest,
                    &[(SITE_ID, Value::Null)],
                    |response| {
                        response.varbinds[0].value = Value::OctetString(b"CO1".as_slice().into());
                    },
                )
                .await;
                for mask in [vec![8], vec![8, 0]] {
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
async fn swarco_phase_requests_use_only_the_scalar_command() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpPhaseControlSpec::new(
        peer.local_addr().unwrap(),
        SnmpProfile::Swarco,
        "write".parse().unwrap(),
    )
    .with_read_community("read".parse().unwrap());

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
async fn phase_control_rejects_an_unsupported_profile() {
    let target = SocketAddr::from(([127, 0, 0, 1], 161));
    let spec = SnmpPhaseControlSpec::new(target, SnmpProfile::PotokS, "write".parse().unwrap());
    assert!(matches!(
        prepare_phase_control(spec, Default::default()).await,
        Err(PhaseControlError::UnsupportedProfile(SnmpProfile::PotokS))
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
