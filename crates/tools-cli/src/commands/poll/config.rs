use std::{num::NonZeroU64, path::PathBuf, time::Duration};

use anyhow::Context;
use serde::{Deserialize, Deserializer};

use tools_core::{
    Scn,
    error::Error,
    monitor::{
        Monitor, PollSchedule, RawSnmpOidItem, RawSnmpSetItem, RunLimit, ScenarioSpec,
        SnmpGetScenarioSpec, SnmpGetSpec, SnmpSetScenarioSpec, SnmpSetSpec, TaskConfig,
    },
    polling::AttemptConfig,
};

/// DTO конфига (serde на границе CLI; сырые строки).
#[derive(Debug, Deserialize)]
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

#[derive(Debug, Deserialize)]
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

#[derive(Debug, Deserialize)]
#[serde(tag = "query_type", rename_all = "lowercase")]
enum QueryDto {
    SnmpGet(SnmpGetQueryDto),
    SnmpSet(SnmpSetQueryDto),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnmpGetQueryDto {
    #[serde(default)]
    profile: Option<String>,
    #[serde(default, deserialize_with = "deserialize_scn")]
    scn: Option<Scn>,
    host: String,
    #[serde(default = "default_snmp_port")]
    port: u16,
    community: String,
    oids: Vec<RawSnmpOidItem>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnmpSetQueryDto {
    #[serde(default)]
    profile: Option<String>,
    #[serde(default, deserialize_with = "deserialize_scn")]
    scn: Option<Scn>,
    host: String,
    #[serde(default = "default_snmp_port")]
    port: u16,
    community: String,
    #[serde(default)]
    community_r: Option<String>,
    oids: Vec<RawSnmpSetItem>,
}

const fn default_snmp_port() -> u16 {
    161
}

fn deserialize_scn<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Scn>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .as_deref()
        .map(Scn::from_str)
        .transpose()
        .map_err(|error| serde::de::Error::custom(format_args!("invalid scn ({error})")))
}

/// Загружает и валидирует задачи из YAML.
pub fn load_from_yaml(content: &str) -> anyhow::Result<PollConfig> {
    let de = serde_norway::Deserializer::from_str(content);
    let app_dto: AppConfigDto = serde_path_to_error::deserialize(de)?;
    let specs = app_dto
        .tasks
        .into_iter()
        .map(InitialTask::try_from)
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(PollConfig {
        history_sink: app_dto.history_sink,
        ordered_queue_capacity: app_dto.ordered_queue_capacity,
        tasks: specs,
    })
}

impl TryFrom<TaskConfigDto> for InitialTask {
    type Error = Error;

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

        let scenario = match dto.query {
            QueryDto::SnmpGet(q) => {
                let mut request =
                    SnmpGetSpec::from_raw(q.host, q.port, q.community, q.profile, q.oids)?;
                if let Some(scn) = q.scn {
                    request = request.with_scn(scn);
                }
                ScenarioSpec::SnmpGet(SnmpGetScenarioSpec::try_new(request, schedule, attempt)?)
            }
            QueryDto::SnmpSet(q) => {
                let mut request = SnmpSetSpec::from_raw(
                    q.host,
                    q.port,
                    q.community_r,
                    q.community,
                    q.profile,
                    q.oids,
                )?;
                if let Some(scn) = q.scn {
                    request = request.with_scn(scn);
                }
                ScenarioSpec::SnmpSet(SnmpSetScenarioSpec::try_new(request, schedule, attempt)?)
            }
        };

        Ok(Self {
            config: TaskConfig::try_new(dto.name, scenario, dto.deep_history.unwrap_or_default())?,
            limit,
        })
    }
}

#[cfg(test)]
mod tests {
    use tools_core::snmp::OidAddressing;

    use super::*;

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
      profile: potok_ug405
      host: 127.0.0.1
      port: 1161
      community: public
      oids:
        - oid: stage
        - oid: 1.3.6.1.4.1.32473.42
          addressing: with_scn
        - oid: operation_mode
          addressing: profile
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
      profile: potok_ug405
      host: 127.0.0.1
      port: 1162
      community: private
      community_r: public
      oids:
        - oid: 1.3.6.1.4.1.13267.3.2.4.2.1.5
          value: "3"
          addressing: exact
"#;

        let config = load_from_yaml(yaml).unwrap();
        assert!(config.history_sink.is_none());
        let specs = config.tasks;

        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].config.name(), "T-1");
        assert_eq!(specs[0].limit, RunLimit::Runs(NonZeroU64::new(100).unwrap()));
        let ScenarioSpec::SnmpGet(spec) = specs[0].config.scenario() else {
            panic!("expected SNMP GET scenario");
        };
        assert_eq!(spec.request().port(), 1161);
        assert!(spec.request().scn().is_none());
        assert_eq!(spec.request().oids()[0].addressing, OidAddressing::Profile);
        assert_eq!(spec.request().oids()[1].addressing, OidAddressing::WithScn);
        assert_eq!(spec.request().oids()[2].addressing, OidAddressing::Profile);
        assert_eq!(
            spec.schedule(),
            PollSchedule::FixedDelay {
                delay: Duration::from_secs(5)
            }
        );
        assert_eq!(specs[1].config.name(), "T-2");
        assert_eq!(specs[1].limit, RunLimit::Unlimited);
        let ScenarioSpec::SnmpSet(spec) = specs[1].config.scenario() else {
            panic!("expected SNMP SET scenario");
        };
        let request = spec.request();
        assert_eq!(
            spec.schedule(),
            PollSchedule::FixedRate {
                period: Duration::from_secs(5)
            }
        );
        assert_eq!(request.port(), 1162);
        assert!(request.scn().is_none());
        assert_eq!(request.community().as_str(), "private");
        assert_eq!(request.community_r().unwrap().as_str(), "public");
        assert_eq!(request.sets()[0].addressing, OidAddressing::Exact);
        assert!(matches!(
            &request.sets()[0].value,
            tools_core::snmp::SnmpValue::OctetString(bytes) if bytes == &[4]
        ));

        let without_ports = yaml
            .replace("      port: 1161\n", "")
            .replace("      port: 1162\n", "");
        let config = load_from_yaml(&without_ports).unwrap();
        assert_eq!(config.tasks.len(), 2);
        for task in config.tasks {
            assert_eq!(task.config.scenario().target(), "127.0.0.1:161");
        }
    }

    fn task_yaml(schedule: &str, interval: &str) -> String {
        format!(
            "tasks:\n  - name: test\n    interval: {interval}\n    schedule: {schedule}\n    limit: 0\n    attempt_config:\n      timeout: 1s\n      retries: 2\n      retry_delay: 1s\n    query:\n      query_type: snmpget\n      host: 127.0.0.1\n      port: 161\n      community: public\n      oids: []\n"
        )
    }

    #[test]
    fn yaml_supplies_scn_to_both_snmp_request_specs() {
        let yaml = task_yaml("fixed_rate", "1s").replace(
            "      oids: []",
            "      profile: potok_ug405\n      scn: CO101\n      oids: []",
        );
        let config = load_from_yaml(&yaml).unwrap();
        let ScenarioSpec::SnmpGet(spec) = config.tasks[0].config.scenario() else {
            panic!("expected SNMP GET scenario");
        };
        assert_eq!(spec.request().scn().map(Scn::as_str), Some("CO101"));

        let config =
            load_from_yaml(&yaml.replace("query_type: snmpget", "query_type: snmpset")).unwrap();
        let ScenarioSpec::SnmpSet(spec) = config.tasks[0].config.scenario() else {
            panic!("expected SNMP SET scenario");
        };
        assert_eq!(spec.request().scn().map(Scn::as_str), Some("CO101"));

        let error = load_from_yaml(&yaml.replace("scn: CO101", "scn: ''")).unwrap_err();
        assert!(error.to_string().contains("invalid scn (String is empty)"), "{error}");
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
            let ScenarioSpec::SnmpGet(spec) = tasks[0].config.scenario() else {
                panic!("expected SNMP GET scenario");
            };
            assert_eq!(spec.schedule(), expected);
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
                error.downcast_ref::<Error>(),
                Some(Error::ScenarioSpec(
                    tools_core::monitor::ScenarioSpecError::ScheduleDurationMustBePositive
                ))
            ));
        }
    }
}
