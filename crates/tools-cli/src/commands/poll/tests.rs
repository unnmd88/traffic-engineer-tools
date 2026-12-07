use std::{num::NonZeroU64, time::Duration};

use chrono::Local;
use tools_core::{
    monitor::{Monitor, PollSchedule, RunLimit, ScenarioSpec, TaskConfig},
    polling::AttemptConfig,
    snmp::{
        SnmpGetItem, SnmpGetRequest, SnmpProfile, SnmpSetItem, SnmpSetRequest, SnmpTargetInput,
        SnmpValue, SnmpWriteAccessInput,
    },
};

use super::{compact, render};

#[tokio::test]
async fn both_renderers_display_task_configuration_and_run_limits() {
    let attempt =
        AttemptConfig::try_new(Duration::from_millis(750), 2, Duration::from_millis(100)).unwrap();
    let schedule = PollSchedule::fixed_delay(Duration::from_secs(2)).unwrap();
    let get = SnmpGetRequest::try_new(
        SnmpTargetInput {
            port: Some("1161".into()),
            profile: Some("potok_ug405".into()),
            ..SnmpTargetInput::new("2001:db8::7")
        },
        "get-secret-sentinel",
        [SnmpGetItem::new("1.3.6.1.4.1.999.123.0").with_name("phase-read")],
    )
    .unwrap();
    let set = SnmpSetRequest::try_new(
        SnmpTargetInput {
            port: Some("1162".into()),
            profile: Some("potok_ug405".into()),
            ..SnmpTargetInput::new("127.0.0.2")
        },
        SnmpWriteAccessInput::new("set-write-secret-sentinel")
            .with_read_community("set-read-secret-sentinel"),
        [
            SnmpSetItem::new("1.3.6.1.4.1.999.124.0", SnmpValue::Integer(7))
                .with_name("phase-write"),
        ],
    )
    .unwrap();
    let mut monitor = Monitor::new();
    monitor.add_initial_task(
        TaskConfig::try_new(
            "read phase".to_string(),
            ScenarioSpec::snmp_get(get, schedule, attempt).unwrap(),
            4,
        )
        .unwrap(),
        RunLimit::Runs(NonZeroU64::new(10).unwrap()),
    );
    monitor.add_initial_task(
        TaskConfig::try_new(
            "write phase".to_string(),
            ScenarioSpec::snmp_set(set, schedule, attempt).unwrap(),
            5,
        )
        .unwrap(),
        RunLimit::Runs(NonZeroU64::new(20).unwrap()),
    );
    let running = monitor.spawn();
    let snapshot = running.handle().get_snapshot().await.unwrap();
    let classic = render::format_snapshot(&snapshot.tasks);
    let now = Local::now();
    let compact = compact::format_snapshot(&snapshot.tasks, now, now, 160);

    for output in [&classic, &compact] {
        for expected in [
            "read phase",
            "write phase",
            "[2001:db8::7]:1161",
            "127.0.0.2:1162",
        ] {
            assert!(output.contains(expected), "missing {expected} in {output}");
        }
        assert!(!output.contains("secret-sentinel"));
    }
    for expected in [
        "Revision:",
        "Delay: 2s (fixed delay)",
        "retries: 2 timeout: 750ms retry_delay: 100ms",
        "phase-read",
        "1.3.6.1.4.1.999.123.0",
        "phase-write",
        "1.3.6.1.4.1.999.124.0",
        "= 7",
        "10 (10 left)",
        "20 (20 left)",
    ] {
        assert!(classic.contains(expected), "missing {expected} in {classic}");
    }
    for expected in [
        "SNMP GET",
        "SNMP SET",
        "Runs: 0/10",
        "Runs: 0/20",
        &format!("Profile: {}", SnmpProfile::PotokUg405),
    ] {
        assert!(compact.contains(expected), "missing {expected} in {compact}");
    }
    running.shutdown().await.unwrap();
}
