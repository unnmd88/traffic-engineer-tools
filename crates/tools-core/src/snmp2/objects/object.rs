use crate::snmp2::{BusinessValue, ParseError, SnmpOid, SnmpValue, SnmpValueType};

#[derive(Debug, Clone, Copy)]
pub(super) enum ObjectAddress {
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

pub(in crate::snmp2) type Decoder = fn(&SnmpValue) -> Result<BusinessValue, ParseError>;
pub(in crate::snmp2) type Encoder = fn(&str) -> Result<SnmpValue, ParseError>;

/// An SNMP object definition shared by device profiles.
#[derive(Debug)]
pub struct Object {
    pub(super) name: &'static str,
    pub(super) address: ObjectAddress,
    pub(super) syntax: SnmpValueType,
    pub(in crate::snmp2) decode: Option<Decoder>,
    pub(in crate::snmp2) encode: Option<Encoder>,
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
        self.encode.is_some()
    }
}
