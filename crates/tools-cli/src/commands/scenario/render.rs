use std::{fmt::Write, time::Duration};

use tools_core::snmp::{SnmpGetSample, SnmpValueType};

pub(super) fn format_metrics(preparation: Duration, execution: Duration) -> String {
    let total_ms = (preparation + execution).as_secs_f64() * 1000.0;
    let preparation_ms = preparation.as_secs_f64() * 1000.0;
    let execution_ms = execution.as_secs_f64() * 1000.0;
    format!(
        "Metrics:\n  Preparation: {preparation_ms:.1} ms\n  Execution:   {execution_ms:.1} ms\n  Total:       {total_ms:.1} ms"
    )
}

pub(super) fn format_sample(sample: &SnmpGetSample) -> String {
    let mut output = format!("OID: {}", sample.oid);
    if let Some(value) = &sample.value {
        append_field(&mut output, "Decoded", &value.to_string());
    }

    let raw = &sample.raw_value;
    output.push_str("\n  Raw:");
    match raw.as_bytes() {
        Some([]) => output.push_str(" []"),
        Some(bytes) => {
            for byte in bytes {
                write!(output, " {byte:02X}").unwrap();
            }
        }
        None => write!(output, " {}", raw.as_string()).unwrap(),
    }
    write!(output, " ({})", SnmpValueType::from(raw)).unwrap();

    if let Some(label) = &sample.oid_name {
        append_field(&mut output, "Label", label);
    }
    if let Some(error) = &sample.decode_error {
        append_field(&mut output, "Decode error", &error.to_string());
    }
    output
}

fn append_field(output: &mut String, field: &str, value: &str) {
    let value = value.trim_matches(['\r', '\n']);
    write!(output, "\n  {field}:").unwrap();
    if value.contains('\n') {
        for line in value.lines() {
            write!(output, "\n    {line}").unwrap();
        }
    } else {
        let value = if value.is_empty() { "\"\"" } else { value };
        write!(output, " {value}").unwrap();
    }
}

#[cfg(test)]
mod tests {
    use tools_core::{
        snmp::{BusinessValue, ParseError, SnmpOid, SnmpValue},
        stage::Stage,
    };

    use super::*;

    #[test]
    fn metrics_keep_submillisecond_precision_and_include_both_stages() {
        assert_eq!(
            format_metrics(Duration::from_micros(1_200), Duration::from_micros(800)),
            "Metrics:\n  Preparation: 1.2 ms\n  Execution:   0.8 ms\n  Total:       2.0 ms"
        );
    }

    fn sample() -> SnmpGetSample {
        SnmpGetSample {
            oid_name: None,
            oid: SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3.1.5.67.79.49.48.49").unwrap(),
            raw_value: SnmpValue::OctetString(vec![8]),
            value: None,
            decode_error: None,
        }
    }

    #[test]
    fn decoded_value_precedes_raw_and_label_below_oid() {
        let mut sample = sample();
        sample.oid_name = Some("Фаза".into());
        sample.value = Some(BusinessValue::Stage(Stage::new(4)));
        assert_eq!(
            format_sample(&sample),
            concat!(
                "OID: 1.3.6.1.4.1.13267.3.2.5.1.1.3.1.5.67.79.49.48.49\n",
                "  Decoded: 4\n",
                "  Raw: 08 (OctetString)\n",
                "  Label: Фаза",
            )
        );
    }

    #[test]
    fn absent_fields_are_omitted() {
        let mut sample = sample();
        sample.raw_value = SnmpValue::OctetString(b"CO101".to_vec());
        assert_eq!(
            format_sample(&sample),
            "OID: 1.3.6.1.4.1.13267.3.2.5.1.1.3.1.5.67.79.49.48.49\n  Raw: 43 4F 31 30 31 (OctetString)"
        );

        sample.decode_error = Some(Box::new(ParseError::new("invalid phase")));
        assert_eq!(
            format_sample(&sample),
            concat!(
                "OID: 1.3.6.1.4.1.13267.3.2.5.1.1.3.1.5.67.79.49.48.49\n",
                "  Raw: 43 4F 31 30 31 (OctetString)\n",
                "  Decode error: invalid phase",
            )
        );
    }
}
