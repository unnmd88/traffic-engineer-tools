use thiserror::Error;

use crate::{
    snmp::builders::encode_by_type,
    snmp2::{ParseError, SnmpInputError, SnmpOid, SnmpValue, SnmpValueType},
};

#[derive(Debug, Clone, Copy)]
pub(in crate::snmp2) enum ObjectAddress {
    Scalar(&'static [u32]),
    Utc(&'static [u32]),
    Ring {
        prefix: &'static [u32],
        suffix: &'static [u32],
    },
}

/// The instance index required to address a named object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectIndexKind {
    /// The resolver appends `.0` without any caller-supplied index.
    Scalar,
    /// The instance requires an SCN. An omitted UTC index selects the current value.
    Utc,
    /// The caller must supply a positive ring number.
    Ring,
}

pub(in crate::snmp2) type Encoder = fn(&str) -> Result<SnmpValue, ParseError>;

/// Decodes a raw SNMP value into a domain value.
pub type Decoder = fn(&SnmpValue) -> Result<crate::snmp2::BusinessValue, ParseError>;

/// An SNMP object definition shared by device profiles.
#[derive(Debug)]
pub struct Object {
    pub(super) name: &'static str,
    pub(in crate::snmp2) address: ObjectAddress,
    pub(super) syntax: SnmpValueType,
    pub(super) writable: bool,
    pub(super) decode: Option<Decoder>,
    pub(super) encode: Option<Encoder>,
}

impl Object {
    /// Returns the canonical object name.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the index requirements for resolving this named object.
    pub const fn index_kind(&self) -> ObjectIndexKind {
        match self.address {
            ObjectAddress::Scalar(_) => ObjectIndexKind::Scalar,
            ObjectAddress::Utc(_) => ObjectIndexKind::Utc,
            ObjectAddress::Ring { .. } => ObjectIndexKind::Ring,
        }
    }

    /// Returns the base OID for objects whose instance index follows the base.
    ///
    /// Objects with an index inside the OID have no such base.
    pub fn base_oid(&self) -> Option<SnmpOid> {
        match self.address {
            ObjectAddress::Scalar(base) | ObjectAddress::Utc(base) => {
                Some(SnmpOid::new(async_snmp::Oid::new(base.iter().copied())))
            }
            ObjectAddress::Ring { .. } => None,
        }
    }

    /// Returns the object's SNMP value type.
    pub const fn syntax(&self) -> SnmpValueType {
        self.syntax
    }

    /// Returns whether the built-in profile exposes the object for named SETs.
    pub const fn writable(&self) -> bool {
        self.writable
    }

    /// Returns the decoder for this object's raw SNMP value, if available.
    pub const fn decoder(&self) -> Option<Decoder> {
        self.decode
    }

    /// Encodes text for a SET using the object codec or its declared SNMP type.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is read-only or the value cannot be encoded for it.
    pub fn encode_set_value(&self, text: &str) -> Result<SnmpValue, SetValueError> {
        let value = self.encode_set_text(text)?;
        value.validate_for_set().map_err(Box::new)?;
        Ok(value)
    }

    /// Validates an already typed SET value against this object.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is read-only or the value does not fit its SNMP syntax.
    pub fn validate_set_value(&self, value: &SnmpValue) -> Result<(), SetValueError> {
        self.validate_set_type(value)?;
        value.validate_for_set().map_err(Box::new)?;
        Ok(())
    }

    pub(in crate::snmp2) fn encode_set_text(&self, text: &str) -> Result<SnmpValue, SetValueError> {
        self.ensure_writable()?;
        let value = match self.encode {
            Some(encode) => encode(text),
            None => encode_by_type(self.syntax, text),
        }?;
        self.validate_syntax(&value)?;
        Ok(value)
    }

    pub(in crate::snmp2) fn validate_set_type(
        &self,
        value: &SnmpValue,
    ) -> Result<(), SetValueError> {
        self.ensure_writable()?;
        self.validate_syntax(value)
    }

    fn ensure_writable(&self) -> Result<(), SetValueError> {
        if self.writable {
            Ok(())
        } else {
            Err(SetValueError::ReadOnly(self.name))
        }
    }

    fn validate_syntax(&self, value: &SnmpValue) -> Result<(), SetValueError> {
        let actual = SnmpValueType::from(value);
        if actual != self.syntax {
            return Err(SetValueError::ValueType {
                expected: self.syntax,
                actual,
            });
        }
        Ok(())
    }

    pub(crate) fn matches_instance(&self, oid: &SnmpOid) -> bool {
        let arcs = oid.inner().arcs();
        match self.address {
            ObjectAddress::Scalar(base) => {
                arcs.len() == base.len() + 1
                    && arcs.starts_with(base)
                    && arcs[base.len()] == 0
            }
            ObjectAddress::Utc(base) => arcs.starts_with(base) && is_utc_index(&arcs[base.len()..]),
            ObjectAddress::Ring { prefix, suffix } => {
                arcs.len() == prefix.len() + 1 + suffix.len()
                    && arcs.starts_with(prefix)
                    && arcs.ends_with(suffix)
                    && arcs[prefix.len()] >= 1
            }
        }
    }

    pub(crate) fn matches_base(&self, oid: &SnmpOid) -> bool {
        let arcs = oid.inner().arcs();
        match self.address {
            ObjectAddress::Scalar(base) | ObjectAddress::Utc(base) => arcs == base,
            ObjectAddress::Ring { .. } => false,
        }
    }
}

fn is_utc_index(arcs: &[u32]) -> bool {
    let Some((&timestamp, rest)) = arcs.split_first() else {
        return false;
    };
    if !(1..=86_401).contains(&timestamp) {
        return false;
    }
    let Some((&length, scn)) = rest.split_first() else {
        return false;
    };
    scn.len() == length as usize
}

/// A value could not be prepared for a SET.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SetValueError {
    /// Text for a numeric address requires an explicit value type.
    #[error("text for a numeric OID requires an explicit SNMP value type")]
    MissingType,
    /// The named object cannot be written.
    #[error("SNMP object {0} is read-only")]
    ReadOnly(&'static str),
    /// The value has a different SNMP type from the object's syntax.
    #[error("SNMP object expects {expected}, got {actual}")]
    ValueType {
        /// The object's declared type.
        expected: SnmpValueType,
        /// The type of the supplied value.
        actual: SnmpValueType,
    },
    /// The text could not be encoded.
    #[error(transparent)]
    Encode(#[from] ParseError),
    /// The value cannot be sent in an SNMP SET.
    #[error(transparent)]
    Wire(#[from] Box<SnmpInputError>),
}
