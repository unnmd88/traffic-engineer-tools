use std::{fmt::Write as _, mem};

use chrono::{NaiveDateTime, TimeDelta};

const TIMESTAMP_LEN: usize = b"2026-05-14 04:45:32,976".len();
const TIMESTAMP_FORMAT: &str = "%Y-%m-%d %H:%M:%S,%3f";
const PREVIOUS_SET: &str = "since_prev_set:";
const PREVIOUS_CHANGE: &str = "since_prev_change:";

pub(super) fn timestamp_from_line(line: &[u8]) -> Option<NaiveDateTime> {
    let prefix = line.get(..TIMESTAMP_LEN)?;
    if line
        .get(TIMESTAMP_LEN)
        .is_some_and(|byte| !byte.is_ascii_whitespace())
    {
        return None;
    }
    let prefix = std::str::from_utf8(prefix).ok()?;
    NaiveDateTime::parse_from_str(prefix, TIMESTAMP_FORMAT).ok()
}

#[derive(Default)]
pub(super) struct StageHistory {
    pub(super) records: usize,
    last_set: Option<NaiveDateTime>,
    last_stage: Option<u32>,
    last_change: Option<NaiveDateTime>,
}

impl StageHistory {
    pub(super) fn observe_set(&mut self, timestamp: Option<NaiveDateTime>) -> Option<TimeDelta> {
        self.records += 1;
        let previous = mem::replace(&mut self.last_set, timestamp);
        elapsed_since(timestamp, previous)
    }

    pub(super) fn observe_stage(
        &mut self,
        stage: Option<u32>,
        timestamp: Option<NaiveDateTime>,
    ) -> Option<TimeDelta> {
        let elapsed = elapsed_since(timestamp, self.last_change);
        if let Some(stage) = stage
            && self
                .last_stage
                .replace(stage)
                .is_some_and(|last| last != stage)
        {
            self.last_change = timestamp;
        }
        elapsed
    }
}

fn elapsed_since(now: Option<NaiveDateTime>, previous: Option<NaiveDateTime>) -> Option<TimeDelta> {
    let elapsed = now? - previous?;
    (elapsed >= TimeDelta::zero()).then_some(elapsed)
}

pub(super) fn starts_with_interval(fields: &[u8]) -> bool {
    let Some(fields) = fields.strip_prefix(b" ") else {
        return false;
    };
    fields
        .split(|&byte| byte == b' ')
        .next()
        .is_some_and(|key| key == PREVIOUS_SET.as_bytes() || key == PREVIOUS_CHANGE.as_bytes())
}

pub(super) struct StageIntervals {
    pub(super) since_set: Option<TimeDelta>,
    pub(super) since_change: Option<TimeDelta>,
}

impl StageIntervals {
    pub(super) fn append_to(self, annotation: &mut String, existing: &[u8]) {
        let mut has_set = false;
        let mut has_change = false;
        let mut tokens = existing.trim_ascii_end().rsplit(|&byte| byte == b' ');
        while let (Some(value), Some(key)) = (tokens.next(), tokens.next()) {
            if !value.ends_with(b"s") {
                break;
            }
            if key == PREVIOUS_SET.as_bytes() {
                has_set = true;
            } else if key == PREVIOUS_CHANGE.as_bytes() {
                has_change = true;
            } else {
                break;
            }
        }

        for (key, interval, exists) in [
            (PREVIOUS_SET, self.since_set, has_set),
            (PREVIOUS_CHANGE, self.since_change, has_change),
        ] {
            if let Some(interval) = interval.filter(|_| !exists) {
                let millis = interval.num_milliseconds();
                let seconds = millis / 1000;
                let fraction = millis % 1000;
                write!(annotation, " {key} {seconds}.{fraction:03}s")
                    .expect("writing to a String cannot fail");
            }
        }
    }
}
