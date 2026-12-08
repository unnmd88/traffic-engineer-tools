use crate::{
    snmp::ParseError,
    snmp::{
        business_value::BusinessValue,
        value::{SnmpValue, SnmpValueType},
    },
    stage::Stage,
};

fn parse_phase_index(value: &SnmpValue) -> Result<u32, ParseError> {
    let phase = value
        .as_u32()
        .ok_or_else(|| ParseError::invalid_type("Unsigned32", SnmpValueType::from(value)))?;
    phase
        .checked_sub(1)
        .ok_or_else(|| ParseError::invalid_value(phase, "phase index starts at 1"))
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
    let phase = value
        .as_i32()
        .ok_or_else(|| ParseError::invalid_type("Integer", SnmpValueType::from(value)))?;
    let phase = u32::try_from(phase).map_err(|error| ParseError::invalid_value(phase, error))?;
    Ok(BusinessValue::Stage(Stage::new(phase)))
}
