use std::time::Duration;

use async_snmp::{PduType, Value, message::CommunityMessage};
use tokio::{
    net::UdpSocket,
    time::{Instant, timeout},
};
use tools_core::{
    Scn,
    snmp2::{
        BusinessValue, SnmpOid, SnmpValue, SnmpValueType, Target,
        client::{PrepareError, ReadSession, WriteSession},
        objects::{Address, AddressError, UtcIndex, plan_address},
        profiles::{POTOK_UG405, SWARCO},
        scenarios::{self, Get, PhaseCycle, PhaseStep, PlanError, RequestPhase, Set, SetItem},
    },
    stage::Stage,
};

const SITE_ID: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.2.0";
const POTOK_STAGE: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.3.67.79.49";
const POTOK_GROUPS: &str = "1.3.6.1.4.1.13267.3.2.5.1.1.3.2.1.1.3.67.79.49";
const POTOK_MODE: &str = "1.3.6.1.4.1.13267.3.2.4.1.0";
const POTOK_TAKEOVER: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.15.1.3.67.79.49";
const POTOK_FORCE: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49";
const SWARCO_STATUS: &str = "1.3.6.1.4.1.1618.3.7.2.11.2.0";
const SWARCO_COMMAND: &str = "1.3.6.1.4.1.1618.3.7.2.11.1.0";

#[test]
fn address_parse_selects_the_address_form_from_text_and_index() {
    let index = UtcIndex::CURRENT;
    for utc_index in [None, Some(index)] {
        let parsed = Address::parse(" stage ", utc_index).unwrap();
        assert!(matches!(
            parsed,
            Address::Named { name, utc_index: parsed_index }
                if name == "stage" && parsed_index == utc_index
        ));
    }

    let oid = SnmpOid::parse(POTOK_STAGE).unwrap();
    assert!(matches!(
        Address::parse(POTOK_STAGE, None).unwrap(),
        Address::Instance(parsed) if parsed == oid
    ));

    let base_text = "1.3.6.1.4.1.13267.3.2.5.1.1.3";
    let base_oid = SnmpOid::parse(base_text).unwrap();
    assert!(matches!(
        Address::parse(base_text, Some(index)).unwrap(),
        Address::Utc { base, index: parsed_index } if base == base_oid && parsed_index == index
    ));
}

#[test]
fn address_parse_rejects_empty_and_malformed_numeric_input() {
    assert!(matches!(Address::parse(" \t", None), Err(AddressError::Empty)));
    assert!(matches!(Address::parse(" 1.3..6 ", None), Err(AddressError::InvalidOid(_))));
}

#[test]
fn offline_resolution_uses_the_same_address_for_known_and_later_scn() {
    let scn = Scn::from_str("CO1").unwrap();
    let pending = plan_address(Some(&POTOK_UG405), Address::named("stage"), None).unwrap();
    assert!(pending.oid().is_none());
    assert_eq!(pending.pending_scn().unwrap().1, UtcIndex::CURRENT);
    assert_eq!(pending.object().unwrap().name(), "utcReplyGn");

    let resolved = pending.resolve(Some(&scn)).unwrap();
    let from_name =
        plan_address(Some(&POTOK_UG405), Address::named("utcReplyGn"), Some(&scn)).unwrap();
    assert_eq!(from_name.oid(), Some(&resolved));
    assert_eq!(resolved.to_string(), POTOK_STAGE);

    let exact = plan_address(None, Address::Instance(resolved.clone()), None).unwrap();
    assert_eq!(exact.oid(), Some(&resolved));
    assert!(exact.object().is_none());

    let index = UtcIndex::at_time(Duration::from_secs(3600)).unwrap();
    let base = from_name.object().unwrap().base_oid();
    let historic = plan_address(None, Address::Utc { base, index }, Some(&scn)).unwrap();
    assert_eq!(
        historic.oid().unwrap().to_string(),
        "1.3.6.1.4.1.13267.3.2.5.1.1.3.3602.3.67.79.49"
    );

    let scalar = plan_address(Some(&SWARCO), Address::named("stage"), None).unwrap();
    assert_eq!(scalar.oid().unwrap().to_string(), SWARCO_STATUS);
    assert!(matches!(
        plan_address(Some(&SWARCO), Address::named_at("stage", index), None),
        Err(AddressError::UnexpectedUtcIndex(_))
    ));
}

#[test]
fn offline_resolution_rejects_an_index_that_cannot_fit() {
    let base =
        SnmpOid::new(async_snmp::Oid::new([1, 3].into_iter().chain(std::iter::repeat_n(1, 123))));
    let address = Address::Utc {
        base,
        index: UtcIndex::CURRENT,
    };
    let plan = plan_address(None, address, None).unwrap();
    assert!(matches!(
        plan.resolve(Some(&Scn::from_str("AB").unwrap())),
        Err(AddressError::UtcAddressTooLong(_, 2))
    ));

    let base =
        SnmpOid::new(async_snmp::Oid::new([1, 3].into_iter().chain(std::iter::repeat_n(1, 124))));
    let address = Address::Utc {
        base,
        index: UtcIndex::CURRENT,
    };
    assert!(matches!(
        plan_address(None, address, None),
        Err(AddressError::UtcAddressTooLong(_, 1))
    ));
}

#[test]
fn builtin_catalog_and_offline_validation() {
    let ids: Vec<_> = scenarios::catalog()
        .iter()
        .map(|descriptor| descriptor.id)
        .collect();
    assert_eq!(ids, ["get", "set", "request_phase", "phase_cycle"]);
    assert!(scenarios::find("get").unwrap().supports(None));
    let phase = scenarios::find("request_phase").unwrap();
    assert!(!phase.supports(None));
    assert!(phase.supports(Some(&POTOK_UG405)));
    assert!(phase.supports(Some(&SWARCO)));

    let target = Target::new("bench.invalid").with_profile(&SWARCO);
    let invalid =
        Set::new(target.clone(), [SetItem::new(Address::named("stage"), SnmpValue::Gauge32(1))]);
    assert!(matches!(invalid.plan(), Err(PlanError::ReadOnly { position: 0, .. })));
    let invalid = Set::new(
        target.clone(),
        [SetItem::typed_text(
            Address::named("set_stage"),
            SnmpValueType::Integer,
            "2",
        )],
    );
    assert!(matches!(invalid.plan(), Err(PlanError::ValueType { position: 0, .. })));
    let invalid = RequestPhase::new(target.clone(), Stage::new(0));
    assert!(matches!(invalid.plan(), Err(PlanError::Phase { position: 0, .. })));
    let invalid = PhaseCycle::new(
        target,
        [
            PhaseStep {
                stage: Stage::new(2),
                duration: Duration::from_secs(1),
            },
            PhaseStep {
                stage: Stage::new(9),
                duration: Duration::from_secs(1),
            },
        ],
    );
    assert!(matches!(invalid.plan(), Err(PlanError::Phase { position: 1, .. })));
}

#[tokio::test]
async fn pending_numeric_utc_address_requires_a_source_for_scn() {
    let address = Address::Utc {
        base: SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3").unwrap(),
        index: UtcIndex::CURRENT,
    };
    let plan = Get::new(Target::new("bench.invalid"), [address])
        .plan()
        .unwrap();
    assert!(matches!(
        plan.prepare(&ReadSession::new("read")).await,
        Err(PrepareError::DiscoveryUnavailable)
    ));
}

#[tokio::test]
async fn potok_get_discovers_one_scn_then_decodes_both_named_objects() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = Target::new(agent.local_addr().unwrap()).with_profile(&POTOK_UG405);
    let plan = Get::new(target, [Address::named("stage"), Address::named("groups")])
        .plan()
        .unwrap();
    let session = ReadSession::new("read").with_timeout(Duration::from_secs(2));

    let (prepared, ()) = tokio::join!(plan.prepare(&session), discover_scn(&agent));
    let prepared = prepared.unwrap();
    assert_eq!(prepared.scn().unwrap().as_str(), "CO1");
    assert_eq!(prepared.oids()[0].to_string(), POTOK_STAGE);

    let replies = [
        Value::OctetString(vec![2].into()),
        Value::OctetString(vec![2, 3].into()),
    ];
    let (samples, ()) = tokio::join!(
        prepared.execute(),
        exchange(
            &agent,
            b"read",
            PduType::GetRequest,
            &[(POTOK_STAGE, Value::Null), (POTOK_GROUPS, Value::Null)],
            Some(&replies),
        ),
    );
    let samples = samples.unwrap();
    assert!(matches!(
        &samples[0].decoded,
        Some(Ok(BusinessValue::StageUg405 { number, .. })) if *number == Stage::new(2)
    ));
    assert!(matches!(&samples[1].decoded, Some(Ok(_))));
}

#[tokio::test]
async fn potok_set_prepares_with_read_community_and_writes_only_during_execution() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = Target::new(agent.local_addr().unwrap()).with_profile(&POTOK_UG405);
    let plan = Set::new(target, [SetItem::profile_text(Address::named("set_stage"), "2")])
        .plan()
        .unwrap();
    assert!(plan.bindings()[0].0.pending_scn().is_some());
    let session = WriteSession::new("write")
        .with_read_community("read")
        .with_timeout(Duration::from_secs(2));
    let (prepared, ()) = tokio::join!(plan.prepare(&session), discover_scn(&agent));
    let mut prepared = prepared.unwrap();
    assert_eq!(prepared.bindings()[0].0.to_string(), POTOK_FORCE);

    let expected = [(POTOK_FORCE, Value::OctetString(vec![2].into()))];
    let (result, ()) = tokio::join!(
        prepared.execute(),
        exchange(&agent, b"write", PduType::SetRequest, &expected, None,),
    );
    result.unwrap();
}

#[tokio::test]
async fn potok_phase_uses_the_same_object_addresses_and_sends_one_set() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = Target::new(agent.local_addr().unwrap())
        .with_profile(&POTOK_UG405)
        .with_scn(Scn::from_str("CO1").unwrap());
    let plan = RequestPhase::new(target, Stage::new(2)).plan().unwrap();
    assert_eq!(
        plan.addresses()
            .map(|address| address.oid().unwrap().to_string())
            .collect::<Vec<_>>(),
        [POTOK_MODE, POTOK_TAKEOVER, POTOK_FORCE]
    );
    let mut prepared = plan.prepare(&WriteSession::new("write")).await.unwrap();

    let expected = [
        (POTOK_MODE, Value::Integer(3)),
        (POTOK_TAKEOVER, Value::Integer(1)),
        (POTOK_FORCE, Value::OctetString(vec![2].into())),
    ];
    let (result, ()) = tokio::join!(
        prepared.execute(),
        exchange(&agent, b"write", PduType::SetRequest, &expected, None),
    );
    assert_eq!(result.unwrap().stage, Stage::new(2));
}

#[tokio::test]
async fn swarco_cycle_uses_direct_writes_and_waits_after_the_final_acknowledgement() {
    let agent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = Target::new(agent.local_addr().unwrap()).with_profile(&SWARCO);
    let wait = Duration::from_millis(10);
    let plan = PhaseCycle::new(
        target,
        [
            PhaseStep {
                stage: Stage::new(2),
                duration: wait,
            },
            PhaseStep {
                stage: Stage::new(8),
                duration: wait,
            },
        ],
    )
    .plan()
    .unwrap();
    let mut prepared = plan.prepare(&WriteSession::new("write")).await.unwrap();

    let started = Instant::now();
    let (result, last_ack) = tokio::join!(prepared.execute(), async {
        exchange(
            &agent,
            b"write",
            PduType::SetRequest,
            &[(SWARCO_COMMAND, Value::Gauge32(2))],
            None,
        )
        .await;
        exchange(
            &agent,
            b"write",
            PduType::SetRequest,
            &[(SWARCO_COMMAND, Value::Gauge32(1))],
            None,
        )
        .await;
        Instant::now()
    });
    result.unwrap();
    assert!(last_ack - started >= wait);
    assert!(Instant::now() - last_ack >= wait);
}

async fn discover_scn(agent: &UdpSocket) {
    exchange(
        agent,
        b"read",
        PduType::GetRequest,
        &[(SITE_ID, Value::Null)],
        Some(&[Value::OctetString(b"CO1".as_slice().into())]),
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
    if let Some(values) = values {
        assert_eq!(reply.varbinds.len(), values.len());
        for (binding, value) in reply.varbinds.iter_mut().zip(values) {
            binding.value = value.clone();
        }
    }
    let reply = CommunityMessage::new(message.version, message.community, reply);
    agent.send_to(&reply.encode(), peer).await.unwrap();
}
