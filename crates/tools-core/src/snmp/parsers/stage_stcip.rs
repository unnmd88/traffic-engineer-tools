use crate::{
    snmp::ParseError,
    snmp::{
        business_value::BusinessValue,
        value::{SnmpValue, SnmpValueType},
    },
    stage::Stage,
};

fn parse_phase_index(value: &SnmpValue) -> Result<u32, ParseError> {
    let phase = value.as_u32().ok_or_else(|| ParseError::InvalidType {
        expected: "Unsigned32".to_string(),
        actual: SnmpValueType::from(value).to_string(),
    })?;
    phase
        .checked_sub(1)
        .ok_or_else(|| ParseError::InvalidValue {
            value: phase.to_string(),
            reason: "phase index starts at 1".into(),
        })
}

pub fn parse_stcip_stage_swarco(value: &SnmpValue) -> Result<BusinessValue, ParseError> {
    let stage = match parse_phase_index(value)? {
        0 => 8,
        phase => phase,
    };

    Ok(BusinessValue::Stage(Stage::new(stage)))
}

pub fn parse_stcip_stage_potok(value: &SnmpValue) -> Result<BusinessValue, ParseError> {
    Ok(BusinessValue::Stage(Stage::new(parse_phase_index(value)?)))
}

pub(in crate::snmp) fn parse_signal_ring_stage(
    value: &SnmpValue,
) -> Result<BusinessValue, ParseError> {
    let phase = value.as_i32().ok_or_else(|| ParseError::InvalidType {
        expected: "Integer".to_string(),
        actual: SnmpValueType::from(value).to_string(),
    })?;
    let phase = u32::try_from(phase).map_err(|error| ParseError::InvalidValue {
        value: phase.to_string(),
        reason: error.to_string(),
    })?;
    Ok(BusinessValue::Stage(Stage::new(phase)))
}
