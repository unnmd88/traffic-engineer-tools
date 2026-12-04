use std::net::SocketAddr;

use async_snmp::{ErrorStatus, Pdu, PduType, Value, message::CommunityMessage};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, watch},
    task::{JoinHandle, yield_now},
    time::{Duration, Instant, advance, timeout},
};

use super::*;
use crate::{
    monitor::{TaskProgress, channel::ChannelSender, task::TaskId},
    polling::{AttemptConfig, AttemptOutcome, PollDetails, PollOutcome},
    snmp::{
        RawSnmpOidItem, RawSnmpSetItem, SnmpGetSpec, SnmpSetSpec, SwarcoSignalState,
        business_value::BusinessValue, value::SnmpValue,
    },
};

struct Session {
    join: JoinHandle<ScenarioExit>,
    mode_tx: watch::Sender<RunMode>,
    reports: mpsc::UnboundedReceiver<ScenarioUpdate>,
    progress: Vec<TaskProgress>,
    operations: Vec<(crate::monitor::OperationContext, chrono::DateTime<chrono::Utc>)>,
}

impl Session {
    async fn next_update(&mut self) -> Option<UpdateData> {
        loop {
            let update = self.reports.recv().await?;
            assert_eq!(update.task_id, TaskId(7));
            assert_eq!(update.generation, Generation::first().next());
            match update.data {
                UpdateData::Progress(progress) => self.progress.push(progress),
                UpdateData::OperationStarted(operation) => {
                    let context = operation.context;
                    assert_eq!(context.generation, update.generation);
                    assert_eq!(context.revision, crate::monitor::SpecRevision::new(3));
                    assert_eq!(
                        context.operation_id.get(),
                        u64::try_from(self.operations.len()).unwrap()
                    );
                    self.operations.push((context, operation.started_at));
                }
                UpdateData::RunFinished(execution) => {
                    self.check_execution(&execution);
                    return Some(UpdateData::RunFinished(execution));
                }
                data => return Some(data),
            }
        }
    }

    fn check_execution(&self, execution: &ScenarioExecution) {
        let (context, started_at) = self.operations.last().unwrap();
        assert_eq!(&execution.context, context);
        assert_eq!(execution.report().started_at, *started_at);
    }

    async fn exit(&mut self) -> ScenarioExit {
        assert!(self.next_update().await.is_none());
        let exit = (&mut self.join).await.unwrap();
        if let ScenarioExit::Completed(Some(execution)) = &exit {
            self.check_execution(execution);
        }
        exit
    }

    fn drain_preparation(&mut self) {
        while let Ok(update) = self.reports.try_recv() {
            match update.data {
                UpdateData::Progress(progress) => self.progress.push(progress),
                _ => panic!("scenario became ready before SCN was provided"),
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Operation {
    Get,
    Set,
}

impl Operation {
    fn pdu_type(self) -> PduType {
        match self {
            Self::Get => PduType::GetRequest,
            Self::Set => PduType::SetRequest,
        }
    }
}

fn request(peer: &UdpSocket, profile: Option<&str>, oid: &str) -> SnmpGetSpec {
    SnmpGetSpec::from_raw(
        "127.0.0.1".to_string(),
        peer.local_addr().unwrap().port(),
        "public".to_string(),
        profile.map(str::to_string),
        vec![RawSnmpOidItem {
            name: None,
            oid: oid.to_string(),
        }],
    )
    .unwrap()
}

fn set_request(peer: &UdpSocket, profile: Option<&str>, community_r: Option<&str>) -> SnmpSetSpec {
    let (oid, value, value_type) = match profile {
        Some(_) => ("set_stage", "3", None),
        None => ("1.3.6.1.4.1.999.1.0", "42", Some("integer".to_string())),
    };
    SnmpSetSpec::from_raw(
        "127.0.0.1".to_string(),
        peer.local_addr().unwrap().port(),
        community_r.map(str::to_string),
        "private".to_string(),
        profile.map(str::to_string),
        vec![RawSnmpSetItem {
            name: None,
            oid: oid.to_string(),
            value: value.to_string(),
            value_type,
        }],
    )
    .unwrap()
}

fn attempt(retries: u8) -> AttemptConfig {
    AttemptConfig::try_new(Duration::from_secs(1), retries, Duration::from_secs(1)).unwrap()
}

fn get_scenario(request: SnmpGetSpec, retries: u8) -> ScenarioSpec {
    ScenarioSpec::SnmpGet(
        SnmpGetScenarioSpec::try_new(
            request,
            PollSchedule::FixedDelay {
                delay: Duration::from_secs(10),
            },
            attempt(retries),
        )
        .unwrap(),
    )
}

fn set_scenario(request: SnmpSetSpec, retries: u8) -> ScenarioSpec {
    ScenarioSpec::SnmpSet(
        SnmpSetScenarioSpec::try_new(
            request,
            PollSchedule::FixedDelay {
                delay: Duration::from_secs(10),
            },
            attempt(retries),
        )
        .unwrap(),
    )
}

fn spawn(scenario: ScenarioSpec) -> Session {
    spawn_with_budget(scenario, RunBudget::Unlimited)
}

fn spawn_with_budget(scenario: ScenarioSpec, budget: RunBudget) -> Session {
    let (report_tx, reports) = mpsc::unbounded_channel();
    let (mode_tx, mode_rx) = watch::channel(RunMode::Running);
    let join = tokio::spawn(execute(
        scenario,
        ScenarioContext {
            task_id: TaskId(7),
            generation: Generation::first().next(),
            revision: crate::monitor::SpecRevision::new(3),
        },
        budget,
        ScenarioChannels {
            reports: ChannelSender::for_test(report_tx),
            mode: mode_rx,
        },
        std::future::pending(),
    ));
    Session {
        join,
        mode_tx,
        reports,
        progress: Vec::new(),
        operations: Vec::new(),
    }
}

async fn start(operation: Operation, retries: u8) -> (Session, UdpSocket) {
    start_with_budget(operation, retries, RunBudget::Unlimited).await
}

async fn start_with_budget(
    operation: Operation,
    retries: u8,
    budget: RunBudget,
) -> (Session, UdpSocket) {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let scenario = match operation {
        Operation::Get => get_scenario(request(&peer, None, "1.3.6.1.2.1.1.1.0"), retries),
        Operation::Set => set_scenario(set_request(&peer, None, None), retries),
    };
    let mut session = spawn_with_budget(scenario, budget);
    let report = session.next_update().await.unwrap();
    assert!(matches!(report, UpdateData::Built));
    (session, peer)
}

async fn receive(peer: &UdpSocket) -> (CommunityMessage, SocketAddr) {
    let mut packet = [0; 2048];
    let (size, source) = peer.recv_from(&mut packet).await.unwrap();
    let message = CommunityMessage::decode(packet[..size].to_vec().into()).unwrap();
    (message, source)
}

async fn reply(peer: &UdpSocket, message: CommunityMessage, source: SocketAddr, pdu: Pdu) {
    let response = CommunityMessage::new(message.version, message.community, pdu).encode();
    peer.send_to(&response, source).await.unwrap();
}

async fn stop(session: Session) {
    drop(session.mode_tx);
    timeout(Duration::from_secs(1), session.join)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn exhausted_budget_prevents_another_request_without_a_report_consumer() {
    for operation in [Operation::Get, Operation::Set] {
        let (mut session, peer) = start_with_budget(operation, 0, RunBudget::Remaining(1)).await;
        let (message, source) = receive(&peer).await;
        let response = message.pdu.standard().unwrap().to_response();
        reply(&peer, message, source, response).await;

        let mut packet = [0; 2048];
        assert!(
            timeout(Duration::from_secs(30), peer.recv_from(&mut packet))
                .await
                .is_err()
        );
        assert!(matches!(session.exit().await, ScenarioExit::Completed(Some(_))));
    }
}

#[tokio::test(start_paused = true)]
async fn waits_for_interval_before_first_request_and_after_execution() {
    for operation in [Operation::Get, Operation::Set] {
        let (mut session, peer) = start(operation, 0).await;
        let started_at = Instant::now();
        let (message, source) = receive(&peer).await;
        assert_eq!(started_at.elapsed(), Duration::from_secs(10));
        let pdu = message.pdu.standard().unwrap();
        assert_eq!(pdu.pdu_type, operation.pdu_type());
        if matches!(operation, Operation::Set) {
            assert_eq!(message.community.as_ref(), b"private");
            assert_eq!(pdu.varbinds[0].oid.to_string(), "1.3.6.1.4.1.999.1.0");
            assert_eq!(pdu.varbinds[0].value, Value::Integer(42));
        }
        let mut response = message.pdu.standard().unwrap().to_response();
        response.varbinds[0].value = Value::Integer(42);
        reply(&peer, message, source, response).await;

        let report = session.next_update().await.unwrap();
        let UpdateData::RunFinished(execution) = report else {
            panic!("expected execution report");
        };
        match (operation, execution.report().detail().unwrap()) {
            (
                Operation::Get,
                ScenarioOutcome::SnmpGet(PollDetails {
                    outcome: PollOutcome::Succeeded(payload),
                    attempts,
                    ..
                }),
            ) => {
                assert_eq!(attempts.len(), 1);
                assert_eq!(payload[0].oid.to_string(), "1.3.6.1.2.1.1.1.0");
                assert!(matches!(payload[0].raw_value, SnmpValue::Integer(42)));
            }
            (
                Operation::Set,
                ScenarioOutcome::SnmpSet(PollDetails {
                    outcome: PollOutcome::Succeeded(()),
                    attempts,
                    ..
                }),
            ) => {
                assert_eq!(attempts.len(), 1);
            }
            (_, outcome) => panic!("unexpected outcome: {outcome:?}"),
        }

        let finished_at = Instant::now();
        receive(&peer).await;
        assert_eq!(finished_at.elapsed(), Duration::from_secs(10));
        assert!(matches!(session.next_update().await, Some(UpdateData::RunFinished(_))));
        stop(session).await;
    }
}

#[tokio::test(start_paused = true)]
async fn pause_waits_for_all_attempts_and_resume_starts_a_new_interval() {
    for operation in [Operation::Get, Operation::Set] {
        let (mut session, peer) = start_with_budget(operation, 1, RunBudget::Remaining(2)).await;
        receive(&peer).await;
        session.mode_tx.send(RunMode::Paused).unwrap();
        receive(&peer).await;
        let UpdateData::RunFinished(execution) = session.next_update().await.unwrap() else {
            panic!("expected execution before pause");
        };
        assert!(execution.elapsed() >= Duration::from_secs(1));
        assert!(matches!(
            (operation, execution.report().detail().unwrap()),
            (
                Operation::Get,
                ScenarioOutcome::SnmpGet(PollDetails { outcome: PollOutcome::RetryLimitReached, attempts, .. })
            ) | (
                Operation::Set,
                ScenarioOutcome::SnmpSet(PollDetails { outcome: PollOutcome::RetryLimitReached, attempts, .. })
            ) if attempts.len() == 2
        ));
        assert!(matches!(session.next_update().await, Some(UpdateData::Paused)));
        advance(Duration::from_secs(100)).await;
        session.mode_tx.send(RunMode::Paused).unwrap();
        yield_now().await;
        assert!(session.reports.try_recv().is_err());
        let mut packet = [0; 2048];
        assert_eq!(peer.try_recv(&mut packet).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);

        let resumed_at = Instant::now();
        session.mode_tx.send(RunMode::Running).unwrap();
        assert!(matches!(session.next_update().await, Some(UpdateData::Resumed)));
        let (message, source) = receive(&peer).await;
        assert_eq!(resumed_at.elapsed(), Duration::from_secs(10));
        let response = message.pdu.standard().unwrap().to_response();
        reply(&peer, message, source, response).await;
        assert!(matches!(session.exit().await, ScenarioExit::Completed(Some(_))));
    }
}

#[tokio::test(start_paused = true)]
async fn resume_replaces_a_pause_requested_during_an_operation() {
    for operation in [Operation::Get, Operation::Set] {
        let (mut session, peer) = start_with_budget(operation, 0, RunBudget::Remaining(2)).await;
        let (message, source) = receive(&peer).await;
        session.mode_tx.send(RunMode::Paused).unwrap();
        session.mode_tx.send(RunMode::Running).unwrap();
        let response = message.pdu.standard().unwrap().to_response();
        reply(&peer, message, source, response).await;
        assert!(matches!(session.next_update().await, Some(UpdateData::RunFinished(_))));

        let (message, source) = timeout(Duration::from_secs(20), receive(&peer))
            .await
            .unwrap();
        let response = message.pdu.standard().unwrap().to_response();
        reply(&peer, message, source, response).await;
        assert!(matches!(session.exit().await, ScenarioExit::Completed(Some(_))));
    }
}

#[tokio::test(start_paused = true)]
async fn redundant_resume_does_not_postpone_request() {
    for operation in [Operation::Get, Operation::Set] {
        let (session, peer) = start(operation, 0).await;
        let started_at = Instant::now();
        for _ in 0..9 {
            advance(Duration::from_secs(1)).await;
            session.mode_tx.send(RunMode::Running).unwrap();
            yield_now().await;
        }
        receive(&peer).await;
        assert_eq!(started_at.elapsed(), Duration::from_secs(10));
        stop(session).await;
    }
}

#[tokio::test(start_paused = true)]
async fn closed_channels_end_active_and_paused_scenarios() {
    for operation in [Operation::Get, Operation::Set] {
        for paused in [false, true] {
            for close_reports in [false, true] {
                let (mut session, _peer) = start(operation, 0).await;
                if paused {
                    session.mode_tx.send(RunMode::Paused).unwrap();
                    assert!(matches!(session.next_update().await, Some(UpdateData::Paused)));
                }
                if close_reports {
                    drop(session.reports);
                } else {
                    drop(session.mode_tx);
                }
                timeout(Duration::from_secs(1), session.join)
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn resolves_scn_before_reporting_built() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut session = spawn(get_scenario(request(&peer, Some("potok_ug405"), "stage"), 0));
    let (message, source) = receive(&peer).await;
    session.drain_preparation();
    assert_eq!(
        session.progress.last().unwrap().message,
        "Reading SCN: selected OIDs require a site identifier"
    );
    let mut response = message.pdu.standard().unwrap().to_response();
    assert_eq!(response.varbinds[0].oid.to_string(), "1.3.6.1.4.1.13267.3.2.5.1.1.2.0");
    response.varbinds[0].value = Value::OctetString(b"CO1".as_slice().into());
    reply(&peer, message, source, response).await;
    assert!(matches!(session.next_update().await, Some(UpdateData::Built)));
    assert_eq!(
        session
            .progress
            .iter()
            .map(|progress| progress.message.as_str())
            .collect::<Vec<_>>(),
        [
            "Creating SNMP read client",
            "Reading SCN: selected OIDs require a site identifier",
            "Resolving OIDs"
        ]
    );
    let (message, source) = receive(&peer).await;
    let mut response = message.pdu.standard().unwrap().to_response();
    assert_eq!(
        response.varbinds[0].oid.to_string(),
        "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.3.67.79.49"
    );
    response.varbinds[0].value = Value::OctetString(vec![4].into());
    reply(&peer, message, source, response).await;
    let UpdateData::RunFinished(execution) = session.next_update().await.unwrap() else {
        panic!("expected execution report");
    };
    let ScenarioOutcome::SnmpGet(PollDetails {
        outcome: PollOutcome::Succeeded(payload),
        ..
    }) = execution.report().detail().unwrap()
    else {
        panic!("expected successful GET");
    };
    assert_eq!(payload[0].oid_name.as_deref(), Some("utcReplyGn"));
    assert!(matches!(payload[0].value, Some(BusinessValue::StageUg405 { .. })));
    stop(session).await;
}

#[tokio::test(start_paused = true)]
async fn peek_discovers_scn_from_getnext_oid_before_polling_stage() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut session = spawn_with_budget(
        get_scenario(request(&peer, Some("peek"), "stage"), 0),
        RunBudget::Remaining(1),
    );
    let (message, source) = receive(&peer).await;
    session.drain_preparation();
    let pdu = message.pdu.standard().unwrap();
    assert_eq!(pdu.pdu_type, PduType::GetNextRequest);
    assert_eq!(pdu.varbinds[0].oid.to_string(), "1.3.6.1.4.1.13267.3.2.5.1.1.3");
    let mut response = pdu.to_response();
    let instance = "1.3.6.1.4.1.13267.3.2.5.1.1.3.1.6.67.79.50.56.50.55";
    response.varbinds[0].oid = instance.parse().unwrap();
    response.varbinds[0].value = Value::OctetString(vec![1].into());
    reply(&peer, message, source, response).await;

    assert!(matches!(session.next_update().await, Some(UpdateData::Built)));
    let (message, source) = receive(&peer).await;
    let pdu = message.pdu.standard().unwrap();
    assert_eq!(pdu.pdu_type, PduType::GetRequest);
    assert_eq!(pdu.varbinds[0].oid.to_string(), instance);
    let mut response = pdu.to_response();
    response.varbinds[0].value = Value::OctetString(vec![1].into());
    reply(&peer, message, source, response).await;
    let ScenarioExit::Completed(Some(execution)) = session.exit().await else {
        panic!("expected a completed GET");
    };
    let Some(ScenarioOutcome::SnmpGet(PollDetails {
        outcome: PollOutcome::Succeeded(samples),
        ..
    })) = execution.report().detail()
    else {
        panic!("expected a successful stage sample");
    };
    assert!(matches!(
        &samples[0].value,
        Some(BusinessValue::StageUg405 { number, .. }) if *number == crate::stage::Stage::new(1)
    ));
}

#[tokio::test(start_paused = true)]
async fn peek_rejects_getnext_outside_the_column_or_with_a_malformed_index() {
    for (instance, reason) in [
        ("1.3.6.1.4.1.13267.3.2.5.1.1.30.1.1.65", "outside the column"),
        ("1.3.6.1.4.1.13267.3.2.5.1.1.3.1.2.65", "Invalid UTC index"),
    ] {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut session = spawn(get_scenario(request(&peer, Some("peek"), "stage"), 0));
        let (message, source) = receive(&peer).await;
        let mut response = message.pdu.standard().unwrap().to_response();
        response.varbinds[0].oid = instance.parse().unwrap();
        response.varbinds[0].value = Value::OctetString(vec![1].into());
        reply(&peer, message, source, response).await;
        assert!(matches!(
            session.exit().await,
            ScenarioExit::PreparationFailed(error)
                if matches!(*error, ScenarioBuildError::Snmp(
                    crate::snmp::SnmpError::ScnError { ref message, .. }
                ) if message.contains(reason))
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn swarco_group_state_get_decodes_each_response_byte() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut session = spawn(get_scenario(request(&peer, Some("swarco"), "group_state"), 0));
    assert!(matches!(session.next_update().await, Some(UpdateData::Built)));

    let (message, source) = receive(&peer).await;
    let mut response = message.pdu.standard().unwrap().to_response();
    assert_eq!(response.varbinds[0].oid.to_string(), "1.3.6.1.4.1.1618.3.5.2.1.6.0");
    let codes = [1, 13, 255, 34, 0, 6, 9, 5];
    response.varbinds[0].value = Value::OctetString(codes.to_vec().into());
    reply(&peer, message, source, response).await;

    let UpdateData::RunFinished(execution) = session.next_update().await.unwrap() else {
        panic!("expected execution report");
    };
    let ScenarioOutcome::SnmpGet(PollDetails {
        outcome: PollOutcome::Succeeded(samples),
        ..
    }) = execution.report().detail().unwrap()
    else {
        panic!("expected successful GET");
    };
    let [sample] = samples.as_slice() else {
        panic!("expected one SNMP sample");
    };
    assert_eq!(sample.oid_name.as_deref(), Some("swarcoUTCSignalGroupState"));
    assert!(matches!(&sample.raw_value, SnmpValue::OctetString(bytes) if bytes == &codes));

    let Some(BusinessValue::GroupStateSwarco { groups }) = &sample.value else {
        panic!("expected decoded Swarco group states");
    };
    let decoded: Vec<_> = groups
        .iter()
        .map(|group| (group.position(), group.source_code(), group.state()))
        .collect();
    assert_eq!(
        decoded,
        [
            (1, 1, SwarcoSignalState::MinimumGreen),
            (2, 13, SwarcoSignalState::Reserved),
            (3, 255, SwarcoSignalState::Unknown),
            (4, 34, SwarcoSignalState::Walk),
            (5, 0, SwarcoSignalState::RedYellow),
            (6, 6, SwarcoSignalState::Yellow),
            (7, 9, SwarcoSignalState::RedWithRequest),
            (8, 5, SwarcoSignalState::FlashingGreen),
        ]
    );
    assert_eq!(
        groups.iter().map(ToString::to_string).collect::<Vec<_>>(),
        [
            "01: GREEN minimumGreen (01)",
            "02: reserved (0D)",
            "03: unknown (FF)",
            "04: walk (22)",
            "05: RED+YELLOW redYellow (00)",
            "06: YELLOW yellow (06)",
            "07: RED redWithRequest (09)",
            "08: GREEN flashingGreen (05)",
        ]
    );
    stop(session).await;
}

#[tokio::test(start_paused = true)]
async fn failed_scn_resolution_ends_scenario_without_built() {
    for operation in [Operation::Get, Operation::Set] {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let scenario = match operation {
            Operation::Get => get_scenario(request(&peer, Some("potok_ug405"), "stage"), 0),
            Operation::Set => set_scenario(set_request(&peer, Some("potok_ug405"), None), 0),
        };
        let mut session = spawn(scenario);
        let (message, source) = receive(&peer).await;
        let mut response = message.pdu.standard().unwrap().to_response();
        response.varbinds[0].value = Value::Integer(42);
        reply(&peer, message, source, response).await;
        assert!(matches!(
            session.exit().await,
            ScenarioExit::PreparationFailed(error)
                if matches!(*error, ScenarioBuildError::Snmp(
                    crate::snmp::SnmpError::UnexpectedValueType { .. }
                ))
        ));
        assert_eq!(
            session.progress.last().unwrap().message,
            "Reading SCN: selected OIDs require a site identifier"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn device_rejection_finishes_one_run_and_preserves_all_attempts() {
    for operation in [Operation::Get, Operation::Set] {
        let (mut session, peer) = start(operation, 1).await;
        receive(&peer).await;
        let (message, source) = receive(&peer).await;
        let response = message
            .pdu
            .standard()
            .unwrap()
            .to_error_response(ErrorStatus::GenErr, 1);
        reply(&peer, message, source, response).await;
        let Some(UpdateData::RunFinished(execution)) = session.next_update().await else {
            panic!("expected a completed run with the rejected operation");
        };
        assert_eq!(execution.report().status(), crate::monitor::OperationStatus::Failed);
        let (attempts, finished_at, elapsed) = match execution.report().detail().unwrap() {
            ScenarioOutcome::SnmpGet(report) => {
                (&report.attempts, execution.finished_at(), execution.elapsed())
            }
            ScenarioOutcome::SnmpSet(report) => {
                (&report.attempts, execution.finished_at(), execution.elapsed())
            }
        };
        assert_eq!(execution.finished_at(), finished_at);
        assert_eq!(execution.elapsed(), elapsed);
        assert_eq!(attempts.len(), 2);
        assert!(matches!(
            attempts[0].outcome,
            AttemptOutcome::TimedOut
                | AttemptOutcome::Failed {
                    error: crate::snmp::SnmpError::Timeout { .. },
                    retryable: true
                }
        ));
        assert!(matches!(
            &attempts[1].outcome,
            AttemptOutcome::Failed {
                error: crate::snmp::SnmpError::Protocol { index: 1, .. },
                retryable: false
            }
        ));
        assert!(attempts[1].started_after >= attempts[0].elapsed + Duration::from_secs(1));
        let finished_at = Instant::now();
        let (message, source) = receive(&peer).await;
        assert_eq!(finished_at.elapsed(), Duration::from_secs(10));
        let response = message.pdu.standard().unwrap().to_response();
        reply(&peer, message, source, response).await;
        assert!(matches!(session.next_update().await, Some(UpdateData::RunFinished(_))));
        stop(session).await;
    }
}

#[tokio::test(start_paused = true)]
async fn parser_panic_is_reported_as_execution_panic() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = request(&peer, None, "1.3.6.1.2.1.1.1.0");
    let mut oids = spec.oids().to_vec();
    oids[0].parser = Some(|_| panic!("test parser panic"));
    let spec = SnmpGetSpec::new(
        SocketAddr::new(spec.host(), spec.port()),
        spec.community().clone(),
        spec.profile(),
        oids,
    );
    let mut session = spawn(get_scenario(spec, 0));
    assert!(matches!(session.next_update().await, Some(UpdateData::Built)));
    let (message, source) = receive(&peer).await;
    let response = message.pdu.standard().unwrap().to_response();
    reply(&peer, message, source, response).await;
    let ScenarioExit::Panicked {
        stage: PanicStage::Execution,
        reason,
    } = session.exit().await
    else {
        panic!("expected execution panic report");
    };
    assert_eq!(reason, "test parser panic");
}

#[tokio::test(start_paused = true)]
async fn set_resolves_scn_with_read_community_and_sends_with_write_community() {
    for community_r in [Some("public"), Some("private"), None] {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let scenario = set_scenario(set_request(&peer, Some("potok_ug405"), community_r), 0);
        let mut session = spawn(scenario);
        let (message, source) = receive(&peer).await;
        session.drain_preparation();
        assert_eq!(
            session.progress.last().unwrap().message,
            "Reading SCN: selected OIDs require a site identifier"
        );
        let read_transports = session
            .progress
            .iter()
            .filter(|progress| progress.message == "Creating SNMP read client")
            .count();
        let separate_read_client = community_r == Some("public");
        assert_eq!(read_transports, usize::from(separate_read_client));
        assert_eq!(message.community.as_ref(), community_r.unwrap_or("private").as_bytes());
        let mut response = message.pdu.standard().unwrap().to_response();
        assert_eq!(response.pdu_type, PduType::Response);
        assert_eq!(message.pdu.standard().unwrap().pdu_type, PduType::GetRequest);
        assert_eq!(response.varbinds[0].oid.to_string(), "1.3.6.1.4.1.13267.3.2.5.1.1.2.0");
        response.varbinds[0].value = Value::OctetString(b"CO1".as_slice().into());
        reply(&peer, message, source, response).await;
        assert!(matches!(session.next_update().await, Some(UpdateData::Built)));

        let built_at = Instant::now();
        assert_eq!(session.progress.first().unwrap().message, "Creating SNMP write client");
        assert_eq!(session.progress.last().unwrap().message, "Resolving OIDs");
        assert_eq!(session.progress.len(), 3 + usize::from(separate_read_client));
        let (message, source) = receive(&peer).await;
        assert_eq!(built_at.elapsed(), Duration::from_secs(10));
        assert_eq!(message.community.as_ref(), b"private");
        let pdu = message.pdu.standard().unwrap();
        assert_eq!(pdu.pdu_type, PduType::SetRequest);
        assert_eq!(pdu.varbinds[0].oid.to_string(), "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49");
        assert_eq!(pdu.varbinds[0].value, Value::OctetString(vec![4].into()));
        let response = pdu.to_response();
        reply(&peer, message, source, response).await;
        let UpdateData::RunFinished(execution) = session.next_update().await.unwrap() else {
            panic!("expected execution report");
        };
        assert!(matches!(
            execution.report().detail().unwrap(),
            ScenarioOutcome::SnmpSet(PollDetails {
                outcome: PollOutcome::Succeeded(()),
                ..
            })
        ));
        stop(session).await;
    }
}

#[tokio::test(start_paused = true)]
async fn set_preparation_with_scalar_oid_opens_only_the_write_client() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let request = SnmpSetSpec::from_raw(
        "127.0.0.1".into(),
        peer.local_addr().unwrap().port(),
        Some("public".into()),
        "private".into(),
        Some("swarco".into()),
        vec![RawSnmpSetItem {
            name: None,
            oid: "set_stage".into(),
            value: "3".into(),
            value_type: None,
        }],
    )
    .unwrap();
    let mut session = spawn_with_budget(set_scenario(request, 0), RunBudget::Remaining(1));
    assert!(matches!(session.next_update().await, Some(UpdateData::Built)));
    assert_eq!(
        session
            .progress
            .iter()
            .map(|progress| progress.message.as_str())
            .collect::<Vec<_>>(),
        ["Creating SNMP write client", "Resolving OIDs"]
    );

    let (message, source) = receive(&peer).await;
    let pdu = message.pdu.standard().unwrap();
    assert_eq!(message.community.as_ref(), b"private");
    assert_eq!(pdu.pdu_type, PduType::SetRequest);
    assert_eq!(
        pdu.varbinds[0].oid.to_string(),
        "1.3.6.1.4.1.1618.3.7.2.11.1.0"
    );
    let response = pdu.to_response();
    reply(&peer, message, source, response).await;
    assert!(matches!(
        session.exit().await,
        ScenarioExit::Completed(Some(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn scenario_clone_resolves_scn_independently_for_each_run() {
    for operation in [Operation::Get, Operation::Set] {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let scenario = match operation {
            Operation::Get => get_scenario(request(&peer, Some("potok_ug405"), "stage"), 0),
            Operation::Set => set_scenario(set_request(&peer, Some("potok_ug405"), None), 0),
        };
        for (scenario, scn, index) in [
            (scenario.clone(), "CO1", "1.3.67.79.49"),
            (scenario, "CO2", "1.3.67.79.50"),
        ] {
            let mut session = spawn_with_budget(scenario, RunBudget::Remaining(1));
            let (message, source) = receive(&peer).await;
            let mut response = message.pdu.standard().unwrap().to_response();
            response.varbinds[0].value = Value::OctetString(scn.as_bytes().to_vec().into());
            reply(&peer, message, source, response).await;
            assert!(matches!(session.next_update().await, Some(UpdateData::Built)));

            let (message, source) = receive(&peer).await;
            let pdu = message.pdu.standard().unwrap();
            assert_eq!(pdu.pdu_type, operation.pdu_type());
            let base_oid = match operation {
                Operation::Get => "1.3.6.1.4.1.13267.3.2.5.1.1.3",
                Operation::Set => "1.3.6.1.4.1.13267.3.2.4.2.1.5",
            };
            assert_eq!(pdu.varbinds[0].oid.to_string(), format!("{base_oid}.{index}"));
            let mut response = pdu.to_response();
            response.varbinds[0].value = Value::OctetString(vec![4].into());
            reply(&peer, message, source, response).await;
            assert!(matches!(session.exit().await, ScenarioExit::Completed(Some(_))));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn set_retries_after_timeout_and_stops_on_success() {
    let (mut session, peer) = start(Operation::Set, 2).await;
    receive(&peer).await;
    let (message, source) = receive(&peer).await;
    let response = message.pdu.standard().unwrap().to_response();
    reply(&peer, message, source, response).await;
    let UpdateData::RunFinished(execution) = session.next_update().await.unwrap() else {
        panic!("expected execution report");
    };
    let ScenarioOutcome::SnmpSet(PollDetails {
        outcome: PollOutcome::Succeeded(()),
        attempts,
        ..
    }) = execution.report().detail().unwrap()
    else {
        panic!("expected successful SET");
    };
    assert_eq!(attempts.len(), 2);
    assert!(matches!(
        attempts[0].outcome,
        AttemptOutcome::TimedOut
            | AttemptOutcome::Failed {
                error: crate::snmp::SnmpError::Timeout { .. },
                retryable: true
            }
    ));
    assert!(matches!(attempts[1].outcome, AttemptOutcome::Succeeded));
    stop(session).await;
}

#[tokio::test(start_paused = true)]
async fn completed_nonfinal_operation_is_sent_before_stop_without_draining_reports() {
    for operation in [Operation::Get, Operation::Set] {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let spec = match operation {
            Operation::Get => get_scenario(request(&peer, None, "1.3.6.1.2.1.1.1.0"), 0),
            Operation::Set => set_scenario(set_request(&peer, None, None), 0),
        };
        let (tx, mut updates) = mpsc::unbounded_channel::<ScenarioUpdate>();
        let (_mode_tx, mode) = watch::channel(RunMode::Running);
        let (stop, cancelled) = tokio::sync::oneshot::channel::<()>();
        let context = ScenarioContext {
            task_id: TaskId(7),
            generation: Generation::first(),
            revision: crate::monitor::SpecRevision::new(1),
        };
        let run = execute(
            spec,
            context,
            RunBudget::Unlimited,
            ScenarioChannels {
                reports: ChannelSender::for_test(tx),
                mode,
            },
            async {
                cancelled.await.unwrap();
            },
        );
        tokio::pin!(run);
        timeout(Duration::from_secs(30), async {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut run => panic!("scenario exited during preparation"),
                    update = updates.recv() => {
                        if matches!(update.unwrap().data, UpdateData::Built) { break; }
                    }
                }
            }
        })
        .await
        .unwrap();
        advance(Duration::from_secs(11)).await;
        assert!(futures_util::poll!(&mut run).is_pending());
        assert_eq!(updates.len(), 1);
        advance(Duration::from_secs(2)).await;
        assert!(futures_util::poll!(&mut run).is_pending());
        assert_eq!(updates.len(), 2);
        stop.send(()).unwrap();
        let UpdateData::OperationStarted(started) = updates.try_recv().unwrap().data else {
            panic!("expected the operation start first");
        };

        assert!(matches!(
            timeout(Duration::from_secs(5), run)
                .await
                .expect("scenario stopped"),
            ScenarioExit::Cancelled
        ));
        let UpdateData::RunFinished(finished) = updates.try_recv().unwrap().data else {
            panic!("expected the completed operation before exit");
        };
        assert_eq!(finished.context, started.context);
        assert_eq!(finished.report().status(), crate::monitor::OperationStatus::Failed);
        assert!(updates.try_recv().is_err());
    }
}

fn scenario_with_panicking_parser(peer: &UdpSocket) -> ScenarioSpec {
    let spec = request(peer, None, "1.3.6.1.2.1.1.1.0");
    let mut oids = spec.oids().to_vec();
    oids[0].parser = Some(|value| {
        assert!(!matches!(value, SnmpValue::Integer(2)), "invalid sample");
        Ok(BusinessValue::Integer32(1))
    });
    let spec = SnmpGetSpec::new(peer.local_addr().unwrap(), spec.community().clone(), None, oids);
    get_scenario(spec, 0)
}

async fn reply_with_sample(peer: &UdpSocket, value: i32) {
    let (request, source) = timeout(Duration::from_secs(30), receive(peer))
        .await
        .unwrap();
    let mut response = request.pdu.standard().unwrap().to_response();
    response.varbinds[0].value = Value::Integer(value);
    reply(peer, request, source, response).await;
}

#[tokio::test(start_paused = true)]
async fn monitor_recovers_from_a_parser_panic_with_the_remaining_budget() {
    use crate::monitor::{
        EventData, Monitor, RunLimit, TaskConfig, TaskStatus, TaskTransitionCause,
    };

    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let config =
        TaskConfig::try_new("recovery".into(), scenario_with_panicking_parser(&peer), 1).unwrap();
    let mut monitor = Monitor::new();
    monitor.add_initial_task(config, RunLimit::Runs(2.try_into().unwrap()));
    let mut events = monitor.subscribe();
    let running = monitor.spawn();
    let handle = running.handle();

    for value in [1, 2, 3] {
        reply_with_sample(&peer, value).await;
    }
    let mut states = Vec::new();
    let mut results = Vec::new();
    let mut next_seq = 0;
    timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await.unwrap();
            assert_eq!(event.metadata.seq, next_seq);
            next_seq += 1;
            match event.data {
                EventData::TaskStateChanged(change) => {
                    states.push(change.current);
                    if change.current == TaskStatus::Restarting {
                        assert!(matches!(&change.cause, TaskTransitionCause::Failure(failure)
                            if matches!(failure.as_ref(), crate::monitor::ScenarioFailure::Panicked { stage: PanicStage::Execution, reason } if reason == "invalid sample")));
                        assert_eq!(change.restart.unwrap().attempt, 1);
                    }
                    if change.current == TaskStatus::Completed {
                        assert!(matches!(change.cause, TaskTransitionCause::LimitReached { limit: 2 }));
                        break;
                    }
                }
                EventData::OperationFinished(finish) => results.push(finish.context),
                _ => {}
            }
        }
    }).await.unwrap();
    assert_eq!(
        states,
        [
            TaskStatus::Preparing,
            TaskStatus::Active,
            TaskStatus::Restarting,
            TaskStatus::Preparing,
            TaskStatus::Active,
            TaskStatus::Completed
        ]
    );
    assert_eq!(results.len(), 2);
    assert_eq!(results[1].generation, results[0].generation.next());
    let view = handle.get_snapshot().await.unwrap().tasks.remove(0);
    assert_eq!(view.completed_runs, 2);
    assert_eq!(view.metrics.executions, 2);
    assert_eq!(view.metrics.successful, 2);
    assert!(view.last_failure.is_none());
    assert_eq!(view.result.unwrap().context, results[1]);
    assert_eq!(view.history[0].context, results[0]);
    running.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn monitor_restores_recovery_budget_after_progress_and_fails_on_third_panic() {
    use crate::monitor::{
        EventData, Monitor, RunLimit, ScenarioFailure, TaskConfig, TaskStatus, TaskTransitionCause,
    };

    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let config =
        TaskConfig::try_new("recovery".into(), scenario_with_panicking_parser(&peer), 1).unwrap();
    let mut monitor = Monitor::new();
    let id = monitor.add_initial_task(config.clone(), RunLimit::Runs(6.try_into().unwrap()));
    let mut events = monitor.subscribe();
    let running = monitor.spawn();
    let handle = running.handle();

    for value in [2, 2, 1, 1, 1, 2, 1, 2, 1, 2] {
        reply_with_sample(&peer, value).await;
    }

    let mut scheduled = Vec::new();
    let mut launched = Vec::new();
    timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await.unwrap();
            let EventData::TaskStateChanged(change) = event.data else {
                continue;
            };
            if let Some(plan) = change.restart {
                scheduled.push(plan.attempt);
            }
            if let TaskTransitionCause::RestartDue { attempt } = change.cause {
                launched.push(attempt);
            }
            if change.current == TaskStatus::Failed {
                assert!(change.restart.is_none());
                assert!(matches!(change.cause, TaskTransitionCause::Failure(failure)
                    if matches!(*failure, ScenarioFailure::Panicked {
                        stage: PanicStage::Execution, ref reason
                    } if reason == "invalid sample")));
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(scheduled, [1, 2, 1, 2]);
    assert_eq!(launched, scheduled);

    let view = handle.get_snapshot().await.unwrap().tasks.remove(0);
    assert_eq!(view.status, TaskStatus::Failed);
    assert_eq!(view.completed_runs, 5);
    assert!(matches!(view.last_failure, Some(ScenarioFailure::Panicked { .. })));

    handle.update_task(id, config).await.unwrap();
    handle
        .start_task(id, RunLimit::Runs(1.try_into().unwrap()))
        .await
        .unwrap();
    for value in [2, 1] {
        reply_with_sample(&peer, value).await;
    }
    timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await.unwrap();
            if matches!(event.data, EventData::TaskStateChanged(change)
                if change.current == TaskStatus::Completed)
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    let view = handle.get_snapshot().await.unwrap().tasks.remove(0);
    assert_eq!(view.completed_runs, 1);
    assert!(view.last_failure.is_none());
    running.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn pause_during_set_preserves_the_result_and_resumes_the_same_run() {
    use crate::monitor::{EventData, Monitor, RunLimit, TaskConfig, TaskStatus};

    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = set_scenario(set_request(&peer, None, None), 0);
    let config = TaskConfig::try_new("writer".into(), spec, 1).unwrap();
    let mut monitor = Monitor::new();
    let id = monitor.add_initial_task(config, RunLimit::Runs(2.try_into().unwrap()));
    let mut events = monitor.subscribe();
    let running = monitor.spawn();
    let handle = running.handle();
    let (message, source) = timeout(Duration::from_secs(30), receive(&peer))
        .await
        .unwrap();
    handle.pause_task(id).await.unwrap();
    assert_eq!(handle.get_snapshot().await.unwrap().tasks[0].status, TaskStatus::Active);
    let response = message.pdu.standard().unwrap().to_response();
    reply(&peer, message, source, response).await;
    async fn wait_state(
        events: &mut tokio::sync::broadcast::Receiver<crate::monitor::MonitorEvent>,
        state: TaskStatus,
    ) {
        timeout(Duration::from_secs(10), async {
            loop {
                if matches!(events.recv().await.unwrap().data, EventData::TaskStateChanged(change) if change.current == state) { return; }
            }
        }).await.unwrap()
    }
    wait_state(&mut events, TaskStatus::Paused).await;
    let paused = handle.get_snapshot().await.unwrap().tasks.remove(0);
    assert_eq!(paused.completed_runs, 1);
    advance(Duration::from_secs(50)).await;
    assert!(
        matches!(peer.try_recv(&mut [0; 2048]), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    handle.resume_task(id).await.unwrap();
    wait_state(&mut events, TaskStatus::Active).await;
    let (message, source) = timeout(Duration::from_secs(30), receive(&peer))
        .await
        .unwrap();
    let response = message.pdu.standard().unwrap().to_response();
    reply(&peer, message, source, response).await;
    wait_state(&mut events, TaskStatus::Completed).await;
    let completed = handle.get_snapshot().await.unwrap().tasks.remove(0);
    let first = paused.result.unwrap().context;
    let last = completed.result.unwrap().context;
    assert_eq!(first.generation, last.generation);
    assert_eq!(last.operation_id.get(), first.operation_id.get() + 1);
    assert_eq!(completed.metrics.successful, 2);
    running.shutdown().await.unwrap();
}
