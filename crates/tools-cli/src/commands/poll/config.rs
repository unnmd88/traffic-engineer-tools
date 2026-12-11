use std::{num::NonZeroU64, path::PathBuf, time::Duration};

use anyhow::Context;
use serde::{Deserialize, Deserializer, de::Error};
use serde_norway::{Mapping, Value};

use tools_core::{
    monitor::{Monitor, PollSchedule, RunLimit, ScenarioSpecError, ScheduledScenario, TaskConfig},
    polling::AttemptConfig,
    snmp::{
        GetItemSpec, Operation, ScenarioError, ScenarioSpec, SetItemSpec, SnmpInputError,
        SnmpWriteAccess, TargetSpec, UtcIndexSpec, ValueDecoder,
    },
};

/// DTO конфига (serde на границе CLI; сырые строки).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppConfigDto {
    history_sink: Option<PathBuf>,
    ordered_queue_capacity: Option<usize>,
    tasks: Vec<TaskConfigDto>,
}

#[derive(Debug)]
pub struct PollConfig {
    history_sink: Option<PathBuf>,
    ordered_queue_capacity: Option<usize>,
    pub(super) tasks: Vec<InitialTask>,
}

impl PollConfig {
    pub(super) fn prepare_monitor(self) -> anyhow::Result<(Monitor, Option<PathBuf>)> {
        let mut monitor = Monitor::new();
        if let Some(capacity) = self.ordered_queue_capacity {
            monitor = monitor
                .with_ordered_queue_capacity(capacity)
                .context("invalid ordered_queue_capacity")?;
        }
        monitor.add_initial_tasks(self.tasks.into_iter().map(|task| (task.config, task.limit)));
        Ok((monitor, self.history_sink))
    }
}

#[derive(Debug)]
pub(super) struct InitialTask {
    pub(super) config: TaskConfig,
    limit: RunLimit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskConfigDto {
    name: String,
    #[serde(with = "humantime_serde")]
    interval: Duration,
    #[serde(default)]
    schedule: PollScheduleDto,
    limit: u64,
    #[serde(default)]
    deep_history: Option<u8>,
    attempt_config: AttemptPollTimingsDto,
    #[serde(deserialize_with = "deserialize_query")]
    query: QueryDto,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PollScheduleDto {
    FixedRate,
    #[default]
    FixedDelay,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptPollTimingsDto {
    #[serde(with = "humantime_serde")]
    timeout: Duration,
    retries: u8,
    #[serde(with = "humantime_serde")]
    retry_delay: Duration,
}

#[derive(Deserialize)]
#[serde(tag = "query_type", rename_all = "lowercase", deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "The write variant adds just one optional community to the common fields"
)]
enum QueryDto {
    SnmpGet {
        target: TargetDto,
        community: String,
        oids: Vec<GetItemDto>,
    },
    SnmpSet {
        target: TargetDto,
        #[serde(alias = "community")]
        write_community: String,
        #[serde(alias = "community_r")]
        read_community: Option<String>,
        oids: Vec<SetItemDto>,
    },
}

fn deserialize_query<'de, D: Deserializer<'de>>(deserializer: D) -> Result<QueryDto, D::Error> {
    let mut query = Mapping::deserialize(deserializer)?;
    let mut flat = Mapping::new();
    for key in ["host", "port", "profile", "scn"] {
        if let Some(value) = query.remove(key) {
            flat.insert(Value::from(key), value);
        }
    }

    if !flat.is_empty() {
        if query.contains_key("target") {
            return Err(D::Error::custom("use either query.target or flat target fields"));
        }
        query.insert(Value::from("target"), Value::Mapping(flat));
    }
    QueryDto::deserialize(Value::Mapping(query)).map_err(D::Error::custom)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetDto {
    host: String,
    #[serde(default, deserialize_with = "deserialize_port")]
    port: Option<String>,
    profile: Option<String>,
    scn: Option<String>,
}

fn deserialize_port<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let text = match Value::deserialize(deserializer)? {
        Value::String(value) => value,
        Value::Number(value) => value.to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Null => "null".into(),
        _ => return Err(D::Error::custom("expected a scalar for the SNMP port")),
    };
    Ok(Some(text))
}

impl TargetDto {
    fn into_spec(self) -> Result<TargetSpec, SnmpInputError> {
        let mut target = TargetSpec::from_host(self.host, self.port.as_deref())?;
        target.profile = self.profile;
        target.scn = self.scn;
        Ok(target)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetItemDto {
    oid: String,
    name: Option<String>,
    #[serde(default)]
    with_scn: bool,
    #[serde(default)]
    raw_value: bool,
}

impl GetItemDto {
    fn into_item(self) -> GetItemSpec {
        GetItemSpec {
            oid: self.oid,
            label: self.name,
            utc_index: self.with_scn.then(UtcIndexSpec::default),
            decoder: if self.raw_value {
                ValueDecoder::Raw
            } else {
                ValueDecoder::Profile
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetItemDto {
    oid: String,
    name: Option<String>,
    value: String,
    #[serde(alias = "syntax")]
    value_type: Option<String>,
    #[serde(default)]
    with_scn: bool,
}

impl SetItemDto {
    fn into_item(self) -> SetItemSpec {
        let mut item = match self.value_type {
            Some(syntax) => SetItemSpec::typed_text(self.oid, syntax, self.value),
            None => SetItemSpec::profile_text(self.oid, self.value),
        };
        item.label = self.name;
        item.utc_index = self.with_scn.then(UtcIndexSpec::default);
        item
    }
}

/// Загружает и валидирует задачи из YAML.
pub fn load_from_yaml(content: &str) -> anyhow::Result<PollConfig> {
    let de = serde_norway::Deserializer::from_str(content);
    let app_dto: AppConfigDto = serde_path_to_error::deserialize(de)?;
    let specs = app_dto
        .tasks
        .into_iter()
        .map(InitialTask::try_from)
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(PollConfig {
        history_sink: app_dto.history_sink,
        ordered_queue_capacity: app_dto.ordered_queue_capacity,
        tasks: specs,
    })
}

impl TryFrom<TaskConfigDto> for InitialTask {
    type Error = anyhow::Error;

    fn try_from(dto: TaskConfigDto) -> Result<Self, Self::Error> {
        let attempt = AttemptConfig::try_new(
            dto.attempt_config.timeout,
            dto.attempt_config.retries,
            dto.attempt_config.retry_delay,
        )?;
        let schedule = match dto.schedule {
            PollScheduleDto::FixedRate => PollSchedule::FixedRate {
                period: dto.interval,
            },
            PollScheduleDto::FixedDelay => PollSchedule::FixedDelay {
                delay: dto.interval,
            },
        };
        let limit = NonZeroU64::new(dto.limit).map_or(RunLimit::Unlimited, RunLimit::Runs);

        let request = match dto.query {
            QueryDto::SnmpGet {
                target,
                community,
                oids,
            } => ScenarioSpec {
                target: target.into_spec()?,
                operation: Operation::Get {
                    community: community.into(),
                    items: oids.into_iter().map(GetItemDto::into_item).collect(),
                },
            },
            QueryDto::SnmpSet {
                target,
                write_community,
                read_community,
                oids,
            } => {
                let mut access = SnmpWriteAccess::new(write_community);
                if let Some(read_community) = read_community {
                    access = access.with_read_community(read_community);
                }
                ScenarioSpec {
                    target: target.into_spec()?,
                    operation: Operation::Set {
                        access,
                        items: oids.into_iter().map(SetItemDto::into_item).collect(),
                    },
                }
            }
        };
        let plan = request.plan().map_err(|error| -> anyhow::Error {
            match error {
                ScenarioError::Input(error) => error.into(),
                error => error.into(),
            }
        })?;
        let scenario =
            ScheduledScenario::snmp(plan, schedule, attempt).map_err(|error| -> anyhow::Error {
                match error {
                    ScenarioSpecError::SnmpInput(error) => (*error).into(),
                    error => error.into(),
                }
            })?;

        Ok(Self {
            config: TaskConfig::try_new(dto.name, scenario, dto.deep_history.unwrap_or_default())?,
            limit,
        })
    }
}

#[cfg(test)]
mod tests {
    use tools_core::{monitor::ScenarioDescription, snmp::SnmpSetValue};

    use super::*;

    #[test]
    fn example_configs_use_the_raw_request_schema() {
        for yaml in [
            include_str!("../../../examples/poll.yaml"),
            include_str!("../../../examples/monitor-stend-potok.example.yaml"),
        ] {
            assert!(!load_from_yaml(yaml).unwrap().tasks.is_empty());
        }
    }

    #[test]
    fn history_sink_is_an_optional_path_in_the_application_config() {
        let config = load_from_yaml("history_sink: logs/history.jsonl\ntasks: []\n").unwrap();
        assert_eq!(config.history_sink, Some(PathBuf::from("logs/history.jsonl")));
        assert!(config.tasks.is_empty());
        assert!(load_from_yaml("history_sink: { file: history.jsonl }\ntasks: []\n").is_err());
        assert!(load_from_yaml("history_snik: history.jsonl\ntasks: []\n").is_err());
    }

    #[test]
    fn ordered_queue_capacity_is_optional_and_must_fit_the_channel() {
        let default = load_from_yaml("tasks: []\n").unwrap();
        assert_eq!(default.ordered_queue_capacity, None);
        assert!(default.prepare_monitor().is_ok());

        let custom = load_from_yaml("ordered_queue_capacity: 8192\ntasks: []\n").unwrap();
        assert_eq!(custom.ordered_queue_capacity, Some(8192));
        assert!(custom.prepare_monitor().is_ok());

        for capacity in [0, tokio::sync::Semaphore::MAX_PERMITS + 1] {
            let result =
                load_from_yaml(&format!("ordered_queue_capacity: {capacity}\ntasks: []\n"))
                    .unwrap()
                    .prepare_monitor();
            let Err(error) = result else {
                panic!("expected monitor preparation to reject {capacity}");
            };
            assert!(error.to_string().contains("ordered_queue_capacity"));
            assert!(
                error
                    .downcast_ref::<tools_core::monitor::MonitorConfigError>()
                    .is_some()
            );
        }
    }

    #[test]
    fn parses_yaml_into_validated_specs() {
        let yaml = r#"
tasks:
  - name: T-1
    interval: 5s
    limit: 100
    attempt_config:
      timeout: 1s
      retries: 2
      retry_delay: 200ms
    query:
      query_type: snmpget
      target:
        profile: potok_ug405
        host: 127.0.0.1
        port: 1161
      community: public
      oids:
        - oid: stage
        - oid: 1.3.6.1.4.1.32473.42
          with_scn: true
        - oid: operation_mode
        - oid: "1.3.6.1.4.1.13267.3.2.4.1"
  - name: T-2
    interval: 5s
    schedule: fixed_rate
    limit: 0
    attempt_config:
      timeout: 1s
      retries: 0
      retry_delay: 0s
    query:
      query_type: snmpset
      target:
        profile: potok_ug405
        host: 127.0.0.1
        port: 1162
      write_community: private
      read_community: public
      oids:
        - oid: 1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49
          value: "3"
"#;

        let config = load_from_yaml(yaml).unwrap();
        assert!(config.history_sink.is_none());
        let specs = config.tasks;

        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].config.name(), "T-1");
        assert_eq!(specs[0].limit, RunLimit::Runs(NonZeroU64::new(100).unwrap()));
        let ScenarioDescription::SnmpGet {
            target,
            discover_scn,
            oids,
            schedule,
            ..
        } = ScenarioDescription::from(specs[0].config.scenario())
        else {
            panic!("expected SNMP GET scenario");
        };
        assert_eq!(target, "127.0.0.1:1161");
        assert!(discover_scn);
        let oids: Vec<_> = oids
            .iter()
            .map(|item| (item.oid.as_str(), item.with_scn))
            .collect();
        assert_eq!(
            oids,
            [
                ("stage", false),
                ("1.3.6.1.4.1.32473.42", true),
                ("operation_mode", false),
                ("1.3.6.1.4.1.13267.3.2.4.1", false),
            ]
        );
        assert_eq!(
            schedule,
            PollSchedule::FixedDelay {
                delay: Duration::from_secs(5)
            }
        );
        assert_eq!(specs[1].config.name(), "T-2");
        assert_eq!(specs[1].limit, RunLimit::Unlimited);
        let ScenarioDescription::SnmpSet {
            target,
            scn,
            discover_scn,
            sets,
            schedule,
            ..
        } = ScenarioDescription::from(specs[1].config.scenario())
        else {
            panic!("expected SNMP SET scenario");
        };
        assert_eq!(
            schedule,
            PollSchedule::FixedRate {
                period: Duration::from_secs(5)
            }
        );
        assert_eq!(target, "127.0.0.1:1162");
        assert_eq!(scn, None);
        assert!(!discover_scn);
        let binding = &sets[0];
        assert_eq!(binding.oid, "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49");
        assert!(matches!(
            &binding.value,
            SnmpSetValue::ProfileText { profile_text } if profile_text == "3"
        ));
        let input: AppConfigDto = serde_norway::from_str(yaml).unwrap();
        let QueryDto::SnmpSet {
            write_community,
            read_community,
            ..
        } = &input.tasks[1].query
        else {
            panic!("expected SNMP SET request");
        };
        assert_eq!(write_community, "private");
        assert_eq!(read_community.as_deref(), Some("public"));

        let without_ports = yaml
            .replace("        port: 1161\n", "")
            .replace("        port: 1162\n", "");
        let config = load_from_yaml(&without_ports).unwrap();
        assert_eq!(config.tasks.len(), 2);
        for task in config.tasks {
            let description = ScenarioDescription::from(task.config.scenario());
            assert!(matches!(
                description,
                ScenarioDescription::SnmpGet { target, .. }
                    | ScenarioDescription::SnmpSet { target, .. }
                    if target == "127.0.0.1:161"
            ));
        }
    }

    fn task_yaml(schedule: &str, interval: &str) -> String {
        format!(
            "tasks:\n  - name: test\n    interval: {interval}\n    schedule: {schedule}\n    limit: 0\n    attempt_config:\n      timeout: 1s\n      retries: 2\n      retry_delay: 1s\n    query:\n      query_type: snmpget\n      target:\n        host: 127.0.0.1\n      community: public\n      oids:\n        - oid: 1.3.6.1.2.1.1.1.0\n"
        )
    }

    #[test]
    fn numeric_bases_are_used_as_given_for_get_and_set() {
        let get = task_yaml("fixed_rate", "1s")
            .replace(
                "        host: 127.0.0.1",
                "        host: 127.0.0.1\n        profile: potok_ug405",
            )
            .replace(
                "      oids:\n        - oid: 1.3.6.1.2.1.1.1.0",
                "      oids:\n        - oid: 1.3.6.1.4.1.13267.3.2.4.2.1.5",
            );
        let set = get
            .replace("query_type: snmpget", "query_type: snmpset")
            .replace("community: public", "write_community: private")
            + "          value: '01'\n          value_type: octet_string\n";
        let discovery = |yaml: &str| {
            let config = load_from_yaml(yaml).unwrap();
            match ScenarioDescription::from(config.tasks[0].config.scenario()) {
                ScenarioDescription::SnmpGet { discover_scn, .. }
                | ScenarioDescription::SnmpSet { discover_scn, .. } => discover_scn,
                _ => panic!("expected SNMP scenario"),
            }
        };
        for yaml in [get, set] {
            assert!(!discovery(&yaml));
            assert!(discovery(&format!("{yaml}          with_scn: true\n")));
            let obsolete = format!("{yaml}          addressing: profile\n");
            assert!(
                load_from_yaml(&obsolete)
                    .unwrap_err()
                    .to_string()
                    .contains("addressing")
            );
        }
    }

    #[test]
    fn flat_queries_follow_the_same_explicit_addressing_rules() {
        let yaml = task_yaml("fixed_rate", "1s")
            .replace(
                "      target:\n        host: 127.0.0.1",
                "      profile: potok_ug405\n      host: 127.0.0.1\n      port: 1162",
            )
            .replace(
                "      oids:\n        - oid: 1.3.6.1.2.1.1.1.0",
                "      oids:\n        - oid: .1.3.6.1.4.1.13267.3.2.5.1.1.3",
            );
        let config = load_from_yaml(&yaml).unwrap();
        let ScenarioDescription::SnmpGet {
            target,
            discover_scn,
            oids,
            ..
        } = ScenarioDescription::from(config.tasks[0].config.scenario())
        else {
            panic!("expected SNMP GET scenario");
        };
        assert_eq!(target, "127.0.0.1:1162");
        assert!(!discover_scn);
        assert!(!oids[0].with_scn);
        assert!(matches!(
            load_from_yaml(&yaml.replace("port: 1162", "port: 70000"))
                .unwrap_err()
                .downcast::<SnmpInputError>(),
            Ok(SnmpInputError::Target { field, .. }) if field == "port"
        ));

        let set = yaml
            .replace("query_type: snmpget", "query_type: snmpset")
            .replace("community: public", "community: private\n      community_r: public")
            .replace(".1.3.6.1.4.1.13267.3.2.5.1.1.3", "operation_mode")
            + "          value: '3'\n";
        let config = load_from_yaml(&set).unwrap();
        assert!(matches!(
            ScenarioDescription::from(config.tasks[0].config.scenario()),
            ScenarioDescription::SnmpSet { .. }
        ));
    }

    #[test]
    fn rejects_mixing_flat_and_nested_targets() {
        let yaml = task_yaml("fixed_rate", "1s")
            .replace("      target:", "      profile: potok_ug405\n      target:");
        assert!(
            load_from_yaml(&yaml)
                .unwrap_err()
                .to_string()
                .contains("either query.target or flat")
        );
    }

    #[test]
    fn yaml_passes_invalid_ports_to_core_validation() {
        for (yaml_port, input) in [("70000", "70000"), ("'snmp'", "snmp"), ("null", "null")] {
            let yaml = task_yaml("fixed_rate", "1s").replace(
                "        host: 127.0.0.1",
                &format!("        host: 127.0.0.1\n        port: {yaml_port}"),
            );
            let error = load_from_yaml(&yaml).unwrap_err();
            assert!(matches!(
                error.downcast_ref::<tools_core::snmp::SnmpInputError>(),
                Some(tools_core::snmp::SnmpInputError::Target { field, value: Some(port), .. })
                    if field == "port" && port == input
            ));
        }
    }

    #[test]
    fn yaml_supplies_scn_to_both_snmp_request_specs() {
        let yaml = task_yaml("fixed_rate", "1s").replace(
            "        host: 127.0.0.1",
            "        host: 127.0.0.1\n        profile: potok_ug405\n        scn: CO101",
        );
        let config = load_from_yaml(&yaml).unwrap();
        let ScenarioDescription::SnmpGet { scn, .. } =
            ScenarioDescription::from(config.tasks[0].config.scenario())
        else {
            panic!("expected SNMP GET scenario");
        };
        assert_eq!(scn.as_deref(), Some("CO101"));

        let set_yaml = yaml
            .replace("query_type: snmpget", "query_type: snmpset")
            .replace("community: public", "write_community: public")
            + "          value: '01'\n          value_type: octet_string\n";
        let config = load_from_yaml(&set_yaml).unwrap();
        let ScenarioDescription::SnmpSet { scn, .. } =
            ScenarioDescription::from(config.tasks[0].config.scenario())
        else {
            panic!("expected SNMP SET scenario");
        };
        assert_eq!(scn.as_deref(), Some("CO101"));

        let error = load_from_yaml(&yaml.replace("scn: CO101", "scn: ''")).unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<tools_core::snmp::SnmpInputError>(),
                Some(tools_core::snmp::SnmpInputError::Target { field, reason, .. })
                    if field == "scn" && reason == "String is empty"
            ),
            "{error}"
        );
    }

    #[test]
    fn accepts_both_schedules_with_an_interval_shorter_than_the_request_budget() {
        for (mode, expected) in [
            (
                "fixed_rate",
                PollSchedule::FixedRate {
                    period: Duration::from_millis(100),
                },
            ),
            (
                "fixed_delay",
                PollSchedule::FixedDelay {
                    delay: Duration::from_millis(100),
                },
            ),
        ] {
            let tasks = load_from_yaml(&task_yaml(mode, "100ms")).unwrap().tasks;
            let description = ScenarioDescription::from(tasks[0].config.scenario());
            assert!(matches!(
                description,
                ScenarioDescription::SnmpGet { schedule, .. } if schedule == expected
            ));
        }
    }

    #[test]
    fn rejects_unknown_schedules() {
        assert!(load_from_yaml(&task_yaml("unknown", "1s")).is_err());
    }

    #[test]
    fn rejects_zero_duration_in_both_schedules() {
        for mode in ["fixed_rate", "fixed_delay"] {
            let error = load_from_yaml(&task_yaml(mode, "0s")).unwrap_err();
            assert!(matches!(
                error.downcast_ref::<tools_core::monitor::ScenarioSpecError>(),
                Some(tools_core::monitor::ScenarioSpecError::ScheduleDurationMustBePositive)
            ));
        }
    }
}
