use derive_more::{Constructor, Display};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::snmp::SnmpInputError;

#[derive(Debug, Clone, Hash, Eq, PartialEq, Display, Constructor)]
pub struct SnmpOid(async_snmp::Oid);

impl Serialize for SnmpOid {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SnmpOid {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

impl SnmpOid {
    /// Parses an absolute numeric OID, with an optional leading dot.
    ///
    /// # Errors
    ///
    /// Returns [`SnmpInputError::Oid`] if the syntax, arc values, or length are invalid.
    pub fn parse(s: &str) -> Result<Self, SnmpInputError> {
        let inner =
            async_snmp::Oid::parse(s).map_err(|error| SnmpInputError::oid(s, error.to_string()))?;
        let oid = Self(inner);
        oid.validate_arcs()
            .map_err(|reason| SnmpInputError::oid(s, reason))?;
        Ok(oid)
    }

    pub(super) fn looks_numeric(s: &str) -> bool {
        s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))
    }

    pub(super) fn validate(&self) -> Result<(), SnmpInputError> {
        self.validate_arcs()
            .map_err(|reason| SnmpInputError::oid(self.to_string(), reason))
    }

    fn validate_arcs(&self) -> Result<(), String> {
        if self.0.len() < 2 {
            return Err("a numeric OID must have at least two arcs".into());
        }
        self.0.validate_all().map_err(|error| error.to_string())
    }

    pub fn inner(&self) -> &async_snmp::Oid {
        &self.0
    }

    pub fn child(&self, arc: u32) -> Self {
        Self(self.0.child(arc))
    }

    pub fn with_suffix(&self, suffix: &SnmpOid) -> Self {
        let arcs = self
            .0
            .arcs()
            .iter()
            .copied()
            .chain(suffix.0.arcs().iter().copied());
        Self(async_snmp::Oid::new(arcs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_uses_a_validated_oid_string() {
        let oid = SnmpOid::parse("1.3.6.1.2.1.1.1.0").unwrap();
        let json = serde_json::to_string(&oid).unwrap();
        assert_eq!(json, "\"1.3.6.1.2.1.1.1.0\"");
        assert_eq!(serde_json::from_str::<SnmpOid>(&json).unwrap(), oid);
        assert!(serde_json::from_str::<SnmpOid>("\"invalid oid\"").is_err());
    }
}
