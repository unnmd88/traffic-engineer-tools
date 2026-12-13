use std::time::Duration;

use serde_json::{Value, json};
use tools_core::{
    monitor::{
        EventData, Monitor, MonitorEvent, PollSchedule, RunLimit, ScenarioDescription,
        ScheduledScenario, SpecRevision, TaskConfig, TaskConfigurationSnapshot, TaskDescription,
    },
    polling::AttemptConfig,
    snmp::{
        BusinessValue, GetItemSpec, ScenarioSpec, SetItemSpec, SnmpValue, SnmpWriteAccess,
        UtcIndexSpec, ValueDecoder,
    },
};

const GET_COMMUNITY: &str = "get-secret-sentinel";
const SET_READ_COMMUNITY: &str = "set-read-secret-sentinel";
const SET_WRITE_COMMUNITY: &str = "set-write-secret-sentinel";

fn get_task(name: &str) -> TaskConfig {
    let mut request = ScenarioSpec::get(
        "[2001:db8::7]:1161",
        GET_COMMUNITY,
        [GetItemSpec {
            label: Some("phase".into()),
            ..GetItemSpec::new("stage")
        }],
    );
    request.target.profile = Some("potok_ug405".into());
    request.target.scn = Some("CO101".into());
    let scenario = ScheduledScenario::snmp(
        request.plan().unwrap(),
        PollSchedule::fixed_delay(Duration::from_secs(2)).unwrap(),
        AttemptConfig::try_new(Duration::from_millis(750), 2, Duration::from_millis(100)).unwrap(),
    )
    .unwrap();
    TaskConfig::try_new(name.to_string(), scenario, 4).unwrap()
}

fn set_task(name: &str) -> TaskConfig {
    let mut request = ScenarioSpec::set(
        "127.0.0.2:1162",
        SnmpWriteAccess::new(SET_WRITE_COMMUNITY).with_read_community(SET_READ_COMMUNITY),
        [
            SetItemSpec {
                label: Some("binary".into()),
                ..SetItemSpec::new("1.3.6.1.2.1.1.5.0", SnmpValue::OctetString(vec![0, 128, 255]))
            },
            SetItemSpec::profile_text("operation_mode", "3"),
        ],
    );
    request.target.profile = Some("potok_ug405".into());
    let scenario = ScheduledScenario::snmp(
        request.plan().unwrap(),
        PollSchedule::fixed_rate(Duration::from_millis(250)).unwrap(),
        AttemptConfig::try_new(Duration::from_millis(50), 1, Duration::ZERO).unwrap(),
    )
    .unwrap();
    TaskConfig::try_new(name.to_string(), scenario, 5).unwrap()
}

fn assert_no_credentials(record: &Value) {
    let text = serde_json::to_string(record).unwrap();
    for secret in [GET_COMMUNITY, SET_READ_COMMUNITY, SET_WRITE_COMMUNITY] {
        assert!(!text.contains(secret));
    }
    assert!(!text.contains("community"));
}

#[test]
fn monitor_accepts_a_plan_with_an_externally_supplied_scn() {
    let plan = ScenarioSpec::get(
        "127.0.0.1:1162",
        GET_COMMUNITY,
        [GetItemSpec::new("1.3.6.1.4.1.13267.3.2.5.1.1.3")
            .with_utc_index(UtcIndexSpec::at_utc(1, 0, 0))],
    )
    .plan()
    .unwrap()
    .with_scn(&"CO101".parse().unwrap())
    .unwrap();
    let scenario = ScheduledScenario::snmp(
        plan,
        PollSchedule::fixed_delay(Duration::from_secs(2)).unwrap(),
        AttemptConfig::try_new(Duration::from_secs(1), 0, Duration::ZERO).unwrap(),
    )
    .unwrap();
    let ScenarioDescription::SnmpGet {
        scn,
        discover_scn,
        oids,
        ..
    } = ScenarioDescription::from(&scenario)
    else {
        panic!("expected a GET scenario");
    };
    assert_eq!(scn.as_deref(), Some("CO101"));
    assert!(!discover_scn);
    assert_eq!(oids[0].utc_timestamp.as_deref(), Some("3602"));
}

#[test]
fn get_description_retains_object_ipv6_target_profile_and_execution_settings() {
    let config = get_task("read phase");
    let description = TaskDescription::from(&config);
    let record = serde_json::to_value(&description).unwrap();
    assert_eq!(
        record,
        json!({
            "name": "read phase",
            "deep_history": 4,
            "scenario": { "SnmpGet": {
                "target": "[2001:db8::7]:1161",
                "profile": "potok_ug405",
                "scn": "CO101",
                "oids": [{ "name": "phase", "oid": "stage" }],
                "schedule": { "FixedDelay": { "delay": { "secs": 2, "nanos": 0 } } },
                "attempt": {
                    "timeout": { "secs": 0, "nanos": 750000000 },
                    "retries": 2,
                    "retry_delay": { "secs": 0, "nanos": 100000000 }
                }
            } }
        })
    );
    assert_no_credentials(&record);
    let restored: TaskDescription = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(serde_json::to_value(restored).unwrap(), record);
    let mut legacy_record = record.clone();
    legacy_record["limit"] = json!(10);
    let legacy_get = legacy_record["scenario"]["SnmpGet"]
        .as_object_mut()
        .unwrap();
    legacy_get.remove("scn");
    let legacy_oid = legacy_get["oids"][0].as_object_mut().unwrap();
    legacy_oid.insert("oid".into(), json!("1.3.6.1.4.1.13267.3.2.5.1.1.3"));
    let restored: TaskDescription = serde_json::from_value(legacy_record).unwrap();
    let ScenarioDescription::SnmpGet { oids, scn, .. } = restored.scenario else {
        panic!("expected legacy GET description");
    };
    assert_eq!(scn, None);
    assert!(!oids[0].with_scn);
    assert_eq!(oids[0].oid, "1.3.6.1.4.1.13267.3.2.5.1.1.3");
}

#[test]
fn set_description_retains_explicit_and_profile_values_without_credentials() {
    let description = TaskDescription::from(&set_task("write value"));
    let record = serde_json::to_value(&description).unwrap();
    assert_no_credentials(&record);
    assert_eq!(
        record["scenario"]["SnmpSet"]["sets"][0]["value"],
        json!({
            "OctetString": [0, 128, 255]
        })
    );
    assert_eq!(
        record["scenario"]["SnmpSet"]["sets"][1]["value"],
        json!({ "profile_text": "3" })
    );
    let restored: TaskDescription = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(serde_json::to_value(&restored).unwrap(), record);
    let ScenarioDescription::SnmpSet {
        target,
        profile,
        sets,
        schedule,
        attempt,
        ..
    } = restored.scenario
    else {
        panic!("expected SET description");
    };
    assert_eq!(target, "127.0.0.2:1162");
    assert_eq!(profile.as_deref(), Some("potok_ug405"));
    assert_eq!(sets[0].oid, "1.3.6.1.2.1.1.5.0");
    assert!(!sets[0].with_scn);
    assert_eq!(schedule, PollSchedule::fixed_rate(Duration::from_millis(250)).unwrap());
    assert_eq!(attempt.retries(), 1);
}

#[tokio::test]
async fn queued_descriptions_keep_each_revision_after_consecutive_updates_and_removal() {
    let monitor = Monitor::new();
    let mut recorded = monitor.subscribe();
    let running = monitor.spawn();
    let handle = running.handle();
    let mut subscription = handle.subscribe_with_snapshot().await.unwrap();
    let configs = [get_task("initial"), set_task("updated"), get_task("final")];
    let expected: Vec<_> = configs
        .iter()
        .map(|config| serde_json::to_value(TaskDescription::from(config)).unwrap())
        .collect();

    let id = handle.register_task(configs[0].clone()).await.unwrap();
    let mut snapshots = vec![handle.get_snapshot().await.unwrap().tasks.remove(0)];
    for config in &configs[1..] {
        handle.update_task(id, config.clone()).await.unwrap();
        snapshots.push(handle.get_snapshot().await.unwrap().tasks.remove(0));
    }
    handle.remove_task(id).await.unwrap();
    assert!(handle.get_snapshot().await.unwrap().tasks.is_empty());

    let mut observed = Vec::new();
    for (index, expected) in expected.iter().enumerate() {
        let event = subscription.events.try_recv().unwrap();
        assert_eq!(event.metadata.task_id, id);
        assert_eq!(event.metadata.revision, SpecRevision::new(u64::try_from(index + 1).unwrap()));
        assert_eq!(
            event.metadata.seq,
            subscription.snapshot.next_seq + u64::try_from(index).unwrap()
        );
        let description = match &event.data {
            EventData::TaskRegistered(description) if index == 0 => description,
            EventData::TaskConfigurationChanged(description) if index > 0 => description,
            _ => panic!("unexpected configuration event"),
        };
        assert_eq!(serde_json::to_value(description).unwrap(), *expected);
        let snapshot = &snapshots[index];
        assert_eq!(snapshot.id, id);
        assert_eq!(snapshot.configuration.revision, event.metadata.revision);
        assert_eq!(serde_json::to_value(&snapshot.configuration.description).unwrap(), *expected);
        let configuration = serde_json::to_value(&snapshot.configuration).unwrap();
        assert_no_credentials(&configuration);
        let restored: TaskConfigurationSnapshot =
            serde_json::from_value(configuration.clone()).unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), configuration);
        let json = serde_json::to_value(&event).unwrap();
        assert_no_credentials(&json);
        observed.push(json);
    }
    let mut legacy_event = observed[0].clone();
    legacy_event["data"]["scenario"]["SnmpGet"]["profile"] = json!("PotokUg405");
    let restored: MonitorEvent = serde_json::from_value(legacy_event.clone()).unwrap();
    assert_eq!(serde_json::to_value(restored).unwrap(), legacy_event);

    let removed = subscription.events.try_recv().unwrap();
    assert!(matches!(removed.data, EventData::TaskRemoved));
    assert_eq!(removed.metadata.revision, SpecRevision::new(3));
    observed.push(serde_json::to_value(removed).unwrap());

    running.shutdown().await.unwrap();
    let mut saved = Vec::new();
    while let Ok(event) = recorded.try_recv() {
        saved.push(serde_json::to_value(event).unwrap());
    }
    assert_eq!(saved, observed);
}

#[test]
fn task_snapshot_describes_custom_requests_and_owns_its_configuration() {
    let request = ScenarioSpec::get(
        "[2001:db8::7]:1161",
        GET_COMMUNITY,
        [GetItemSpec {
            label: Some("custom".into()),
            decoder: ValueDecoder::Custom(|_| Ok(BusinessValue::Text("parsed".to_string()))),
            ..GetItemSpec::new("1.3.6.1.4.1.999.123.0")
        }],
    );
    let config = TaskConfig::try_new(
        "custom GET".to_string(),
        ScheduledScenario::snmp(
            request.plan().unwrap(),
            PollSchedule::fixed_delay(Duration::from_secs(2)).unwrap(),
            AttemptConfig::try_new(Duration::from_secs(1), 0, Duration::ZERO).unwrap(),
        )
        .unwrap(),
        4,
    )
    .unwrap();
    let mut monitor = Monitor::new();
    monitor.add_initial_task(config, RunLimit::Unlimited);
    let mut snapshot = monitor.subscribe_with_snapshot().snapshot.tasks.remove(0);
    let record = serde_json::to_value(&snapshot.configuration).unwrap();
    assert_no_credentials(&record);
    assert!(!record.to_string().contains("parser"));
    assert!(!format!("{snapshot:?}").contains(GET_COMMUNITY));
    let ScenarioDescription::SnmpGet { target, oids, .. } =
        &mut snapshot.configuration.description.scenario
    else {
        panic!("expected custom GET description");
    };
    assert_eq!(*target, "[2001:db8::7]:1161");
    assert_eq!(oids[0].name.as_deref(), Some("custom"));
    assert_eq!(oids[0].oid, "1.3.6.1.4.1.999.123.0");
    oids.clear();
    snapshot.configuration.description.name = "local edit".to_string();

    let fresh = monitor.subscribe_with_snapshot().snapshot.tasks.remove(0);
    assert_eq!(serde_json::to_value(fresh.configuration).unwrap(), record);
}
