use crate::Scn;

use super::{
    DeviceProfile, SnmpInputError, SnmpOid,
    registry::device_profiles::{Address, ProfileObject, UtcTimestamp, oid_from_arcs},
};

/// Parameters of an explicit UTC SCN index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UtcIndexSpec {
    /// A UTC time of day (`HH:MM:SS`) or a decimal timestamp index in `1..=86401`.
    /// Omit it for the current state (index `1`).
    pub timestamp: Option<String>,
}

impl UtcIndexSpec {
    /// Selects the current instance (timestamp index `1`).
    pub const fn current() -> Self {
        Self { timestamp: None }
    }

    /// Selects an instance at the supplied UTC time of day.
    ///
    /// Planning validates the time (`00:00:00` through `23:59:59`) and encodes
    /// it as the number of seconds since midnight plus two.
    pub fn at_utc(hour: u8, minute: u8, second: u8) -> Self {
        Self {
            timestamp: Some(format!("{hour:02}:{minute:02}:{second:02}")),
        }
    }

    pub(crate) fn explicit_wire_timestamp(&self) -> Option<String> {
        let timestamp = self.timestamp.as_deref()?;
        if timestamp.contains(':') {
            UtcTimestamp::parse(timestamp).map(|timestamp| timestamp.index().to_string())
        } else {
            Some(timestamp.to_owned())
        }
    }
}

/// An instance OID resolved as far as the scenario inputs allow.
#[derive(Debug, Clone)]
pub struct PlannedOid {
    oid: SnmpOid,
    scn_input: Option<ItemInput>,
    timestamp: UtcTimestamp,
}

impl PlannedOid {
    fn new(
        input: ItemInput,
        address: Result<(SnmpOid, bool), SnmpInputError>,
    ) -> Result<Self, SnmpInputError> {
        let (oid, indexed) = address.map_err(|error| error.at_item(input.pos, &input.oid))?;
        Ok(Self {
            oid,
            scn_input: indexed.then_some(input),
            timestamp: UtcTimestamp::NOW,
        })
    }

    /// Returns the complete instance OID, when available.
    pub fn instance_oid(&self) -> Option<&SnmpOid> {
        self.scn_input.is_none().then_some(&self.oid)
    }

    /// Returns the base OID and wire timestamp if this instance still needs an SCN.
    pub fn pending_scn(&self) -> Option<(&SnmpOid, u32)> {
        self.scn_input
            .as_ref()
            .map(|_| (&self.oid, self.timestamp.index()))
    }

    pub(super) const fn base_or_instance_oid(&self) -> &SnmpOid {
        &self.oid
    }

    pub(super) fn bind_utc_scn(&mut self, scn: &Scn) -> Result<(), SnmpInputError> {
        if let Some(input) = &self.scn_input {
            let suffix = self
                .timestamp
                .encode(scn)
                .map_err(|reason| input.invalid_oid(reason))?;
            let instance = self.oid.with_suffix(&suffix);
            instance
                .validate()
                .map_err(|error| error.at_item(input.pos, &input.oid))?;
            self.oid = instance;
            self.scn_input = None;
        }
        Ok(())
    }

    pub(super) fn into_oid(self) -> SnmpOid {
        assert!(self.scn_input.is_none(), "SCN suffix must be bound before using the OID");
        self.oid
    }
}

#[derive(Debug, Clone)]
struct ItemInput {
    pos: usize,
    oid: String,
}

impl ItemInput {
    fn invalid_oid(&self, reason: impl Into<String>) -> SnmpInputError {
        SnmpInputError::Oid {
            oid: self.oid.clone(),
            pos: Some(self.pos),
            reason: reason.into(),
        }
    }
}

pub(super) fn plan_item_oid(
    profile: Option<&DeviceProfile>,
    pos: usize,
    raw: &str,
    utc_index: Option<&UtcIndexSpec>,
) -> Result<PlannedOid, SnmpInputError> {
    let text = raw.trim();
    let input = ItemInput {
        pos,
        oid: raw.to_owned(),
    };
    let address = if SnmpOid::looks_numeric(text) {
        SnmpOid::parse(text).and_then(|oid| {
            if utc_index.is_some() {
                validate_utc_base(profile, &oid)?;
            }
            Ok((oid, utc_index.is_some()))
        })
    } else {
        let profile = profile
            .ok_or_else(|| input.invalid_oid("a profile is required for catalog addressing"))?;
        profile
            .find_object(text)
            .and_then(|object| object_oid(object, text))
    };
    let mut oid = PlannedOid::new(input, address)?;
    if let Some(index) = utc_index {
        let input = oid.scn_input.as_ref().ok_or_else(|| {
            SnmpInputError::oid(raw, "object does not accept a UTC SCN index").at_item(pos, raw)
        })?;
        if let Some(timestamp) = &index.timestamp {
            oid.timestamp = UtcTimestamp::parse(timestamp).ok_or_else(|| {
                input
                    .invalid_oid("expected a UTC time (HH:MM:SS) or a timestamp index in 1..=86401")
            })?;
        }
    }
    Ok(oid)
}

pub(super) fn plan_profile_oid(
    object: &ProfileObject,
    role: &str,
    position: usize,
) -> Result<PlannedOid, SnmpInputError> {
    let label = object.mib_name.unwrap_or(role);
    let input = ItemInput {
        pos: position,
        oid: label.into(),
    };
    PlannedOid::new(input, object_oid(object, label))
}

fn object_oid(object: &ProfileObject, label: &str) -> Result<(SnmpOid, bool), SnmpInputError> {
    let (oid, indexed) = match object.address {
        Address::Scalar { base } => (oid_from_arcs(base).child(0), false),
        Address::Fixed { base, index } => (oid_from_arcs(base).child(index), false),
        Address::WithScn { base } => (oid_from_arcs(base), true),
        Address::SingleArc { .. } => {
            return Err(SnmpInputError::oid(label, "object requires an explicit instance OID"));
        }
    };
    oid.validate()?;
    Ok((oid, indexed))
}

fn validate_utc_base(
    profile: Option<&DeviceProfile>,
    base: &SnmpOid,
) -> Result<(), SnmpInputError> {
    if let Some(profile) = profile
        && (profile
            .find_base(base)
            .is_some_and(|object| !matches!(object.address, Address::WithScn { .. }))
            || profile.find_instance(base).is_some())
    {
        return Err(SnmpInputError::oid(
            base.to_string(),
            "expected a base OID that accepts an SCN index",
        ));
    }
    Ok(())
}

pub(super) fn discovery_profile<'a>(
    profile: Option<&'static DeviceProfile>,
    oids: impl IntoIterator<Item = &'a PlannedOid>,
) -> Result<Option<&'static DeviceProfile>, SnmpInputError> {
    let Some(input) = oids.into_iter().find_map(|oid| oid.scn_input.as_ref()) else {
        return Ok(None);
    };
    match profile {
        Some(profile) if profile.supports_scn_discovery() => Ok(Some(profile)),
        Some(profile) => Err(input.invalid_oid(format!(
            "SCN discovery is unavailable with profile '{}'",
            profile.name()
        ))),
        None => {
            Err(input.invalid_oid("OID requires a known SCN or a profile that can discover it"))
        }
    }
}
