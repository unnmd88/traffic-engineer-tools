use crate::snmp2::{BusinessValue, ParseError, SnmpOid, SnmpValue, SnmpValueType};

#[derive(Debug, Clone, Copy)]
pub(in crate::snmp2) enum Index {
    Scalar,
    Utc,
}

pub(in crate::snmp2) type Decoder = fn(&SnmpValue) -> Result<BusinessValue, ParseError>;
pub(in crate::snmp2) type Encoder = fn(&str) -> Result<SnmpValue, ParseError>;

/// An SNMP object definition shared by device profiles.
#[derive(Debug)]
pub struct Object {
    pub(super) name: &'static str,
    pub(super) base: &'static [u32],
    pub(super) index: Index,
    pub(super) syntax: SnmpValueType,
    pub(in crate::snmp2) decode: Option<Decoder>,
    pub(in crate::snmp2) encode: Option<Encoder>,
}

impl Object {
    /// Returns the canonical object name.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the base OID used to construct instance addresses.
    pub fn base_oid(&self) -> SnmpOid {
        SnmpOid::new(async_snmp::Oid::new(self.base.iter().copied()))
    }

    /// Returns the object's SNMP value type.
    pub const fn syntax(&self) -> SnmpValueType {
        self.syntax
    }

    /// Returns whether the built-in profile exposes the object for named SETs.
    pub const fn writable(&self) -> bool {
        self.encode.is_some()
    }
}
