use crate::snmp::{BusinessValue, GroupStateSwarco, ParseError, SnmpValue, SnmpValueType};

pub(crate) fn parse_swarco_group_state(value: &SnmpValue) -> Result<BusinessValue, ParseError> {
    let SnmpValue::OctetString(bytes) = value else {
        return Err(ParseError::InvalidType {
            expected: SnmpValueType::OctetString.to_string(),
            actual: SnmpValueType::from(value).to_string(),
        });
    };

    let groups = bytes
        .iter()
        .enumerate()
        .map(|(index, &code)| GroupStateSwarco::from_byte(index + 1, code))
        .collect();
    Ok(BusinessValue::GroupStateSwarco { groups })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_opaque_values() {
        let error = parse_swarco_group_state(&SnmpValue::Opaque(vec![1])).unwrap_err();
        assert!(matches!(
            error,
            ParseError::InvalidType { expected, actual }
                if expected == "OctetString" && actual == "Opaque"
        ));
    }
}
