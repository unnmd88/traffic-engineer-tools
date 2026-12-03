use std::{
    io::{self, BufRead, Write},
    sync::Arc,
};

use memchr::memmem;
use thiserror::Error;

use crate::{
    Scn, ScnError,
    snmp::{
        ParseError, parsers::bit_mask_ug405::parse_utc_bitmask,
        registry::oids::UTC_CONTROL_FN_METADATA,
    },
    utils::encode_to_hex,
};

use super::summary::{SnmpAgentLogIssueKind, SnmpAgentLogSummary};

const UTC_CONTROL_FN: &[u8] = UTC_CONTROL_FN_METADATA.oid.as_bytes();
const SET_MARKER: &[u8] = b" - SET ";
const HEX_MARKER: &[u8] = b" hexstr:";
const ANNOTATION_SEPARATOR: &[u8] = b" |";

/// A Potok SNMP agent log could not be annotated.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum SnmpAgentLogError {
    /// Reading or writing the log failed.
    #[error(transparent)]
    Io(Arc<io::Error>),
    /// The OID instance did not contain a valid UTC SCN index.
    #[error("invalid SCN on line {line}: {source}")]
    InvalidScn {
        /// The one-based input line number.
        line: usize,
        /// The SCN decoding error.
        #[source]
        source: ScnError,
    },
    /// A v2 value contained invalid underscore-separated hex bytes.
    #[error("invalid hexstr on line {line}: {source}")]
    InvalidHex {
        /// The one-based input line number.
        line: usize,
        /// The hex decoding error.
        #[source]
        source: hex::FromHexError,
    },
    /// The bytes did not encode a single UG405 stage.
    #[error("invalid stage mask on line {line}: {source}")]
    InvalidMask {
        /// The one-based input line number.
        line: usize,
        /// The mask decoding error.
        #[source]
        source: Box<ParseError>,
    },
}

impl From<io::Error> for SnmpAgentLogError {
    fn from(error: io::Error) -> Self {
        Self::Io(Arc::new(error))
    }
}

/// Copies a Potok SNMP agent log, annotating each `SET utcControlFn` record.
///
/// Decodes the stage from the raw octets after the OID in both formats.
/// Adds `stage: N scn: "ID"` and supplies `hexstr:` for v1 records after ` | `.
/// V2 includes underscore-separated hex bytes for comparison. A difference
/// is appended as an `error:` on the same line. The original bytes and line
/// endings are preserved. Annotating a produced log again yields the same output.
///
/// # Errors
///
/// Stops at the first I/O error or invalid stage record other than a mismatch
/// reported inline. Earlier lines may already have been written. The caller
/// is responsible for flushing the output.
pub fn annotate_snmp_agent_log(
    input: impl BufRead,
    output: impl Write,
) -> Result<(), SnmpAgentLogError> {
    annotate_log(input, output, None)
}

/// Annotates a Potok SNMP agent log and summarizes it in a single pass.
///
/// The summary includes previously annotated records and accepts mixed v1 and
/// v2 input. Malformed stage records are copied as received and recorded in
/// the summary. Existing annotations and original line endings are preserved.
///
/// # Errors
/// Stops if reading or writing fails. Earlier lines may already have been
/// written. The caller is responsible for flushing the output.
pub fn process_snmp_agent_log(
    input: impl BufRead,
    output: impl Write,
) -> Result<SnmpAgentLogSummary, SnmpAgentLogError> {
    let mut summary = SnmpAgentLogSummary::default();
    annotate_log(input, output, Some(&mut summary))?;
    Ok(summary)
}

fn annotate_log(
    mut input: impl BufRead,
    mut output: impl Write,
    mut summary: Option<&mut SnmpAgentLogSummary>,
) -> Result<(), SnmpAgentLogError> {
    let mut buffer = Vec::new();
    let mut line = 0;
    while input.read_until(b'\n', &mut buffer)? != 0 {
        line += 1;
        let body = buffer
            .strip_suffix(b"\r\n")
            .or_else(|| buffer.strip_suffix(b"\n"))
            .unwrap_or(&buffer);
        if let Some(summary) = summary.as_deref_mut() {
            summary.lines = line;
            summary.observe_timestamp(body);
        }
        let annotation = stage_annotation(body, line, summary.as_deref_mut())?;
        output.write_all(body)?;
        if !annotation.is_empty() {
            output.write_all(ANNOTATION_SEPARATOR)?;
            output.write_all(annotation.as_bytes())?;
        }
        output.write_all(&buffer[body.len()..])?;
        buffer.clear();
    }
    Ok(())
}

fn stage_record(body: &[u8]) -> Option<(&[u8], &[u8])> {
    let set_start = memmem::find(body, SET_MARKER)?;
    let varbind = &body[set_start + SET_MARKER.len()..];
    let oid_end = memchr::memchr(b' ', varbind).unwrap_or(varbind.len());
    let (oid, value) = varbind.split_at(oid_end);
    let index = oid.strip_prefix(UTC_CONTROL_FN)?;
    if !index.is_empty() && !index.starts_with(b".") {
        return None;
    }
    Some((index, value))
}

fn annotation_start(value: &[u8]) -> Option<usize> {
    memmem::find_iter(value, ANNOTATION_SEPARATOR).find(|&start| {
        let fields = &value[start + ANNOTATION_SEPARATOR.len()..];
        if fields.starts_with(HEX_MARKER) {
            return memmem::find(fields, b" stage: ").is_some();
        }
        fields.starts_with(b" stage: ")
            || fields.starts_with(b" scn: ")
            || fields.starts_with(b" error: hexstr mismatch (")
    })
}

fn stage_annotation(
    body: &[u8],
    line: usize,
    mut summary: Option<&mut SnmpAgentLogSummary>,
) -> Result<String, SnmpAgentLogError> {
    let Some((index, value)) = stage_record(body) else {
        return Ok(String::new());
    };
    if let Some(summary) = summary.as_deref_mut() {
        summary.stage_records += 1;
    }
    let existing = annotation_start(value);
    if existing.is_some() && summary.is_none() {
        return Ok(String::new());
    }
    let original_value = &value[..existing.unwrap_or(value.len())];
    match decode_stage_annotation(body, line, index, original_value, summary.as_deref_mut()) {
        Ok(_) if existing.is_some() => Ok(String::new()),
        Ok(annotation) => Ok(annotation),
        Err(error) => {
            let Some(summary) = summary else {
                return Err(error);
            };
            let kind = match error {
                SnmpAgentLogError::InvalidScn { .. } => SnmpAgentLogIssueKind::InvalidScn,
                SnmpAgentLogError::InvalidHex { .. } => SnmpAgentLogIssueKind::InvalidHex,
                SnmpAgentLogError::InvalidMask { .. } => SnmpAgentLogIssueKind::InvalidMask,
                SnmpAgentLogError::Io(_) => return Err(error),
            };
            summary.record_issue(line, kind);
            Ok(String::new())
        }
    }
}

fn decode_stage_annotation(
    body: &[u8],
    line: usize,
    index: &[u8],
    value: &[u8],
    mut summary: Option<&mut SnmpAgentLogSummary>,
) -> Result<String, SnmpAgentLogError> {
    let scn = std::str::from_utf8(index)
        .map_err(|_| ScnError::InvalidFormat)
        .and_then(Scn::from_utc_index)
        .map_err(|source| SnmpAgentLogError::InvalidScn { line, source })?;
    if let Some(summary) = summary.as_deref_mut() {
        *summary.scn_counts.entry(scn.clone()).or_default() += 1;
    }
    let (value, hex_field) = match memmem::find(value, HEX_MARKER) {
        Some(start) => (&value[..start], Some(&value[start + HEX_MARKER.len()..])),
        None => (value, None),
    };
    // Remove only the OID separator. All remaining bytes belong to the mask.
    let mask = value.strip_prefix(b" ").unwrap_or_default();
    let validation = if let Some(hex) = hex_field {
        let expected = decode_hex_field(hex)
            .map_err(|source| SnmpAgentLogError::InvalidHex { line, source })?;
        compare_logged_value(mask, &expected)
    } else {
        String::new()
    };
    if !validation.is_empty()
        && let Some(summary) = summary
    {
        summary.record_issue(line, SnmpAgentLogIssueKind::HexMismatch);
    }
    let annotation = match parse_utc_bitmask(mask) {
        Ok(stage) => format!(" stage: {stage} scn: {:?}", scn.as_str()),
        Err(_) if !validation.is_empty() => format!(" scn: {:?}", scn.as_str()),
        Err(source) => {
            return Err(SnmpAgentLogError::InvalidMask {
                line,
                source: Box::new(source),
            });
        }
    };
    if hex_field.is_none() {
        let hex = encode_to_hex(mask).replace(' ', "_");
        return Ok(format!(" hexstr: {hex}{annotation}"));
    }
    if body.ends_with(annotation.as_bytes()) {
        return Ok(validation);
    }
    let annotation = annotation + &validation;
    if body.ends_with(annotation.as_bytes()) {
        return Ok(String::new());
    }
    Ok(annotation)
}

fn decode_hex_field(value: &[u8]) -> Result<Vec<u8>, hex::FromHexError> {
    let hex = value
        .trim_ascii_start()
        .split(u8::is_ascii_whitespace)
        .next()
        .unwrap_or_default();
    hex.split(|&byte| byte == b'_')
        .map(|pair| {
            let mut byte = [0];
            hex::decode_to_slice(pair, &mut byte)?;
            Ok(byte[0])
        })
        .collect()
}

fn compare_logged_value(logged: &[u8], expected: &[u8]) -> String {
    if logged == expected {
        return String::new();
    }
    let hex = encode_to_hex(expected).replace(' ', "_");
    let logged = if logged.is_empty() {
        "<empty>".to_owned()
    } else {
        encode_to_hex(logged).replace(' ', "_")
    };
    format!(" error: hexstr mismatch (hexstr={hex}, logged bytes={logged})")
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1_OID: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.6.67.79.48.48.53.52";
    const V2_OID: &str = "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.6.67.79.50.51.51.48";

    #[test]
    fn annotates_v1_raw_space_high_bit_and_zero_bytes() {
        let space = format!("2026-05-14 04:45:32,976 - SET {V1_OID}  ");
        let high_bit = format!("2026-05-14 04:46:13,037 - SET {V1_OID} ");
        let multi_byte = format!("2026-05-14 04:46:24,874 - SET {V1_OID} ");
        let input = [
            space.as_bytes(),
            b"\r\n",
            high_bit.as_bytes(),
            b"\x80\n",
            multi_byte.as_bytes(),
            b"\x01\x00\x00\n",
        ]
        .concat();
        let expected = [
            space.as_bytes(),
            b" | hexstr: 20 stage: 6 scn: \"CO0054\"\r\n",
            high_bit.as_bytes(),
            b"\x80 | hexstr: 80 stage: 8 scn: \"CO0054\"\n",
            multi_byte.as_bytes(),
            b"\x01\x00\x00 | hexstr: 01_00_00 stage: 17 scn: \"CO0054\"\n",
        ]
        .concat();

        let mut output = Vec::new();
        annotate_snmp_agent_log(input.as_slice(), &mut output).unwrap();
        assert_eq!(output, expected);

        let mut rerun = Vec::new();
        annotate_snmp_agent_log(output.as_slice(), &mut rerun).unwrap();
        assert_eq!(rerun, output);
    }

    #[test]
    fn reads_v2_hex_only_for_the_exact_stage_oid() {
        let other = "2026-11-25 11:36:34,028 - SET 1.3.6.1.4.1.13267.3.2.3.2.0 20261125113636Z hexstr: 32_30\n";
        let similar =
            format!("2026-11-25 11:36:19,792 - SET {}0.0 1 \n", UTC_CONTROL_FN_METADATA.oid);
        let trailing_zero =
            format!("2026-11-25 11:36:19,928 - SET {V2_OID} \x01\x00 hexstr: 01_00");
        let leading_zero = format!("2026-11-25 11:37:49,645 - SET {V2_OID} \x00\x01 hexstr: 00_01");
        let high_bit = format!("2026-11-25 11:38:03,907 - SET {V2_OID} ");
        let input = format!("{other}{similar}{trailing_zero}\n{leading_zero}\n{high_bit}");
        let input = [input.as_bytes(), b"\x80 hexstr: 80"].concat();
        let expected = format!(
            "{other}{similar}{trailing_zero} | stage: 9 scn: \"CO2330\"\n\
             {leading_zero} | stage: 1 scn: \"CO2330\"\n{high_bit}"
        );
        let expected = [
            expected.as_bytes(),
            b"\x80 hexstr: 80 | stage: 8 scn: \"CO2330\"",
        ]
        .concat();

        let mut output = Vec::new();
        annotate_snmp_agent_log(input.as_slice(), &mut output).unwrap();
        assert_eq!(output, expected);
    }

    #[test]
    fn appends_hex_mismatch_without_trimming_the_logged_bytes() {
        let mismatch = format!("2026-11-25 11:36:19,928 - SET {V2_OID} \x01  hexstr: 01_00");
        let missing_byte = format!("2026-11-25 11:37:49,645 - SET {V2_OID} \x01 hexstr: 01_00");
        let annotation = " scn: \"CO2330\"";
        let error = " error: hexstr mismatch (hexstr=01_00, logged bytes=01_20)";
        let matching = format!("2026-11-25 11:36:25,964 - SET {V2_OID} \x10 hexstr: 10");
        let input = format!("{mismatch}\r\n{mismatch}{annotation}\n{missing_byte}\n{matching}");
        let expected = format!(
            "{mismatch} |{annotation}{error}\r\n{mismatch}{annotation} |{error}\n\
             {missing_byte} | stage: 1{annotation} error: hexstr mismatch (hexstr=01_00, logged bytes=01)\n\
             {matching} | stage: 5 scn: \"CO2330\""
        );

        let mut output = Vec::new();
        annotate_snmp_agent_log(input.as_bytes(), &mut output).unwrap();
        assert_eq!(output, expected.as_bytes());

        let mut rerun = Vec::new();
        annotate_snmp_agent_log(output.as_slice(), &mut rerun).unwrap();
        assert_eq!(rerun, output);
    }

    #[test]
    fn computes_stage_from_raw_bytes_when_hex_differs() {
        let line = format!("2026-11-25 11:36:19,928 - SET {V2_OID} \x01 hexstr: 03");
        let expected = format!(
            "{line} | stage: 1 scn: \"CO2330\" error: hexstr mismatch (hexstr=03, logged bytes=01)"
        );

        let mut output = Vec::new();
        annotate_snmp_agent_log(line.as_bytes(), &mut output).unwrap();
        assert_eq!(output, expected.as_bytes());
    }

    #[test]
    fn reports_the_line_with_invalid_hex() {
        let input =
            format!("other line\n2026-11-25 11:36:19,928 - SET {V2_OID} \x01 hexstr: 01_g0\n");
        let mut output = Vec::new();

        let error = annotate_snmp_agent_log(input.as_bytes(), &mut output).unwrap_err();
        assert!(matches!(error, SnmpAgentLogError::InvalidHex { line: 2, .. }));
        assert_eq!(output, b"other line\n");
    }

    #[test]
    fn summarizes_mixed_logs_and_reuses_existing_annotations() {
        let annotated = format!("2026-11-25 11:36:20,000 - SET {V1_OID} ");
        let invalid_hex = format!("2026-11-25 11:36:21,000 - SET {V2_OID} \x01 hexstr: 01_g0\r\n");
        let earliest = "2026-11-25 11:36:19,000 - other record\n";
        let mismatch = format!("2026-11-25 11:36:23,025 - SET {V2_OID} \x01 hexstr: 03\n");
        let invalid_scn =
            format!("2026-11-25 11:36:22,000 - SET {}.bad \x01\n", UTC_CONTROL_FN_METADATA.oid);
        let invalid_mask = format!("2026-11-25 11:36:22,000 - SET {V1_OID} \x03");
        let annotated = [
            annotated.as_bytes(),
            b"\x80 | hexstr: 80 stage: 8 scn: \"CO0054\"\n",
        ]
        .concat();
        let input = [
            &annotated,
            invalid_hex.as_bytes(),
            earliest.as_bytes(),
            mismatch.as_bytes(),
            invalid_scn.as_bytes(),
            invalid_mask.as_bytes(),
        ]
        .concat();
        let mut output = Vec::new();
        let summary = process_snmp_agent_log(input.as_slice(), &mut output).unwrap();
        assert_eq!(summary.lines, 6);
        assert_eq!(summary.stage_records, 5);
        assert_eq!(summary.period.unwrap().duration().num_milliseconds(), 4025);
        assert_eq!(summary.scn_counts[&Scn::from_str("CO0054").unwrap()], 2);
        assert_eq!(summary.scn_counts[&Scn::from_str("CO2330").unwrap()], 2);
        assert_eq!(
            summary
                .issues
                .iter()
                .map(|issue| (issue.line, issue.kind))
                .collect::<Vec<_>>(),
            [
                (2, SnmpAgentLogIssueKind::InvalidHex),
                (4, SnmpAgentLogIssueKind::HexMismatch),
                (5, SnmpAgentLogIssueKind::InvalidScn),
                (6, SnmpAgentLogIssueKind::InvalidMask),
            ]
        );
        assert!(output.starts_with(&[annotated.as_slice(), invalid_hex.as_bytes()].concat()));
        assert!(output.ends_with(&[invalid_scn.as_bytes(), invalid_mask.as_bytes()].concat()));
        assert!(
            memmem::find(&output, b" | stage: 1 scn: \"CO2330\" error: hexstr mismatch").is_some()
        );

        let mut rerun = Vec::new();
        let rerun_summary = process_snmp_agent_log(output.as_slice(), &mut rerun).unwrap();
        assert_eq!(rerun, output);
        assert_eq!(rerun_summary, summary);
    }
}
