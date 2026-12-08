use chrono::{DateTime, Local};
use tools_core::{
    monitor::{
        OperationStatus, RunLimit, ScenarioDescription, ScenarioOutcome, TaskSnapshot, TaskStatus,
    },
    polling::{AttemptOutcome, PollDetails, PollOutcome},
    snmp::{
        BusinessValue, GroupStateDefinition, GroupStatePotokUg405, SnmpGetSample, SnmpValueType,
    },
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn format_snapshot(
    tasks: &[TaskSnapshot],
    started_at: DateTime<Local>,
    now: DateTime<Local>,
    width: usize,
) -> String {
    let width = width.max(1);
    let mut out = String::new();
    let uptime = (now - started_at).num_seconds().max(0);
    let active = tasks
        .iter()
        .filter(|task| task.status == TaskStatus::Active)
        .count();
    let completed = tasks
        .iter()
        .filter(|task| task.status == TaskStatus::Completed)
        .count();
    push_line(
        &mut out,
        &format!(
            "POLL | Uptime: {:02}:{:02}:{:02} | Tasks: {} | Active: {active} | Completed: {completed}",
            uptime / 3600,
            uptime / 60 % 60,
            uptime % 60,
            tasks.len(),
        ),
        width,
    );
    let separator = "-".repeat(width);
    out.push_str(&separator);
    out.push('\n');
    if tasks.is_empty() {
        push_line(&mut out, "No tasks", width);
    }
    for task in tasks {
        format_task(&mut out, task, now, width);
        out.push_str(&separator);
        out.push('\n');
    }
    push_line(&mut out, "Ctrl+C: exit", width);
    out
}

fn format_task(out: &mut String, task: &TaskSnapshot, now: DateTime<Local>, width: usize) {
    let description = &task.configuration.description;
    let (scenario, target, profile) = match &description.scenario {
        ScenarioDescription::SnmpGet {
            target, profile, ..
        } => ("SNMP GET", target.to_string(), profile.as_deref()),
        ScenarioDescription::SnmpSet {
            target, profile, ..
        } => ("SNMP SET", target.to_string(), profile.as_deref()),
        _ => ("Scenario", "-".to_string(), None),
    };
    push_line(
        out,
        &format!("[{}] {} | {target} | {scenario}", task.id, description.name),
        width,
    );
    let profile = profile.unwrap_or("none");
    push_line(out, &format!("State: {} | Profile: {profile}", task.status), width);
    if let Some(error) = &task.last_failure {
        push_line(out, &format!("Error: {error}"), width);
    }
    let runs = match task.run_limit {
        Some(RunLimit::Runs(limit)) => format!("{}/{limit}", task.completed_runs),
        Some(RunLimit::Unlimited) | None => task.completed_runs.to_string(),
    };
    push_line(
        out,
        &format!(
            "Runs: {runs} | Success: {} | Degraded: {} | Failed: {} | Failed in a row: {}",
            task.metrics.successful,
            task.metrics.degraded,
            task.metrics.failed,
            task.metrics.consecutive_failures,
        ),
        width,
    );
    let last = if task.metrics.executions == 0 {
        "n/a".to_string()
    } else {
        format!("{}ms", task.metrics.current_duration.as_millis())
    };
    let min = task
        .metrics
        .min_duration
        .map_or_else(|| "n/a".to_string(), |duration| format!("{}ms", duration.as_millis()));
    let max = task
        .metrics
        .max_duration
        .map_or_else(|| "n/a".to_string(), |duration| format!("{}ms", duration.as_millis()));
    push_line(out, &format!("Duration: last {last} | min {min} | max {max}"), width);
    let Some(execution) = &task.result else {
        push_line(out, "Last result: No data", width);
        return;
    };
    let report = execution.report();
    let status = match report.status() {
        OperationStatus::Succeeded => "OK",
        OperationStatus::Degraded => "DEGRADED",
        OperationStatus::Failed => "FAILED",
        OperationStatus::Cancelled => "CANCELLED",
        OperationStatus::Panicked => "PANICKED",
        _ => "UNKNOWN",
    };
    let finished_at = execution.finished_at().with_timezone(&Local);
    let age_ms = (now - finished_at).num_milliseconds().max(0);
    push_line(
        out,
        &format!(
            "Last result: {status} | {} | Age: {}.{}s",
            finished_at.format("%H:%M:%S%.3f"),
            age_ms / 1000,
            age_ms % 1000 / 100,
        ),
        width,
    );
    match report.detail() {
        Some(ScenarioOutcome::SnmpGet(response)) => {
            format_response(out, response, width);
            if let PollOutcome::Succeeded(samples) = &response.outcome {
                format_samples(out, samples, width);
            }
        }
        Some(ScenarioOutcome::SnmpSet(response)) => {
            format_response(out, response, width);
            if matches!(response.outcome, PollOutcome::Succeeded(_)) {
                push_line(out, "SET acknowledged", width);
            }
        }
        _ => {}
    }
}

fn format_response<T, E: std::fmt::Display>(
    out: &mut String,
    report: &PollDetails<T, E>,
    width: usize,
) {
    let status = match &report.outcome {
        PollOutcome::Succeeded(_) => "Reply received",
        PollOutcome::RetryLimitReached => "Retry limit reached",
        PollOutcome::NonRetryableFailure => "Non-retryable failure",
    };
    let attempts = report.attempt_count();
    push_line(out, &format!("{status} | Attempts: {attempts}"), width);
    for (index, attempt) in report.attempts.iter().enumerate().rev() {
        let message = match &attempt.outcome {
            AttemptOutcome::Succeeded => continue,
            AttemptOutcome::TimedOut => "Timeout".to_string(),
            AttemptOutcome::Failed { error, .. } => error.to_string(),
        };
        push_line(out, &format!("Last attempt error ({}/{attempts}): {message}", index + 1), width);
        break;
    }
}

fn format_samples(out: &mut String, samples: &[SnmpGetSample], width: usize) {
    if samples.is_empty() {
        push_line(out, "No values returned", width);
        return;
    }
    let name_width = samples
        .iter()
        .filter(|sample| {
            !matches!(
                sample.value,
                Some(
                    BusinessValue::GroupStatePotokUg405 { .. }
                        | BusinessValue::GroupStateSwarco { .. }
                )
            )
        })
        .map(|sample| sample_name(sample).width())
        .max()
        .unwrap_or(0)
        .min(width / 2);
    out.push('\n');
    for sample in samples {
        match &sample.value {
            Some(BusinessValue::GroupStatePotokUg405 { groups }) => {
                format_groups(out, sample, groups, width);
            }
            Some(BusinessValue::GroupStateSwarco { groups }) => {
                format_group_header(out, sample, groups.len(), width);
                for group in groups {
                    push_line(out, &format!("    {group}"), width);
                }
                out.push('\n');
            }
            value => {
                let name = sample_name(sample);
                let padding = " ".repeat(name_width.saturating_sub(name.width()));
                let value = match &sample.decode_error {
                    Some(error) => format!("decode error: {error}"),
                    None => value
                        .as_ref()
                        .map_or_else(|| "-".to_string(), ToString::to_string),
                };
                push_line(
                    out,
                    &format!(
                        "  {name}{padding}  {value} (raw: {}, {})",
                        sample.raw_value.as_string(),
                        SnmpValueType::from(&sample.raw_value),
                    ),
                    width,
                );
            }
        }
    }
}

fn sample_name(sample: &SnmpGetSample) -> String {
    sample
        .oid_name
        .clone()
        .unwrap_or_else(|| sample.oid.to_string())
}

fn format_group_header(out: &mut String, sample: &SnmpGetSample, count: usize, width: usize) {
    push_line(out, &format!("  {}: {count} groups", sample_name(sample)), width);
    push_line(
        out,
        &format!(
            "    Raw: {} ({})",
            sample.raw_value.as_string(),
            SnmpValueType::from(&sample.raw_value),
        ),
        width,
    );
}

fn format_groups(
    out: &mut String,
    sample: &SnmpGetSample,
    groups: &[GroupStatePotokUg405],
    width: usize,
) {
    out.push('\n');
    format_group_header(out, sample, groups.len(), width);
    push_line(out, "    Group: main/arrow (raw byte)", width);
    let mut sorted: Vec<_> = groups.iter().collect();
    sorted.sort_by_key(|group| group.num_group());
    for group in sorted {
        let (main, arrow) = group.state().map_or(("UNKNOWN", "UNKNOWN"), |state| {
            let (main, arrow) = state.split_state();
            (signal_name(main), signal_name(arrow))
        });
        push_line(
            out,
            &format!("    {:02}: {main}/{arrow} ({:02X})", group.num_group(), group.source_code()),
            width,
        );
    }
    out.push('\n');
}

fn signal_name(signal: &str) -> &str {
    match signal {
        GroupStateDefinition::RED_AMBER => "RED-YELLOW",
        GroupStateDefinition::GREEN_FLASH => "GREEN-FLASH",
        GroupStateDefinition::AMBER => "YELLOW",
        GroupStateDefinition::AMBER_FLASH => "YELLOW-FLASH",
        _ => signal,
    }
}

fn push_line(out: &mut String, text: &str, width: usize) {
    let mut escaped = String::new();
    for character in text.chars() {
        if character.is_control() && character != '\n' {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    for mut line in escaped.split('\n') {
        let indent_width = line
            .bytes()
            .take_while(|byte| *byte == b' ')
            .count()
            .min(width.saturating_sub(1));
        let indent = " ".repeat(indent_width);
        let content_width = width - indent_width;
        line = line.trim_start_matches(' ');
        while line.width() > content_width {
            let mut column = 0;
            let mut end = 0;
            let mut last_space = None;
            for (index, character) in line.char_indices() {
                let character_width = character.width().unwrap_or(0);
                if column + character_width > content_width && end > 0 {
                    break;
                }
                column += character_width;
                end = index + character.len_utf8();
                if character == ' ' && index > 0 {
                    last_space = Some(index);
                }
            }
            let (head, tail) = line.split_at(last_space.unwrap_or(end));
            out.push_str(&indent);
            out.push_str(head.trim_end());
            out.push('\n');
            line = tail.trim_start_matches(' ');
        }
        out.push_str(&indent);
        out.push_str(line);
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tools_core::snmp::{SnmpOid, SnmpValue};

    #[test]
    fn displays_each_potok_group_on_its_own_line_in_group_order() {
        let sample = SnmpGetSample {
            oid_name: Some("potokGroupStateFrom1To66".to_string()),
            oid: SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3.2.1").unwrap(),
            value: Some(BusinessValue::GroupStatePotokUg405 {
                groups: vec![
                    GroupStatePotokUg405::from_byte(3, 255),
                    GroupStatePotokUg405::from_byte(1, 7),
                    GroupStatePotokUg405::from_byte(2, 0),
                    GroupStatePotokUg405::from_byte(4, 10),
                    GroupStatePotokUg405::from_byte(5, 11),
                    GroupStatePotokUg405::from_byte(6, 6),
                ],
            }),
            raw_value: SnmpValue::OctetString(vec![7, 0, 255, 10, 11, 6]),
            decode_error: None,
        };
        let mut output = String::new();
        format_samples(&mut output, &[sample], 120);

        let expected = concat!(
            "    Raw: [07 00 FF 0A 0B 06] (OctetString)\n",
            "    Group: main/arrow (raw byte)\n",
            "    01: RED-YELLOW/GREEN (07)\n",
            "    02: OFF/OFF (00)\n",
            "    03: UNKNOWN/UNKNOWN (FF)\n",
            "    04: GREEN-FLASH/GREEN (0A)\n",
            "    05: YELLOW/GREEN (0B)\n",
            "    06: YELLOW-FLASH/OFF (06)\n",
        );
        assert!(output.contains(expected), "{output}");
    }
}
