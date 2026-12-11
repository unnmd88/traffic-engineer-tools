use std::{net::SocketAddr, num::NonZeroU64, time::Duration};

use tools_core::{
    monitor::{
        EventData, EventMeta, ExecutionMetrics, Generation, Monitor, MonitorCommandError,
        MonitorConfigError, MonitorError, MonitorEvent, MonitorHandle, MonitorId, MonitorSnapshot,
        MonitorSubscription, PollSchedule, RunLimit, RunningMonitor, ScenarioDescription,
        ScenarioExecution, ScenarioKind, ScenarioSpecError, ScheduledScenario, SpecRevision,
        TaskConfig, TaskConfigurationSnapshot, TaskId, TaskSnapshot, TaskStatus,
    },
    polling::AttemptConfig,
    snmp::{Operation, PhaseStep, ScenarioSpec, SetItemSpec, SnmpValue, TargetSpec},
    stage::Stage,
};

fn task(name: &str, set: bool) -> TaskConfig {
    let schedule = PollSchedule::FixedDelay {
        delay: Duration::from_secs(1),
    };
    let attempt = AttemptConfig::try_new(Duration::from_millis(10), 0, Duration::ZERO).unwrap();
    let scenario = if set {
        let request = ScenarioSpec::set(
            "127.0.0.1:1161",
            "public",
            [SetItemSpec::new(
                "1.3.6.1.2.1.1.5.0",
                SnmpValue::OctetString(b"test".to_vec()),
            )],
        );
        ScheduledScenario::snmp(request.plan().unwrap(), schedule, attempt).unwrap()
    } else {
        let request = ScenarioSpec::get("127.0.0.1:1161", "public", ["1.3.6.1.2.1.1.1.0"]);
        ScheduledScenario::snmp(request.plan().unwrap(), schedule, attempt).unwrap()
    };
    TaskConfig::try_new(name.to_string(), scenario, 3).unwrap()
}

#[test]
fn prepared_monitor_exposes_configuration_and_snapshot_types() {
    let mut monitor = Monitor::new();
    assert!(monitor.add_initial_tasks([]).is_empty());
    assert_eq!(ScenarioKind::ALL, &[ScenarioKind::SnmpGet, ScenarioKind::SnmpSet]);
    let get = task("get", false);
    let set = task("set", true);
    assert_eq!(get.scenario().kind(), ScenarioKind::SnmpGet);
    assert_eq!(set.scenario().kind(), ScenarioKind::SnmpSet);
    let ids = monitor.add_initial_tasks([
        (get, RunLimit::Unlimited),
        (set, RunLimit::Runs(NonZeroU64::MIN)),
    ]);
    let id: &MonitorId = monitor.id();
    let subscription: MonitorSubscription = monitor.subscribe_with_snapshot();
    let snapshot: MonitorSnapshot = subscription.snapshot;
    assert_eq!(snapshot.monitor_id, *id);
    assert_eq!(snapshot.tasks.len(), 2);
    assert_eq!(ids.len(), snapshot.tasks.len());

    for (view, registered_id) in snapshot.tasks.iter().zip(ids) {
        let view: &TaskSnapshot = view;
        let configuration: &TaskConfigurationSnapshot = &view.configuration;
        let task_id: TaskId = view.id;
        let revision: SpecRevision = configuration.revision;
        let metrics: ExecutionMetrics = view.metrics;
        let history: &[ScenarioExecution] = &view.history;
        assert_eq!(task_id, registered_id);
        assert_eq!(revision, SpecRevision::new(1));
        assert_eq!(view.status, TaskStatus::Idle);
        assert_eq!(view.run_limit, None);
        assert_eq!(view.completed_runs, 0);
        assert_eq!(view.created_at, configuration.accepted_at);
        assert_eq!(view.created_at, view.updated_at);
        assert_eq!(metrics.executions, 0);
        assert!(view.last_failure.is_none());
        assert_eq!(metrics.consecutive_failures, 0);
        assert!(history.is_empty());
    }
    for (task, kind) in snapshot.tasks.iter().zip(ScenarioKind::ALL) {
        assert_eq!(task.configuration.description.scenario.kind(), *kind);
    }
}

#[test]
fn snmp_phase_plans_are_outside_the_monitor_catalog() {
    let target = TargetSpec {
        profile: Some("swarco".into()),
        ..TargetSpec::new("127.0.0.1")
    };
    let duration = Duration::from_secs(1);
    let schedule = PollSchedule::fixed_delay(duration).unwrap();
    let attempt = AttemptConfig::try_new(duration, 0, Duration::ZERO).unwrap();
    let stage = Stage::new(2);
    for operation in [
        Operation::RequestPhase {
            access: "write".into(),
            stage: stage.clone(),
        },
        Operation::PhaseCycle {
            access: "write".into(),
            steps: vec![PhaseStep { stage, duration }],
        },
    ] {
        let plan = ScenarioSpec {
            target: target.clone(),
            operation,
        }
        .plan()
        .unwrap();
        assert!(matches!(
            ScheduledScenario::snmp(plan, schedule, attempt),
            Err(ScenarioSpecError::UnsupportedSnmpOperation)
        ));
    }
}

#[test]
fn ordered_queue_capacity_is_validated_during_preparation() {
    let max = tokio::sync::Semaphore::MAX_PERMITS;
    for capacity in [0, max + 1] {
        assert!(matches!(
            Monitor::new().with_ordered_queue_capacity(capacity),
            Err(MonitorConfigError::InvalidOrderedQueueCapacity {
                capacity: rejected,
                max: supported,
            }) if rejected == capacity && supported == max
        ));
    }
    assert!(Monitor::new().with_ordered_queue_capacity(1).is_ok());
    assert!(Monitor::new().with_ordered_queue_capacity(max).is_ok());
}

#[tokio::test]
async fn handle_updates_configuration_and_publishes_public_events() {
    let running: RunningMonitor = Monitor::new().spawn();
    let handle: MonitorHandle = running.handle();
    let mut subscription = handle.subscribe_with_snapshot().await.unwrap();
    let id = handle.register_task(task("initial", false)).await.unwrap();
    let initial = handle.get_snapshot().await.unwrap().tasks.remove(0);
    let event: MonitorEvent = subscription.events.recv().await.unwrap();
    let metadata: EventMeta = event.metadata;
    assert_eq!(metadata.monitor_id, *handle.id());
    let generation: Generation = metadata.generation;
    assert_eq!(generation, Generation::first());
    assert_eq!(metadata.seq, subscription.snapshot.next_seq);
    assert_eq!(metadata.task_id, id);
    assert!(matches!(event.data, EventData::TaskRegistered(_)));

    handle.update_task(id, task("updated", true)).await.unwrap();
    let updated = handle.get_snapshot().await.unwrap().tasks.remove(0);
    let event = subscription.events.recv().await.unwrap();
    assert!(matches!(event.data, EventData::TaskConfigurationChanged(_)));
    assert_eq!(event.metadata.revision, initial.configuration.revision.next());
    assert_eq!(updated.configuration.revision, event.metadata.revision);
    assert_eq!(updated.configuration.description.name, "updated");
    assert!(matches!(
        updated.configuration.description.scenario,
        ScenarioDescription::SnmpSet { .. }
    ));
    assert_eq!(updated.created_at, initial.created_at);
    assert!(updated.configuration.accepted_at >= initial.configuration.accepted_at);
    assert_eq!(updated.updated_at, updated.configuration.accepted_at);

    handle.start_task(id, RunLimit::Unlimited).await.unwrap();
    assert!(matches!(
        handle.update_task(id, task("too early", false)).await,
        Err(MonitorCommandError::TaskUpdateWhileRunning { task_id, .. }) if task_id == id
    ));
    handle.stop_task(id).await.unwrap();
    handle
        .update_task(id, task("next run", false))
        .await
        .unwrap();
    let stopped = handle.get_snapshot().await.unwrap().tasks.remove(0);
    assert_eq!(stopped.id, id);
    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert_eq!(stopped.configuration.revision, updated.configuration.revision.next());

    handle.remove_task(id).await.unwrap();
    let error: MonitorCommandError = handle.remove_task(id).await.unwrap_err();
    assert!(matches!(error, MonitorCommandError::TaskNotFound(missing) if missing == id));
    let error: MonitorError = error.into();
    assert!(matches!(error, MonitorError::Command(_)));
    running.shutdown().await.unwrap();
    assert!(matches!(handle.get_snapshot().await, Err(MonitorCommandError::ChannelClosed)));
}

#[tokio::test(start_paused = true)]
async fn one_registered_task_can_start_again_with_a_different_limit() {
    use async_snmp::{Value, message::CommunityMessage};
    use tokio::{net::UdpSocket, time::timeout};
    use tools_core::monitor::TaskTransitionCause;

    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let request = ScenarioSpec::get(peer.local_addr().unwrap(), "public", ["1.3.6.1.2.1.1.1.0"]);
    let scenario = ScheduledScenario::snmp(
        request.plan().unwrap(),
        PollSchedule::fixed_delay(Duration::from_secs(1)).unwrap(),
        AttemptConfig::try_new(Duration::from_secs(1), 0, Duration::ZERO).unwrap(),
    )
    .unwrap();
    let running = Monitor::new().spawn();
    let handle = running.handle();
    let config = TaskConfig::try_new("get".to_string(), scenario, 3).unwrap();
    let id = handle.register_task(config.clone()).await.unwrap();
    let mut events = handle.subscribe();
    let mut previous_result = None;

    for count in [1, 2] {
        if let Some(context) = previous_result {
            handle.update_task(id, config.clone()).await.unwrap();
            let snapshot = handle.get_snapshot().await.unwrap();
            let updated = &snapshot.tasks[0];
            assert_eq!(updated.status, TaskStatus::Completed);
            assert_eq!(updated.configuration.revision, SpecRevision::new(count));
            assert_eq!(updated.result.as_ref().unwrap().context, context);
            assert!(matches!(
                events.recv().await.unwrap().data,
                EventData::TaskConfigurationChanged(_)
            ));
        }
        let limit = RunLimit::Runs(NonZeroU64::new(count).unwrap());
        handle.start_task(id, limit).await.unwrap();
        assert!(matches!(
            handle.start_task(id, RunLimit::Unlimited).await,
            Err(MonitorCommandError::TaskAlreadyRunning(running_id)) if running_id == id
        ));
        let event = events.recv().await.unwrap();
        assert!(matches!(event.data, EventData::TaskStateChanged(transition)
            if transition.current == TaskStatus::Preparing && transition.run_limit == Some(limit)));
        let view = handle.get_snapshot().await.unwrap().tasks.remove(0);
        assert_eq!(view.run_limit, Some(limit));
        assert_eq!(view.completed_runs, 0);
        assert_eq!(view.metrics, ExecutionMetrics::default());
        assert_eq!(view.result.as_ref().map(|result| result.context), previous_result);

        let ready = events.recv().await.unwrap();
        assert_eq!(ready.metadata.generation, event.metadata.generation);
        assert_eq!(ready.metadata.revision, SpecRevision::new(count));
        assert!(matches!(ready.data, EventData::TaskStateChanged(transition)
            if transition.previous == TaskStatus::Preparing
                && transition.current == TaskStatus::Active
                && matches!(transition.cause, TaskTransitionCause::ScenarioReady)));
        let first_operation = events.recv().await.unwrap();
        assert_eq!(first_operation.metadata.generation, ready.metadata.generation);
        assert!(matches!(first_operation.data, EventData::OperationStarted(operation)
            if operation.context.revision == ready.metadata.revision));

        for _ in 0..count {
            let mut bytes = [0; 2048];
            let (len, source) = timeout(Duration::from_secs(10), peer.recv_from(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            let request = CommunityMessage::decode(bytes[..len].to_vec().into()).unwrap();
            let mut response = request.pdu.standard().unwrap().to_response();
            response.varbinds[0].value = Value::OctetString(b"test device".to_vec().into());
            let message =
                CommunityMessage::new(request.version, request.community, response).encode();
            peer.send_to(&message, source).await.unwrap();
        }

        timeout(Duration::from_secs(10), async {
            loop {
                let event = events.recv().await.unwrap();
                if let EventData::TaskStateChanged(transition) = event.data
                    && transition.current == TaskStatus::Completed
                {
                    assert_eq!(event.metadata.task_id, id);
                    assert!(matches!(transition.cause, TaskTransitionCause::LimitReached { limit, .. } if limit == count));
                    break;
                }
            }
        }).await.unwrap();
        let completed = handle.get_snapshot().await.unwrap();
        let view = &completed.tasks[0];
        assert_eq!(view.completed_runs, count);
        assert_eq!(view.metrics.executions, count);
        assert_eq!(view.configuration.revision, SpecRevision::new(count));
        let result = view.result.as_ref().unwrap().context;
        assert_eq!(result.revision, view.configuration.revision);
        if let Some(context) = previous_result {
            assert_eq!(result.generation, context.generation.next());
            assert_eq!(view.history.last().unwrap().context, context);
        }
        previous_result = Some(result);
        handle.stop_task(id).await.unwrap();
        let after_stop = handle.get_snapshot().await.unwrap();
        assert_eq!(after_stop.tasks[0].status, TaskStatus::Completed);
        assert_eq!(after_stop.next_seq, completed.next_seq);
    }

    running.shutdown().await.unwrap();
}

fn task_requiring_scn(target: SocketAddr, attempt: AttemptConfig) -> TaskConfig {
    let mut request = ScenarioSpec::get(target, "public", ["stage"]);
    request.target.profile = Some("potok_ug405".into());
    let scenario = ScheduledScenario::snmp(
        request.plan().unwrap(),
        PollSchedule::FixedDelay {
            delay: Duration::from_secs(1),
        },
        attempt,
    )
    .unwrap();
    TaskConfig::try_new("prepare".to_string(), scenario, 3).unwrap()
}

#[tokio::test]
async fn add_and_start_task_returns_the_id_and_publishes_startup_before_scn_returns() {
    use tokio::{net::UdpSocket, time::timeout};

    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let attempt = AttemptConfig::try_new(Duration::from_secs(30), 0, Duration::ZERO).unwrap();
    let config = task_requiring_scn(peer.local_addr().unwrap(), attempt);
    let limit = RunLimit::Runs(NonZeroU64::MIN);
    let deadline = Duration::from_secs(5);
    let running = Monitor::new().spawn();
    let handle = running.handle();
    let mut events = handle.subscribe();

    let id = timeout(deadline, handle.add_and_start_task(config, limit))
        .await
        .unwrap()
        .unwrap();
    let registered = events.try_recv().unwrap();
    assert_eq!(registered.metadata.task_id, id);
    assert!(matches!(registered.data, EventData::TaskRegistered(_)));
    let preparing = events.try_recv().unwrap();
    assert_eq!(preparing.metadata.task_id, id);
    assert_eq!(preparing.metadata.seq, registered.metadata.seq + 1);
    assert!(matches!(preparing.data, EventData::TaskStateChanged(transition)
        if transition.previous == TaskStatus::Idle && transition.current == TaskStatus::Preparing
            && transition.run_limit == Some(limit)));

    let mut packet = [0; 2048];
    timeout(deadline, peer.recv_from(&mut packet))
        .await
        .unwrap()
        .unwrap();
    let snapshot = handle.get_snapshot().await.unwrap();
    assert_eq!(snapshot.tasks[0].id, id);
    assert_eq!(snapshot.tasks[0].status, TaskStatus::Preparing);

    timeout(deadline, handle.stop_task(id))
        .await
        .unwrap()
        .unwrap();
    let snapshot = handle.get_snapshot().await.unwrap();
    assert_eq!(snapshot.tasks[0].status, TaskStatus::Stopped);
    assert!(snapshot.tasks[0].result.is_none());
    running.shutdown().await.unwrap();
}

#[tokio::test]
async fn preparation_publishes_task_states_while_scn_discovery_stays_private() {
    use async_snmp::{Value, message::CommunityMessage};
    use tools_core::{
        monitor::{ScenarioBuildError, ScenarioFailure, TaskTransitionCause},
        snmp::SnmpError,
    };

    let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let attempt =
        AttemptConfig::try_new(Duration::from_secs(1), 3, Duration::from_millis(100)).unwrap();
    let config = task_requiring_scn(peer.local_addr().unwrap(), attempt);
    let mut monitor = Monitor::new();
    let id = monitor.add_initial_task(config, RunLimit::Runs(NonZeroU64::MIN));
    let mut recorded = monitor.subscribe();
    let mut events = monitor.subscribe();
    let monitor = monitor.with_ordered_queue_capacity(8192).unwrap();
    let running = monitor.spawn();
    let handle = running.handle();
    let registered = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(registered.metadata.task_id, id);
    assert!(matches!(registered.data, EventData::TaskRegistered(_)));
    let preparing = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(preparing.metadata.task_id, id);
    assert!(matches!(&preparing.data, EventData::TaskStateChanged(transition)
        if transition.current == TaskStatus::Preparing));
    let mut observed = vec![
        serde_json::to_value(registered).unwrap(),
        serde_json::to_value(preparing).unwrap(),
    ];

    let mut packet = [0; 2048];
    let (size, source) = tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut packet))
        .await
        .unwrap()
        .unwrap();
    let view = handle.get_snapshot().await.unwrap().tasks.remove(0);
    assert_eq!(view.status, TaskStatus::Preparing);
    assert_eq!(view.run_limit, Some(RunLimit::Runs(NonZeroU64::MIN)));
    assert_eq!(view.completed_runs, 0);
    assert_eq!(view.metrics.executions, 0);
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    let message = CommunityMessage::decode(packet[..size].to_vec().into()).unwrap();
    let mut response = message.pdu.standard().unwrap().to_response();
    response.varbinds[0].value = Value::Integer(42);
    let bytes = CommunityMessage::new(message.version, message.community, response).encode();
    peer.send_to(&bytes, source).await.unwrap();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        let failed = matches!(event.data, EventData::TaskStateChanged(ref transition)
            if transition.current == TaskStatus::Restarting);
        assert!(
            !matches!(event.data, EventData::TaskStateChanged(ref transition) if transition.current == TaskStatus::Active)
        );
        observed.push(serde_json::to_value(event).unwrap());
        if failed {
            break;
        }
    }
    let view = handle.get_snapshot().await.unwrap().tasks.remove(0);
    assert_eq!(view.status, TaskStatus::Restarting);
    assert_eq!(view.metrics.executions, 0);
    assert!(matches!(
        &view.last_transition.as_ref().unwrap().cause,
        TaskTransitionCause::Failure(failure)
            if matches!(failure.as_ref(), ScenarioFailure::Preparation(
                ScenarioBuildError::Snmp(SnmpError::ScnDiscovery { profile, reason, .. })
            ) if profile == "potok_ug405" && reason.contains("got Integer"))
    ));

    running.shutdown().await.unwrap();
    while let Ok(event) = events.try_recv() {
        observed.push(serde_json::to_value(event).unwrap());
    }
    let mut history = Vec::new();
    while let Ok(event) = recorded.try_recv() {
        let json = serde_json::to_value(event).unwrap();
        let restored: MonitorEvent = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), json);
        history.push(json);
    }
    assert_eq!(history, observed);
}

#[tokio::test]
async fn subscription_recovers_from_lag_during_concurrent_changes() {
    use tokio::sync::broadcast::error::RecvError;

    let running = Monitor::new()
        .with_ordered_queue_capacity(2)
        .unwrap()
        .spawn();
    let handle = running.handle();
    let first_config = task("first", false);
    let first = handle.register_task(first_config.clone()).await.unwrap();
    let mut slow = handle.subscribe_with_snapshot().await.unwrap();
    for _ in 0..1025 {
        handle
            .update_task(first, first_config.clone())
            .await
            .unwrap();
    }
    assert!(matches!(slow.events.recv().await, Err(RecvError::Lagged(_))));
    let (subscription, second) =
        tokio::join!(handle.subscribe_with_snapshot(), handle.register_task(task("second", true)),);
    let mut subscription = subscription.unwrap();
    let second = second.unwrap();
    assert_eq!(subscription.snapshot.tasks[0].configuration.revision, SpecRevision::new(1026));
    let mut seq = subscription.snapshot.next_seq;
    if !subscription
        .snapshot
        .tasks
        .iter()
        .any(|task| task.id == second)
    {
        let event = subscription.events.recv().await.unwrap();
        assert_eq!((event.metadata.seq, event.metadata.task_id), (seq, second));
        assert!(matches!(event.data, EventData::TaskRegistered(_)));
        seq += 1;
    }
    handle.remove_task(first).await.unwrap();
    let removed = subscription.events.recv().await.unwrap();
    assert_eq!((removed.metadata.seq, removed.metadata.task_id), (seq, first));
    assert!(matches!(removed.data, EventData::TaskRemoved));
    let snapshot = handle.get_snapshot().await.unwrap();
    assert_eq!(snapshot.next_seq, seq + 1);
    assert_eq!(snapshot.tasks.len(), 1);
    assert_eq!(snapshot.tasks[0].id, second);
    running.shutdown().await.unwrap();
    assert!(matches!(subscription.events.recv().await, Err(RecvError::Closed)));
}
