use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use tools_core::{
    snmp::{
        GetItemSpec, PhaseStep, ScenarioSpec, SetItemSpec, SnmpRequestOptions, SnmpWriteAccess,
        TargetSpec, UtcIndexSpec, ValueDecoder,
    },
    stage::Stage,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default, with = "humantime_serde")]
    timeout: Option<Duration>,
    scenario: SnmpScenario,
}

pub(super) fn load(
    content: &str,
    target_override: Option<&str>,
) -> Result<(ScenarioSpec, SnmpRequestOptions)> {
    let config: Config =
        serde_path_to_error::deserialize(serde_norway::Deserializer::from_str(content))?;
    let mut options = SnmpRequestOptions::default();
    if let Some(timeout) = config.timeout {
        ensure!(!timeout.is_zero(), "timeout must be positive");
        options.timeout = timeout;
    }
    Ok((config.scenario.into_spec(target_override)?, options))
}

#[derive(Deserialize)]
#[serde(tag = "query_type", rename_all = "snake_case", deny_unknown_fields)]
enum SnmpScenario {
    #[serde(rename = "snmpget")]
    SnmpGet {
        #[serde(default)]
        target: Target,
        community: String,
        oids: Vec<GetItem>,
    },
    #[serde(rename = "snmpset")]
    SnmpSet {
        #[serde(default)]
        target: Target,
        write_community: String,
        read_community: Option<String>,
        oids: Vec<SetItem>,
    },
    SnmpRequestPhase {
        target: Target,
        write_community: String,
        read_community: Option<String>,
        stage: Stage,
    },
    SnmpPhaseCycle {
        target: Target,
        write_community: String,
        read_community: Option<String>,
        steps: Vec<CycleStep>,
    },
}

impl SnmpScenario {
    fn into_spec(self, target_override: Option<&str>) -> Result<ScenarioSpec> {
        match self {
            Self::SnmpGet {
                target,
                community,
                oids,
            } => Ok(ScenarioSpec::get(target.into_spec(target_override)?, community, oids)),
            Self::SnmpSet {
                target,
                write_community,
                read_community,
                oids,
            } => Ok(ScenarioSpec::set(
                target.into_spec(target_override)?,
                write_access(write_community, read_community),
                oids.into_iter().map(SetItem::into_spec),
            )),
            Self::SnmpRequestPhase {
                target,
                write_community,
                read_community,
                stage,
            } => {
                let (target, profile) = target.into_profiled_spec(target_override)?;
                Ok(ScenarioSpec::request_phase(
                    target,
                    profile,
                    write_access(write_community, read_community),
                    stage,
                ))
            }
            Self::SnmpPhaseCycle {
                target,
                write_community,
                read_community,
                steps,
            } => {
                let (target, profile) = target.into_profiled_spec(target_override)?;
                Ok(ScenarioSpec::phase_cycle(
                    target,
                    profile,
                    write_access(write_community, read_community),
                    steps.into_iter().map(|step| PhaseStep {
                        stage: step.stage,
                        duration: step.duration,
                    }),
                ))
            }
        }
    }
}

fn write_access(write: String, read: Option<String>) -> SnmpWriteAccess {
    let access = SnmpWriteAccess::new(write);
    match read {
        Some(read) => access.with_read_community(read),
        None => access,
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    host: Option<String>,
    port: Option<Port>,
    profile: Option<String>,
    scn: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Port {
    Number(i64),
    Text(String),
}

impl Target {
    fn into_spec(self, target_override: Option<&str>) -> Result<TargetSpec> {
        let (host, port) = match target_override {
            Some(endpoint) => split_endpoint(endpoint)?,
            None => (
                self.host
                    .as_deref()
                    .context("scenario.target.host or --target is required")?,
                None,
            ),
        };
        let configured_port = self.port.map(|port| match port {
            Port::Number(number) => number.to_string(),
            Port::Text(text) => text,
        });
        let mut target = TargetSpec::from_host(host, port.or(configured_port.as_deref()))?;
        target.profile = self.profile;
        target.scn = self.scn;
        Ok(target)
    }

    fn into_profiled_spec(mut self, target_override: Option<&str>) -> Result<(TargetSpec, String)> {
        let profile = self
            .profile
            .take()
            .context("scenario.target.profile is required for phase scenarios")?;
        Ok((self.into_spec(target_override)?, profile))
    }
}

fn split_endpoint(endpoint: &str) -> Result<(&str, Option<&str>)> {
    let endpoint = endpoint.trim();
    if let Some(address) = endpoint.strip_prefix('[') {
        let (host, rest) = address
            .split_once(']')
            .context("expected a closing bracket in --target")?;
        ensure!(host.contains(':'), "brackets require an IPv6 address");
        let port = if rest.is_empty() {
            None
        } else {
            Some(
                rest.strip_prefix(':')
                    .context("expected a port after ']' in --target")?,
            )
        };
        return Ok((host, port));
    }
    match endpoint.split_once(':') {
        Some((host, port)) if !port.contains(':') => Ok((host, Some(port))),
        _ => Ok((endpoint, None)),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetItem {
    oid: String,
    name: Option<String>,
    #[serde(default)]
    with_scn: bool,
    #[serde(default)]
    raw_value: bool,
}

impl From<GetItem> for GetItemSpec {
    fn from(item: GetItem) -> Self {
        Self {
            oid: item.oid,
            label: item.name,
            utc_index: item.with_scn.then(UtcIndexSpec::current),
            decoder: if item.raw_value {
                ValueDecoder::Raw
            } else {
                ValueDecoder::Profile
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetItem {
    oid: String,
    name: Option<String>,
    value: String,
    value_type: Option<String>,
    #[serde(default)]
    with_scn: bool,
}

impl SetItem {
    fn into_spec(self) -> SetItemSpec {
        let mut item = match self.value_type {
            Some(syntax) => SetItemSpec::typed_text(self.oid, syntax, self.value),
            None => SetItemSpec::profile_text(self.oid, self.value),
        };
        item.label = self.name;
        item.utc_index = self.with_scn.then(UtcIndexSpec::current);
        item
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CycleStep {
    stage: Stage,
    #[serde(with = "humantime_serde")]
    duration: Duration,
}

#[cfg(test)]
mod tests {
    use tools_core::snmp::Operation;

    use super::*;

    #[test]
    fn target_override_replaces_the_address_and_preserves_scn() {
        let yaml = r#"
timeout: 750ms
scenario:
  query_type: snmpget
  target:
    host: controller.example
    port: 1162
    profile: potok_ug405
    scn: CO101
  community: public
  oids:
    - oid: stage
"#;
        for (target, endpoint) in [
            (None, "controller.example:1162"),
            (Some("127.0.0.1"), "127.0.0.1:1162"),
            (Some("::1"), "[::1]:1162"),
            (Some("[::1]:2162"), "[::1]:2162"),
        ] {
            let (spec, options) = load(yaml, target).unwrap();
            assert_eq!(options.timeout, Duration::from_millis(750));
            let plan = spec.plan().unwrap();
            assert!(!plan.needs_scn());
            assert_eq!(plan.target().to_string(), endpoint);
        }
    }

    #[test]
    fn host_can_come_from_the_flag_and_timeout_can_use_the_default() {
        let yaml = r#"
scenario:
  query_type: snmpget
  community: public
  oids:
    - oid: 1.3.6.1.2.1.1.1.0
"#;
        assert!(load(yaml, None).is_err());
        let (spec, options) = load(yaml, Some("127.0.0.1")).unwrap();
        assert_eq!(options.timeout, SnmpRequestOptions::default().timeout);
        assert_eq!(spec.plan().unwrap().target().to_string(), "127.0.0.1:161");

        assert!(load(yaml, Some("127.0.0.1:0")).is_err());
        assert!(load(&format!("timeout: 0s\n{yaml}"), Some("127.0.0.1")).is_err());
    }

    #[test]
    fn write_and_phase_inputs_use_the_public_planner() {
        let set = r#"
scenario:
  query_type: snmpset
  write_community: private
  oids:
    - oid: 1.3.6.1.2.1.1.5.0
      value: "61"
      value_type: octet_string
"#;
        let phase = r#"
scenario:
  query_type: snmp_request_phase
  target:
    profile: swarco
  write_community: private
  stage: 2
"#;
        let cycle = r#"
scenario:
  query_type: snmp_phase_cycle
  target:
    profile: swarco
  write_community: private
  steps:
    - stage: 2
      duration: 5s
"#;
        let load_and_plan = |yaml| {
            let (spec, _) = load(yaml, Some("127.0.0.1")).unwrap();
            spec.clone().plan().unwrap();
            spec.operation
        };
        assert!(matches!(load_and_plan(set), Operation::Set { .. }));
        assert!(matches!(load_and_plan(phase), Operation::RequestPhase { .. }));
        assert!(matches!(load_and_plan(cycle), Operation::PhaseCycle { .. }));
    }
}
