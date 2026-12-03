use std::collections::HashMap;

use chrono::{NaiveDateTime, TimeDelta};
use derive_more::Display;

use crate::Scn;

/// Statistics and diagnostics from one Potok SNMP agent log.
#[derive(Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SnmpAgentLogSummary {
    /// Number of input lines, including a final line without a newline.
    pub lines: usize,
    /// Number of `SET utcControlFn` records, including malformed ones.
    pub stage_records: usize,
    /// Record counts for each SCN decoded from a `SET utcControlFn` OID.
    pub scn_counts: HashMap<Scn, usize>,
    /// Timestamp range across all input lines with a recognized timestamp.
    pub period: Option<SnmpAgentLogPeriod>,
    /// Processing issues in input order.
    pub issues: Vec<SnmpAgentLogIssue>,
}

impl SnmpAgentLogSummary {
    pub(super) fn observe_timestamp(&mut self, timestamp: NaiveDateTime) {
        let period = self.period.get_or_insert(SnmpAgentLogPeriod {
            earliest: timestamp,
            latest: timestamp,
        });
        period.earliest = period.earliest.min(timestamp);
        period.latest = period.latest.max(timestamp);
    }

    pub(super) fn record_issue(&mut self, line: usize, kind: SnmpAgentLogIssueKind) {
        self.issues.push(SnmpAgentLogIssue { line, kind });
    }
}

/// Earliest and latest timestamps as recorded in the log, without a time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SnmpAgentLogPeriod {
    /// Earliest recognized timestamp.
    pub earliest: NaiveDateTime,
    /// Latest recognized timestamp.
    pub latest: NaiveDateTime,
}

impl SnmpAgentLogPeriod {
    /// Difference between the latest and earliest timestamps.
    pub fn duration(&self) -> TimeDelta {
        self.latest - self.earliest
    }
}

/// A recoverable issue in a stage record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SnmpAgentLogIssue {
    /// One-based input line number.
    pub line: usize,
    /// Reason the record could not be fully validated.
    pub kind: SnmpAgentLogIssueKind,
}

/// Kinds of issues reported while processing a Potok SNMP agent log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
#[non_exhaustive]
pub enum SnmpAgentLogIssueKind {
    /// The OID instance did not contain a valid UTC SCN index.
    #[display("invalid SCN")]
    InvalidScn,
    /// A v2 record contained malformed hex bytes.
    #[display("invalid hexstr")]
    InvalidHex,
    /// The raw bytes did not encode a single UG405 stage.
    #[display("invalid stage mask")]
    InvalidMask,
    /// The v2 hex bytes differed from the raw bytes.
    #[display("hexstr mismatch")]
    HexMismatch,
}
