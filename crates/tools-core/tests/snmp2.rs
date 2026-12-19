use std::{
    num::{NonZeroU32, NonZeroUsize},
    time::Duration,
};

use async_snmp::{Pdu, PduType, Value, message::CommunityMessage};
use tokio::{net::UdpSocket, time::timeout};
use tools_core::{
    Scn,
    snmp2::{
        BusinessValue, SnmpError, SnmpInputError, SnmpOid, SnmpValue, SnmpValueType,
        client::{Client, ClientConfig},
        objects::{Address, AddressError, ObjectIndexKind, SetValueError, UtcTimestamp},
        plan::{
            Plan, PlanError, PlanItem, PrepareSetError, PreparedGet, PreparedSet, SetValue, plan,
        },
        profiles::{PEEK_UG405, POTOK_UG405, SIGNAL_SXTP, SWARCO},
    },
    stage::Stage,
};

const SITE_ID: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.2.0";
const UTC_REPLY_GN_BASE: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3";
const POTOK_STAGE: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.3.67.79.49";
const POTOK_GROUPS: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3.2.1.1.3.67.79.49";
const POTOK_FORCE: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49";
const SWARCO_STATUS: &str = "1.3.6.1.4.1.1618.3.7.2.11.2.0";
const SIGNAL_STAGE_ONE: &str = "1.3.6.1.4.1.54182.6.6.2.1.3.7.2.11.2.0";
const SIGNAL_STAGE_TWO: &str = "1.3.6.1.4.1.54182.6.6.2.2.3.7.2.11.2.0";
const SIGNAL_RING_COUNT: &str = "1.3.6.1.4.1.54182.6.6.1.1.0";

#[test]
fn address_parse_selects_the_address_form_from_text() {
    assert!(matches!(
        Address::parse(" stage ").unwrap(),
        Address::Named { object } if object == "stage"
    ));

    let oid = SnmpOid::parse(POTOK_STAGE).unwrap();
    assert!(matches!(
        Address::parse(POTOK_STAGE).unwrap(),
        Address::Oid(parsed) if parsed == oid
    ));
}

#[test]
fn address_parse_rejects_empty_and_malformed_numeric_input() {
    assert!(matches!(Address::parse(" \t"), Err(AddressError::Empty)));
    assert!(matches!(
        Address::parse(" 1.3..6 "),
        Err(AddressError::InvalidOid(_))
    ));
}

#[test]
fn plan_resolves_mixed_items_with_a_site_in_input_order() {
    let planned = plan(
        Some(&POTOK_UG405),
        [
            PlanItem::from(Address::Named { object: "mode".into() }),
            PlanItem::from(Address::Named { object: "stage".into() }),
            PlanItem::from(Address::Oid(SnmpOid::parse(SITE_ID).unwrap())),
        ],
    )
    .unwrap();
    let Plan::NeedsScn(ref pending) = planned else {
        panic!("the Potok stage requires a site");
    };
    assert!(pending.can_discover_scn());

    let scn = Scn::from_str("CO1").unwrap();
    let ready = planned.with_scn(&scn).unwrap();
    let [mode, stage, raw] = ready.items() else {
        panic!("expected one resolved item per input address");
    };

    assert_eq!(mode.oid.to_string(), "1.3.6.1.4.1.13267.3.2.4.1.0");
    assert_eq!(stage.oid.to_string(), POTOK_STAGE);
    assert_eq!(raw.oid.to_string(), SITE_ID);
    assert!(mode.object.is_some());
    assert!(stage.object.is_some());
}

#[test]
fn planner_rejects_unknown_names_and_requires_a_profile() {
    assert!(matches!(
        plan(Some(&POTOK_UG405), [PlanItem::from(Address::Named { object: "unknown".into() })]),
        Err(PlanError::Address { position: 0, source })
            if matches!(*source, AddressError::UnknownObject { .. })
    ));
    assert!(matches!(
        plan(None, [PlanItem::from(Address::Named { object: "stage".into() })]),
        Err(PlanError::Address { position: 0, source })
            if matches!(*source, AddressError::MissingProfile(_))
    ));
    assert!(matches!(
        plan(Some(&POTOK_UG405), [PlanItem::from(Address::Named { object: "stage".into() })]),
        Ok(Plan::NeedsScn(_))
    ));
}

#[test]
fn offline_plan_preserves_distinct_utc_indices_for_the_same_base() {
    let morning = UtcTimestamp::at_time(Duration::from_secs(8 * 3600)).unwrap();
    let later = UtcTimestamp::at_time(Duration::from_secs(9 * 3600)).unwrap();
    let planned = plan(
        Some(&POTOK_UG405),
        [
            PlanItem::from(Address::NamedUtc { object: "stage".into(), timestamp: morning }),
            PlanItem::from(Address::NamedUtc { object: "stage".into(), timestamp: later }),
            PlanItem::from(Address::Named { object: "stage".into() }),
        ],
    )
    .unwrap();
    let Plan::NeedsScn(pending) = planned else {
        panic!("Potok UTC objects require a site");
    };
    let scn = Scn::from_str("CO1").unwrap();
    let ready = pending.with_scn(&scn).unwrap();
    let [first, second, current] = ready.items() else {
        panic!("expected one resolved item per input address");
    };
    assert_eq!(
        first.oid.to_string(),
        format!("{UTC_REPLY_GN_BASE}.28802.3.67.79.49")
    );
    assert_eq!(
        second.oid.to_string(),
        format!("{UTC_REPLY_GN_BASE}.32402.3.67.79.49")
    );
    assert_eq!(current.oid.to_string(), POTOK_STAGE);

    // A raw UTC base with an explicit site resolves to the same instance.
    let base = POTOK_UG405.object("stage").unwrap().base_oid().unwrap();
    let raw = plan(
        Some(&POTOK_UG405),
        [PlanItem::from(Address::UtcBase { base, timestamp: morning, site: scn.clone() })],
    )
    .unwrap();
    assert!(matches!(raw, Plan::Ready(_)));
    let raw_ready = raw.with_scn(&Scn::from_str("CO2").unwrap()).unwrap();
    assert_eq!(
        raw_ready.items()[0].oid.to_string(),
        format!("{UTC_REPLY_GN_BASE}.28802.3.67.79.49")
    );

    let scalar = plan(Some(&SWARCO), [PlanItem::from(Address::Named { object: "stage".into() })]).unwrap();
    let Plan::Ready(scalar_ready) = scalar else {
        panic!("a scalar must be ready");
    };
    assert_eq!(scalar_ready.items()[0].oid.to_string(), SWARCO_STATUS);

    assert!(matches!(
        plan(Some(&SWARCO), [PlanItem::from(Address::NamedUtc { object: "stage".into(), timestamp: morning })]),
        Err(PlanError::Address { position: 0, source })
            if matches!(*source, AddressError::UnexpectedUtcIndex(_))
    ));
}

#[test]
fn catalog_objects_describe_their_index_requirements() {
    assert_eq!(
        POTOK_UG405.object("scn").unwrap().index_kind(),
        ObjectIndexKind::Scalar
    );
    assert_eq!(
        POTOK_UG405.object("stage").unwrap().index_kind(),
        ObjectIndexKind::Utc
    );
    assert_eq!(
        SIGNAL_SXTP.object("ring_stage").unwrap().index_kind(),
        ObjectIndexKind::Ring
    );
    assert!(POTOK_UG405.supports_scn_discovery());
    assert!(PEEK_UG405.supports_scn_discovery());
    assert!(!SWARCO.supports_scn_discovery());
    assert!(!SIGNAL_SXTP.supports_scn_discovery());
}

#[test]
fn signal_ring_index_is_required_and_fits_between_fixed_oid_arcs() {
    let ring = NonZeroU32::new(2).unwrap();
    let planned = plan(
        Some(&SIGNAL_SXTP),
        [PlanItem::from(Address::NamedRing { object: "ring_stage".into(), ring })],
    )
    .unwrap();
    let Plan::Ready(ready) = planned else {
        panic!("a ring address must be ready");
    };
    assert_eq!(ready.items()[0].oid.to_string(), SIGNAL_STAGE_TWO);
    assert!(SIGNAL_SXTP.object("ring_stage").unwrap().base_oid().is_none());
    assert!(matches!(
        plan(Some(&SIGNAL_SXTP), [PlanItem::from(Address::Named { object: "ring_stage".into() })]),
        Err(PlanError::Address { position: 0, source })
            if matches!(*source, AddressError::MissingRing("ring_stage"))
    ));
    assert!(matches!(
        plan(Some(&SIGNAL_SXTP), [PlanItem::from(Address::NamedRing { object: "ring_count".into(), ring })]),
        Err(PlanError::Address { position: 0, source })
            if matches!(*source, AddressError::UnexpectedRing("ring_count"))
    ));
}

#[test]
fn offline_resolution_rejects_a_utc_base_that_cannot_fit_the_index() {
    let timestamp = UtcTimestamp::CURRENT;

    let base = SnmpOid::new(async_snmp::Oid::new(
        [1, 3].into_iter().chain(std::iter::repeat_n(1, 123)),
    ));
    let site = Scn::from_str("AB").unwrap();
    assert!(matches!(
        plan(None, [PlanItem::from(Address::UtcBase { base, timestamp, site })]),
        Err(PlanError::Address { position: 0, source })
            if matches!(*source, AddressError::UtcAddressTooLong(_, 2))
    ));

    let base = SnmpOid::new(async_snmp::Oid::new(
        [1, 3].into_iter().chain(std::iter::repeat_n(1, 124)),
    ));
    let site = Scn::from_str("A").unwrap();
    assert!(matches!(
        plan(None, [PlanItem::from(Address::UtcBase { base, timestamp, site })]),
        Err(PlanError::Address { position: 0, source })
            if matches!(*source, AddressError::UtcAddressTooLong(_, 1))
    ));
}

#[test]
fn named_set_validates_access_and_type_independently_of_text_encoding() {
    let stage = SWARCO.object("stage").unwrap();
    assert!(matches!(
        stage.validate_set_value(&SnmpValue::Gauge32(1)),
        Err(SetValueError::ReadOnly(_))
    ));
    assert!(matches!(
        stage.encode_set_value("1"),
        Err(SetValueError::ReadOnly(_))
    ));

    let command = SWARCO.object("set_stage").unwrap();
    assert!(matches!(
        command.validate_set_value(&SnmpValue::Integer(2)),
        Err(SetValueError::ValueType {
            expected: SnmpValueType::Gauge32,
            actual: SnmpValueType::Integer,
        })
    ));
    assert!(matches!(
        command.encode_set_value("8"),
        Ok(SnmpValue::Gauge32(1))
    ));

    let mode = POTOK_UG405.object("mode").unwrap();
    assert!(matches!(mode.encode_set_value("2"), Ok(SnmpValue::Integer(2))));
    mode.validate_set_value(&SnmpValue::Integer(3)).unwrap();
    assert!(matches!(
        mode.encode_set_value("not an integer"),
        Err(SetValueError::Encode(_))
    ));
}

#[tokio::test]
async fn prepared_set_validates_named_values_before_sending() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "write").await;
    let mode = Address::Named { object: "mode".into() };
    let Plan::Ready(ready) = plan(Some(&POTOK_UG405), [PlanItem::from(mode)]).unwrap() else {
        panic!("mode is a scalar and must be ready");
    };
    let mode = &ready.items()[0];
    assert!(PreparedSet::try_new(client.clone(), [(mode, SetValue::Text("2".into()))]).is_ok());

    let Plan::Ready(read_only) = plan(Some(&POTOK_UG405), [PlanItem::from(Address::Named { object: "scn".into() })])
        .unwrap()
    else {
        panic!("scn is a scalar and must be ready");
    };
    assert!(matches!(
        PreparedSet::try_new(
            client.clone(),
            [
                (mode, SetValue::Text("2".into())),
                (&read_only.items()[0], SnmpValue::OctetString(vec![2]).into()),
            ]
        ),
        Err(PrepareSetError::Value {
            position: 1,
            oid,
            source: SetValueError::ReadOnly("utcReplySiteID"),
        }) if oid == SITE_ID
    ));

    assert!(matches!(
        PreparedSet::try_new(
            client,
            [(
                mode,
                SetValue::TypedText {
                    syntax: SnmpValueType::Gauge32,
                    text: "2".into(),
                },
            )]
        ),
        Err(PrepareSetError::Value {
            source: SetValueError::ValueType {
                expected: SnmpValueType::Integer,
                actual: SnmpValueType::Gauge32,
            },
            ..
        })
    ));
}

#[tokio::test]
async fn prepared_set_requires_a_type_for_numeric_text_and_validates_wire_values() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "write").await;
    let address = Address::Oid(SnmpOid::parse("1.3.6.1.2.1.1.5.0").unwrap());
    let Plan::Ready(ready) = plan(None, [PlanItem::from(address)]).unwrap() else {
        panic!("a numeric OID must be ready");
    };

    let item = &ready.items()[0];
    assert!(matches!(
        PreparedSet::try_new(client.clone(), [(item, SetValue::Text("0x41".into()))]),
        Err(PrepareSetError::Value {
            source: SetValueError::MissingType,
            ..
        })
    ));
    assert!(matches!(
        PreparedSet::try_new(client.clone(), [(item, SnmpValue::NoSuchInstance.into())]),
        Err(PrepareSetError::Value {
            source: SetValueError::Wire(_),
            ..
        })
    ));
    let invalid_oid = SnmpOid::new(async_snmp::Oid::new([1]));
    assert!(matches!(
        PreparedSet::try_new(client.clone(), [(item, SnmpValue::Oid(invalid_oid.clone()).into())]),
        Err(PrepareSetError::Value {
            source: SetValueError::Wire(_),
            ..
        })
    ));

    let set = PreparedSet::try_new(
        client.clone(),
        [(
            item,
            SetValue::TypedText {
                syntax: SnmpValueType::OctetString,
                text: "0x41".into(),
            },
        )],
    )
    .unwrap();
    let expected = [("1.3.6.1.2.1.1.5.0", Value::OctetString(b"A".as_slice().into()))];
    let (result, ()) = tokio::join!(
        set.execute(),
        exchange(&agent, b"write", PduType::SetRequest, &expected, None),
    );
    result.unwrap();

    let mut item = item.clone();
    item.oid = invalid_oid;
    assert!(matches!(
        PreparedSet::try_new(client, [(&item, SnmpValue::Integer(1).into())]),
        Err(PrepareSetError::Input(SnmpInputError::Oid { .. }))
    ));
}

#[tokio::test]
async fn get_rejects_replies_with_wrong_binding_count_or_oid() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "read").await;
    let oid = SnmpOid::parse(SITE_ID).unwrap();
    for (count, reply_oid) in [(0, SITE_ID), (2, SITE_ID), (1, POTOK_STAGE)] {
        let (result, ()) = tokio::join!(
            client.get(&oid),
            exchange_with_reply(
                &agent,
                b"read",
                PduType::GetRequest,
                &[(SITE_ID, Value::Null)],
                |reply| {
                    reply.varbinds[0].oid = reply_oid.parse().unwrap();
                    reply.varbinds.resize(count, reply.varbinds[0].clone());
                },
            ),
        );
        assert!(matches!(result, Err(SnmpError::InvalidResponse { .. })));
    }
}

#[tokio::test]
async fn get_many_splits_requests_at_the_configured_binding_limit() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let config = ClientConfig::new(agent.local_addr().unwrap(), "read")
        .with_max_bindings_per_pdu(NonZeroUsize::new(2).unwrap());
    let client = Client::connect(config).await.unwrap();
    let expected = [
        ("1.3.6.1.4.1.32473.1", Value::Null),
        ("1.3.6.1.4.1.32473.2", Value::Null),
        ("1.3.6.1.4.1.32473.3", Value::Null),
    ];
    let oids = expected
        .each_ref()
        .map(|(oid, _)| SnmpOid::parse(oid).unwrap());

    let (result, ()) = tokio::join!(client.get_many(&oids), async {
        exchange(&agent, b"read", PduType::GetRequest, &expected[..2], None).await;
        exchange(&agent, b"read", PduType::GetRequest, &expected[2..], None).await;
    });
    let received_oids: Vec<_> = result
        .unwrap()
        .into_iter()
        .map(|binding| binding.oid)
        .collect();
    assert_eq!(received_oids, oids);
}

#[tokio::test]
async fn direct_and_prepared_sets_use_the_clients_binding_limit() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let config = ClientConfig::new(agent.local_addr().unwrap(), "write");
    let default_client = Client::connect(config.clone()).await.unwrap();
    let oid_names: Vec<_> = (1..=11)
        .map(|index| format!("1.3.6.1.4.1.32473.{index}"))
        .collect();
    let bindings: Vec<_> = oid_names
        .iter()
        .zip(1..)
        .map(|(name, value)| (SnmpOid::parse(name).unwrap(), SnmpValue::Integer(value)))
        .collect();
    let items = bindings
        .iter()
        .map(|(oid, _)| PlanItem::from(Address::Oid(oid.clone())));
    let Plan::Ready(ready) = plan(None, items).unwrap() else {
        panic!("numeric OIDs must be ready");
    };
    let set_bindings: Vec<_> = ready
        .items()
        .iter()
        .zip(&bindings)
        .map(|(item, (_, value))| (item, value.clone().into()))
        .rev()
        .collect();

    assert!(matches!(
        PreparedSet::try_new(default_client.clone(), []),
        Err(PrepareSetError::Input(SnmpInputError::EmptyRequest))
    ));
    assert!(matches!(
        default_client.set_many(&bindings).await,
        Err(SnmpError::Input(SnmpInputError::TooManySetItems { count: 11, max: 10 }))
    ));
    assert!(matches!(
        PreparedSet::try_new(default_client, set_bindings.clone()),
        Err(PrepareSetError::Input(SnmpInputError::TooManySetItems { count: 11, max: 10 }))
    ));

    let config = config.with_max_bindings_per_pdu(NonZeroUsize::new(11).unwrap());
    let client = Client::connect(config).await.unwrap();
    let prepared = PreparedSet::try_new(client.clone(), set_bindings).unwrap();
    let mut expected: Vec<_> = oid_names
        .iter()
        .zip(1..)
        .map(|(name, value)| (name.as_str(), Value::Integer(value)))
        .collect();

    let (direct, ()) = tokio::join!(
        client.set_many(&bindings),
        exchange(&agent, b"write", PduType::SetRequest, &expected, None),
    );
    direct.unwrap();
    expected.reverse();
    for _ in 0..2 {
        let (prepared_result, ()) = tokio::join!(
            prepared.execute(),
            exchange(&agent, b"write", PduType::SetRequest, &expected, None),
        );
        prepared_result.unwrap();
    }
}

#[tokio::test]
async fn set_timeout_reports_the_number_of_retransmissions() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = agent.local_addr().unwrap();
    // async-snmp tracks UDP deadlines with std::time::Instant.
    let attempt_timeout = Duration::from_millis(25);
    let config = ClientConfig::new(target, "write").with_timeout(attempt_timeout);
    let default_client = Client::connect(config.clone()).await.unwrap();
    let retrying_client = Client::connect(config.with_retries(2, Duration::from_millis(10)))
        .await
        .unwrap();
    let bindings = [(SnmpOid::parse(POTOK_FORCE).unwrap(), SnmpValue::Integer(1))];

    for (client, retries) in [(default_client, 0), (retrying_client, 2)] {
        // Keep the socket open without replying to any request.
        let result = timeout(Duration::from_secs(5), client.set_many(&bindings))
            .await
            .unwrap();
        assert_eq!(result, Err(SnmpError::Timeout { target, retries }));

        let mut buffer = [0; 2048];
        let mut request_id = None;
        for _ in 0..=retries {
            let (size, _) = timeout(Duration::from_secs(1), agent.recv_from(&mut buffer))
                .await
                .unwrap()
                .unwrap();
            let message = CommunityMessage::decode(buffer[..size].to_vec().into()).unwrap();
            let pdu = message.pdu.standard().unwrap();
            assert_eq!(pdu.pdu_type, PduType::SetRequest);
            assert_eq!(*request_id.get_or_insert(pdu.request_id), pdu.request_id);
        }
        assert!(
            timeout(attempt_timeout, agent.recv_from(&mut buffer))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn prepared_set_uses_the_selected_utc_index_when_site_is_supplied() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "write").await;
    let timestamp = UtcTimestamp::at_time(Duration::from_secs(8 * 3600)).unwrap();
    let planned = plan(
        Some(&POTOK_UG405),
        [PlanItem::from(Address::NamedUtc { object: "set_stage".into(), timestamp })],
    )
    .unwrap();
    let Plan::NeedsScn(pending) = planned else {
        panic!("a UTC SET should wait for a site");
    };
    let scn = Scn::from_str("CO1").unwrap();
    let ready = pending.with_scn(&scn).unwrap();
    let set =
        PreparedSet::try_new(client, [(&ready.items()[0], SetValue::Text("2".into()))]).unwrap();
    let expected = [(
        "1.3.6.1.4.1.13267.3.2.4.2.1.5.28802.3.67.79.49",
        Value::OctetString(vec![2].into()),
    )];
    let (result, ()) = tokio::join!(
        set.execute(),
        exchange(&agent, b"write", PduType::SetRequest, &expected, None),
    );
    result.unwrap();
}

#[tokio::test]
async fn public_scn_discovery_uses_an_existing_client() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "read").await;

    let (potok, ()) = tokio::join!(
        POTOK_UG405.discover_scn(&client),
        reply_with_potok_scn(&agent, Value::OctetString(b"CO1".as_slice().into())),
    );
    assert_eq!(potok.unwrap().as_str(), "CO1");

    let (peek, ()) = tokio::join!(
        PEEK_UG405.discover_scn(&client),
        reply_to_getnext(&agent, POTOK_STAGE, Value::OctetString(vec![1].into())),
    );
    assert_eq!(peek.unwrap().as_str(), "CO1");
    assert!(matches!(
        SWARCO.discover_scn(&client).await,
        Err(SnmpError::ScnDiscovery { profile, oid: None, .. }) if profile == "swarco"
    ));
}

#[tokio::test]
async fn discovery_can_refresh_the_scn_on_the_same_client() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "read").await;
    let planned = plan(Some(&POTOK_UG405), [PlanItem::from(Address::Named { object: "stage".into() })]).unwrap();
    let Plan::NeedsScn(pending) = planned else {
        panic!("the Potok stage requires a site");
    };
    for (scn, expected) in [
        ("CO1", POTOK_STAGE),
        ("CO21", "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.4.67.79.50.49"),
    ] {
        let (result, ()) = tokio::join!(
            POTOK_UG405.discover_scn(&client),
            reply_with_potok_scn(&agent, Value::OctetString(scn.as_bytes().to_vec().into())),
        );
        let ready = pending.with_scn(&result.unwrap()).unwrap();
        assert_eq!(ready.items()[0].oid.to_string(), expected);
    }
    let (result, ()) = tokio::join!(
        POTOK_UG405.discover_scn(&client),
        reply_with_potok_scn(&agent, Value::Integer(1)),
    );
    assert!(matches!(result, Err(SnmpError::ScnDiscovery { .. })));
}

#[tokio::test]
async fn potok_get_uses_one_discovered_scn_and_decodes_both_named_objects() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "read").await;
    let planned = plan(
        Some(&POTOK_UG405),
        ["stage", "groups"].map(|name| PlanItem::from(Address::Named { object: name.into() })),
    )
    .unwrap();
    let (ready, ()) = tokio::join!(
        planned.resolve(&client),
        reply_with_potok_scn(&agent, Value::OctetString(b"CO1".as_slice().into())),
    );
    let get = PreparedGet::new(ready.unwrap(), client);
    for (stage_mask, stage_number) in [(2, 2), (4, 3)] {
        let replies = [
            Value::OctetString(vec![stage_mask].into()),
            Value::OctetString(vec![2, 3].into()),
        ];
        let (samples, ()) = tokio::join!(
            get.execute(),
            exchange(
                &agent,
                b"read",
                PduType::GetRequest,
                &[(POTOK_STAGE, Value::Null), (POTOK_GROUPS, Value::Null)],
                Some(&replies),
            ),
        );
        let samples = samples.unwrap();
        assert_eq!(samples[0].oid.to_string(), POTOK_STAGE);
        assert_eq!(samples[1].oid.to_string(), POTOK_GROUPS);
        assert!(matches!(
            samples[0].value.as_ref(),
            Some(BusinessValue::StageUg405 { number, .. }) if *number == Stage::new(stage_number)
        ));
        assert!(samples[1].value.is_some());
    }
}

#[tokio::test]
async fn potok_set_uses_read_community_for_discovery_and_write_community_for_set() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let planned = plan(
        Some(&POTOK_UG405),
        [PlanItem::from(Address::Named { object: "set_stage".into() })],
    )
    .unwrap();
    let Plan::NeedsScn(pending) = planned else {
        panic!("a UTC SET should wait for a site");
    };
    let session = open_write_session(&agent).await;
    let (scn, ()) = tokio::join!(
        POTOK_UG405.discover_scn(session.read_client()),
        reply_with_potok_scn(&agent, Value::Opaque(b"CO1".as_slice().into())),
    );
    let ready = pending.with_scn(&scn.unwrap()).unwrap();
    assert_eq!(ready.items()[0].oid.to_string(), POTOK_FORCE);
    let set = PreparedSet::try_new(
        session.write_client().clone(),
        [(&ready.items()[0], SetValue::Text("2".into()))],
    )
    .unwrap();
    let expected = [(POTOK_FORCE, Value::OctetString(vec![2].into()))];
    let (result, ()) = tokio::join!(
        set.execute(),
        exchange(&agent, b"write", PduType::SetRequest, &expected, None),
    );
    result.unwrap();
}

#[tokio::test]
async fn get_and_set_share_a_session_with_known_or_numeric_oids() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let session = open_write_session(&agent).await;
    let known = Scn::from_str("CO1").unwrap();
    let named = plan(Some(&POTOK_UG405), [PlanItem::from(Address::Named { object: "stage".into() })]).unwrap();
    let Plan::NeedsScn(named_pending) = named else {
        panic!("the Potok stage requires a site");
    };
    let named_ready = named_pending.with_scn(&known).unwrap();
    let named_oid = &named_ready.items()[0].oid;
    let numeric = plan(None, [PlanItem::from(Address::Oid(SnmpOid::parse(POTOK_STAGE).unwrap()))]).unwrap();
    let Plan::Ready(numeric_ready) = numeric else {
        panic!("a numeric instance must be ready");
    };
    let numeric_oid = &numeric_ready.items()[0].oid;
    let set = plan(None, [PlanItem::from(Address::Oid(SnmpOid::parse(POTOK_FORCE).unwrap()))]).unwrap();
    let Plan::Ready(set_ready) = set else {
        panic!("a numeric SET must be ready");
    };
    let prepared_set = PreparedSet::try_new(
        session.write_client().clone(),
        [(&set_ready.items()[0], SnmpValue::OctetString(vec![2]).into())],
    )
    .unwrap();

    tokio::join!(
        async {
            for oid in [named_oid, numeric_oid, named_oid] {
                let samples = session
                    .read_client()
                    .get_many(std::slice::from_ref(oid))
                    .await
                    .unwrap();
                assert_eq!(samples[0].oid.to_string(), POTOK_STAGE);
            }
            prepared_set.execute().await.unwrap();
        },
        async {
            let get_reply = [Value::OctetString(vec![2].into())];
            let set_expected = [(POTOK_FORCE, Value::OctetString(vec![2].into()))];
            for _ in 0..3 {
                exchange(
                    &agent,
                    b"read",
                    PduType::GetRequest,
                    &[(POTOK_STAGE, Value::Null)],
                    Some(&get_reply),
                )
                .await;
            }
            exchange(
                &agent,
                b"write",
                PduType::SetRequest,
                &set_expected,
                None,
            )
            .await;
        },
    );
}

#[tokio::test]
async fn signal_get_reads_two_rings_and_the_ring_count_in_one_exchange() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let planned = plan(
        Some(&SIGNAL_SXTP),
        [
            PlanItem::from(Address::NamedRing { object: "ring_stage".into(), ring: NonZeroU32::new(1).unwrap() }),
            PlanItem::from(Address::NamedRing { object: "ring_stage".into(), ring: NonZeroU32::new(2).unwrap() }),
            PlanItem::from(Address::Named { object: "ring_count".into() }),
        ],
    )
    .unwrap();
    let client = open_client(&agent, "read").await;
    let ready = planned.resolve(&client).await.unwrap();
    let get = PreparedGet::new(ready, client);
    let values = [Value::Integer(3), Value::Integer(4), Value::Gauge32(2)];
    let (samples, ()) = tokio::join!(
        get.execute(),
        exchange(
            &agent,
            b"read",
            PduType::GetRequest,
            &[
                (SIGNAL_STAGE_ONE, Value::Null),
                (SIGNAL_STAGE_TWO, Value::Null),
                (SIGNAL_RING_COUNT, Value::Null)
            ],
            Some(&values),
        ),
    );
    let samples = samples.unwrap();
    for (sample, stage) in samples.iter().zip([3, 4]) {
        assert!(matches!(
            sample.value.as_ref(),
            Some(BusinessValue::Stage(actual)) if *actual == Stage::new(stage)
        ));
    }
    assert!(matches!(samples[2].raw, SnmpValue::Gauge32(2)));
}

#[tokio::test]
async fn peek_discovery_rejects_getnext_replies_with_missing_or_extra_bindings() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "read").await;
    for count in [0, 2] {
        let (result, ()) = tokio::join!(
            PEEK_UG405.discover_scn(&client),
            exchange_with_reply(
                &agent,
                b"read",
                PduType::GetNextRequest,
                &[(UTC_REPLY_GN_BASE, Value::Null)],
                |reply| {
                    reply.varbinds[0].oid = POTOK_STAGE.parse().unwrap();
                    reply.varbinds[0].value = Value::OctetString(vec![1].into());
                    reply.varbinds.resize(count, reply.varbinds[0].clone());
                },
            ),
        );
        assert!(matches!(result, Err(SnmpError::InvalidResponse { .. })));
    }
}

#[tokio::test]
async fn peek_discovery_rejects_responses_without_a_valid_utc_scn_index() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = open_client(&agent, "read").await;
    for (oid, reason) in [
        ("1.3.6.1.4.1.13267.3.2.5.1.1.4.1.3.67.79.49", "outside the SCN column"),
        ("1.3.6.1.4.1.13267.3.2.5.1.1.3.1.4.67.79.49", "invalid SCN index"),
        ("1.3.6.1.4.1.13267.3.2.5.1.1.3.86402.3.67.79.49", "invalid SCN index"),
    ] {
        let (result, ()) = tokio::join!(
            PEEK_UG405.discover_scn(&client),
            reply_to_getnext(&agent, oid, Value::OctetString(vec![1].into())),
        );
        assert!(matches!(
            result,
            Err(SnmpError::ScnDiscovery { profile, reason: diagnostic, .. })
                if profile == "peek" && diagnostic.contains(reason)
        ));
    }
}

struct ReadWriteClients {
    read: Client,
    write: Client,
}

impl ReadWriteClients {
    fn read_client(&self) -> &Client {
        &self.read
    }

    fn write_client(&self) -> &Client {
        &self.write
    }
}

async fn open_write_session(agent: &UdpSocket) -> ReadWriteClients {
    let write = open_client(agent, "write").await;
    let read = Client::connect(
        ClientConfig::new(write.peer_addr(), "read").with_timeout(Duration::from_secs(2)),
    )
    .await
    .unwrap();

    assert_eq!(read.peer_addr(), write.peer_addr());
    ReadWriteClients { read, write }
}

async fn open_client(agent: &UdpSocket, community: &str) -> Client {
    Client::connect(
        ClientConfig::new(agent.local_addr().unwrap(), community)
            .with_timeout(Duration::from_secs(2)),
    )
    .await
    .unwrap()
}

async fn reply_with_potok_scn(agent: &UdpSocket, value: Value) {
    exchange(
        agent,
        b"read",
        PduType::GetRequest,
        &[(SITE_ID, Value::Null)],
        Some(&[value]),
    )
    .await;
}

async fn reply_to_getnext(agent: &UdpSocket, oid: &str, value: Value) {
    exchange_with_reply(
        agent,
        b"read",
        PduType::GetNextRequest,
        &[(UTC_REPLY_GN_BASE, Value::Null)],
        |reply| {
            reply.varbinds[0].oid = oid.parse().unwrap();
            reply.varbinds[0].value = value;
        },
    )
    .await;
}

async fn exchange(
    agent: &UdpSocket,
    community: &[u8],
    kind: PduType,
    expected: &[(&str, Value)],
    values: Option<&[Value]>,
) {
    exchange_with_reply(agent, community, kind, expected, |reply| {
        if let Some(values) = values {
            assert_eq!(reply.varbinds.len(), values.len());
            for (binding, value) in reply.varbinds.iter_mut().zip(values) {
                binding.value = value.clone();
            }
        }
    })
    .await;
}

async fn exchange_with_reply(
    agent: &UdpSocket,
    community: &[u8],
    kind: PduType,
    expected: &[(&str, Value)],
    prepare_reply: impl FnOnce(&mut Pdu),
) {
    let mut buffer = [0; 2048];
    let (size, peer) = timeout(Duration::from_secs(3), agent.recv_from(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    let message = CommunityMessage::decode(buffer[..size].to_vec().into()).unwrap();
    let pdu = message.pdu.standard().unwrap();
    assert_eq!(message.community.as_ref(), community);
    assert_eq!(pdu.pdu_type, kind);
    assert_eq!(pdu.varbinds.len(), expected.len());
    for (binding, (oid, value)) in pdu.varbinds.iter().zip(expected) {
        assert_eq!(binding.oid.to_string(), *oid);
        assert_eq!(&binding.value, value);
    }
    let mut reply = pdu.to_response();
    prepare_reply(&mut reply);
    let reply = CommunityMessage::new(message.version, message.community, reply);
    agent.send_to(&reply.encode(), peer).await.unwrap();
}
