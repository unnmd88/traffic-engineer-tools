use super::{
    Community, DeviceProfile, OidValueDisplayFn, SnmpInputError, SnmpOid, SnmpSetValue, SnmpTarget,
    SnmpTargetInput, SnmpValue, SnmpWriteAccess,
    builders::{encode_profile_value, encode_typed_value},
    item::{GetBinding, GetDecoder, OidTarget, SetValueBinding},
    resolve::{RequestPlan, plan_item_oid},
};

/// An SNMP GET declaration validated without network access.
#[derive(Debug, Clone)]
pub struct SnmpGetRequest {
    pub(super) target: SnmpTarget,
    pub(super) community: Community,
    pub(super) plan: RequestPlan<GetBinding>,
}

impl SnmpGetRequest {
    /// Validates a GET for one agent, preserving item order.
    ///
    /// A string item denotes an exact numeric OID or an object name or alias.
    /// The community is sent as supplied.
    ///
    /// # Errors
    ///
    /// Returns an error if the target or an item is invalid.
    /// Addresses that depend on a discovered SCN are completed during preparation.
    pub fn try_new(
        target: impl Into<SnmpTargetInput>,
        community: impl Into<String>,
        oids: impl IntoIterator<Item: Into<SnmpGetItem>>,
    ) -> Result<Self, SnmpInputError> {
        let target: SnmpTarget = target.into().try_into()?;
        let items = oids
            .into_iter()
            .enumerate()
            .map(|(pos, item)| {
                let item = item.into();
                let address = item.oid.parse(pos)?;
                let oid = plan_item_oid(target.profile(), &address, pos, item.oid.text())?;
                let binding = GetBinding {
                    target: address,
                    name: item.name,
                    decoder: item.decoder,
                };
                Ok((oid, binding))
            })
            .collect::<Result<Vec<_>, SnmpInputError>>()?;
        Ok(Self {
            plan: RequestPlan::new(&target, items)?,
            target,
            community: Community::new(community),
        })
    }

    /// The validated target for this GET.
    pub const fn target(&self) -> &SnmpTarget {
        &self.target
    }

    pub(crate) fn oids(&self) -> impl ExactSizeIterator<Item = &GetBinding> {
        self.plan.inputs()
    }
}

/// An SNMP SET declaration validated without network access.
#[derive(Debug, Clone)]
pub struct SnmpSetRequest {
    pub(super) target: SnmpTarget,
    pub(super) access: SnmpWriteAccess,
    pub(super) plan: RequestPlan<SetBinding>,
}

impl SnmpSetRequest {
    /// Validates a SET for one agent, preserving item order.
    ///
    /// Pass a write community as text or use [SnmpWriteAccess] for separate reads.
    ///
    /// # Errors
    ///
    /// Returns an error if the target or an item is invalid.
    /// Addresses and value encoders that depend on a discovered SCN are
    /// resolved during preparation.
    pub fn try_new(
        target: impl Into<SnmpTargetInput>,
        access: impl Into<SnmpWriteAccess>,
        oids: impl IntoIterator<Item = SnmpSetItem>,
    ) -> Result<Self, SnmpInputError> {
        let target: SnmpTarget = target.into().try_into()?;
        let items = oids
            .into_iter()
            .enumerate()
            .map(|(pos, item)| {
                let raw_oid = item.oid.text().to_owned();
                let input = item.parse(pos)?;
                let oid = plan_item_oid(target.profile(), &input.target, pos, &raw_oid)?;
                let binding = SetBinding {
                    input,
                    raw_oid,
                    wire_value: None,
                };
                Ok((oid, binding))
            })
            .collect::<Result<Vec<_>, SnmpInputError>>()?;
        let mut plan = RequestPlan::new(&target, items)?;
        for (pos, (oid, binding)) in plan.items_mut().enumerate() {
            binding.encode_available(pos, oid, target.profile())?;
        }
        Ok(Self {
            target,
            access: access.into(),
            plan,
        })
    }

    /// The validated target for this SET.
    pub const fn target(&self) -> &SnmpTarget {
        &self.target
    }

    pub(crate) fn sets(&self) -> impl ExactSizeIterator<Item = &SetValueBinding> {
        self.plan.inputs().map(|binding| &binding.input)
    }
}

/// An unvalidated address for a GET or SET item.
#[derive(Debug, Clone)]
pub enum SnmpOidInput {
    /// An exact numeric OID, profile object name, or alias.
    Reference(String),
    /// An instance to use as supplied, expressed as a numeric OID.
    Exact(String),
    /// A profile object or numeric OID. Known numeric bases use the profile's index rule.
    Profile(String),
    /// A numeric base to which the profile appends an SCN index.
    WithScn(String),
}

impl SnmpOidInput {
    /// Describes a numeric base that needs the profile's SCN index.
    pub fn with_scn(base: impl Into<String>) -> Self {
        Self::WithScn(base.into())
    }

    fn text(&self) -> &str {
        match self {
            Self::Reference(text)
            | Self::Exact(text)
            | Self::Profile(text)
            | Self::WithScn(text) => text,
        }
    }

    fn parse(&self, pos: usize) -> Result<OidTarget, SnmpInputError> {
        let raw = self.text().trim();
        if matches!(self, Self::Reference(_) | Self::Profile(_)) && !SnmpOid::looks_numeric(raw) {
            return Ok(OidTarget::Object(raw.to_owned()));
        }
        let oid = SnmpOid::parse(raw).map_err(|source| source.at_item(pos, self.text()))?;
        Ok(match self {
            Self::Reference(_) | Self::Exact(_) => OidTarget::Exact(oid),
            Self::Profile(_) => OidTarget::Profile(oid),
            Self::WithScn(_) => OidTarget::WithScn(oid),
        })
    }
}

impl From<&str> for SnmpOidInput {
    fn from(oid: &str) -> Self {
        Self::Reference(oid.into())
    }
}

impl From<String> for SnmpOidInput {
    fn from(oid: String) -> Self {
        Self::Reference(oid)
    }
}

/// An object to read and its optional result metadata.
#[derive(Debug, Clone)]
pub struct SnmpGetItem {
    oid: SnmpOidInput,
    name: Option<String>,
    decoder: GetDecoder,
}

impl SnmpGetItem {
    /// Reads an item using the selected profile when available.
    pub fn new(oid: impl Into<SnmpOidInput>) -> Self {
        Self {
            oid: oid.into(),
            name: None,
            decoder: GetDecoder::Profile,
        }
    }

    /// Sets the result label.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Returns the raw value without profile or custom decoding.
    #[must_use]
    pub fn raw(mut self) -> Self {
        self.decoder = GetDecoder::Raw;
        self
    }

    /// Uses the supplied decoder for this item.
    #[must_use]
    pub fn with_parser(mut self, parser: OidValueDisplayFn) -> Self {
        self.decoder = GetDecoder::Custom(parser);
        self
    }
}

impl From<&str> for SnmpGetItem {
    fn from(oid: &str) -> Self {
        Self::new(oid)
    }
}

impl From<String> for SnmpGetItem {
    fn from(oid: String) -> Self {
        Self::new(oid)
    }
}

impl From<SnmpOidInput> for SnmpGetItem {
    fn from(oid: SnmpOidInput) -> Self {
        Self::new(oid)
    }
}

/// An unvalidated input value for a SET item.
#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "Keep typed SNMP values inline")]
pub enum SnmpSetValueInput {
    /// An already typed value, subject to wire encoding checks.
    Explicit(SnmpValue),
    /// Text to parse into the specified SNMP type during validation.
    TypedText {
        /// SNMP type name.
        syntax: String,
        /// Value as text.
        text: String,
    },
    /// Text to encode using the selected instance's profile rule.
    ProfileText(String),
}

impl From<SnmpValue> for SnmpSetValueInput {
    fn from(value: SnmpValue) -> Self {
        Self::Explicit(value)
    }
}

/// An object and value to write.
#[derive(Debug, Clone)]
pub struct SnmpSetItem {
    oid: SnmpOidInput,
    name: Option<String>,
    value: SnmpSetValueInput,
}

impl SnmpSetItem {
    /// Describes a SET item from a typed value or a text encoding choice.
    pub fn new(oid: impl Into<SnmpOidInput>, value: impl Into<SnmpSetValueInput>) -> Self {
        Self {
            oid: oid.into(),
            name: None,
            value: value.into(),
        }
    }

    /// Describes a value to encode using the selected profile.
    pub fn profile_text(oid: impl Into<SnmpOidInput>, text: impl Into<String>) -> Self {
        Self::new(oid, SnmpSetValueInput::ProfileText(text.into()))
    }

    /// Describes text to parse as the given SNMP type.
    pub fn typed_text(
        oid: impl Into<SnmpOidInput>,
        syntax: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self::new(
            oid,
            SnmpSetValueInput::TypedText {
                syntax: syntax.into(),
                text: text.into(),
            },
        )
    }

    /// Sets the item label.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    fn parse(self, pos: usize) -> Result<SetValueBinding, SnmpInputError> {
        let target = self.oid.parse(pos)?;
        let value = match self.value {
            SnmpSetValueInput::Explicit(value) => SnmpSetValue::Explicit(value),
            SnmpSetValueInput::ProfileText(profile_text) => {
                SnmpSetValue::ProfileText { profile_text }
            }
            SnmpSetValueInput::TypedText { syntax, text } => {
                let value = encode_typed_value(&syntax, &text)
                    .map_err(|source| SnmpInputError::set_value_at(pos, self.oid.text(), source))?;
                SnmpSetValue::Explicit(value)
            }
        };
        Ok(SetValueBinding {
            target,
            name: self.name,
            value,
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct SetBinding {
    input: SetValueBinding,
    raw_oid: String,
    wire_value: Option<async_snmp::Value>,
}

impl SetBinding {
    fn encode_available(
        &mut self,
        pos: usize,
        instance: Option<&SnmpOid>,
        profile: Option<&DeviceProfile>,
    ) -> Result<(), SnmpInputError> {
        self.wire_value = match &self.input.value {
            SnmpSetValue::Explicit(value) => Some(wire_value(pos, &self.raw_oid, value)?),
            SnmpSetValue::ProfileText { .. } => instance
                .map(|oid| self.encode_at(pos, oid, profile))
                .transpose()?,
        };
        Ok(())
    }

    fn encode_at(
        &self,
        pos: usize,
        oid: &SnmpOid,
        profile: Option<&DeviceProfile>,
    ) -> Result<async_snmp::Value, SnmpInputError> {
        match &self.input.value {
            SnmpSetValue::Explicit(value) => wire_value(pos, &self.raw_oid, value),
            SnmpSetValue::ProfileText { profile_text } => {
                let value = encode_profile_value(oid, profile_text, profile)
                    .map_err(|source| SnmpInputError::set_value_at(pos, oid, source))?;
                async_snmp::Value::try_from(&value).map_err(|error| error.at_item(pos, oid))
            }
        }
    }

    pub(super) fn finish(
        self,
        pos: usize,
        oid: &SnmpOid,
        profile: Option<&DeviceProfile>,
    ) -> Result<async_snmp::Value, SnmpInputError> {
        match self.wire_value {
            Some(value) => Ok(value),
            None => self.encode_at(pos, oid, profile),
        }
    }
}

fn wire_value(
    pos: usize,
    oid: &str,
    value: &SnmpValue,
) -> Result<async_snmp::Value, SnmpInputError> {
    async_snmp::Value::try_from(value).map_err(|error| error.at_item(pos, oid))
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv6Addr, SocketAddrV6};

    use super::*;
    use crate::snmp::SnmpValueType;

    fn profiled() -> SnmpTargetInput {
        raw_target(Some("potok_ug405"))
    }

    fn raw_target(profile: Option<&str>) -> SnmpTargetInput {
        SnmpTargetInput {
            profile: profile.map(str::to_owned),
            ..SnmpTargetInput::new("127.0.0.1")
        }
    }

    fn raw_get(oid: &str, with_scn: bool) -> SnmpGetItem {
        if with_scn {
            SnmpGetItem::new(SnmpOidInput::with_scn(oid))
        } else {
            SnmpGetItem::new(oid)
        }
    }

    fn raw_set(oid: &str, value: &str, value_type: Option<&str>) -> SnmpSetItem {
        match value_type {
            Some(syntax) => SnmpSetItem::typed_text(oid, syntax, value),
            None => SnmpSetItem::profile_text(oid, value),
        }
    }

    fn get_from_raw(
        target: SnmpTargetInput,
        oids: Vec<SnmpGetItem>,
    ) -> Result<SnmpGetRequest, SnmpInputError> {
        SnmpGetRequest::try_new(target, "read", oids)
    }

    fn set_from_raw(
        target: SnmpTargetInput,
        oids: Vec<SnmpSetItem>,
    ) -> Result<SnmpSetRequest, SnmpInputError> {
        SnmpSetRequest::try_new(target, "write", oids)
    }

    #[test]
    fn specs_keep_scoped_addresses_and_allow_empty_items() {
        let address: std::net::SocketAddr =
            SocketAddrV6::new(Ipv6Addr::LOCALHOST, 1161, 0, 3).into();
        let get = SnmpGetRequest::try_new(address, "read", std::iter::empty::<&str>()).unwrap();
        let set = SnmpSetRequest::try_new(address, "write", []).unwrap();
        assert_eq!(get.target().address(), address);
        assert_eq!(set.target().address(), address);
    }

    #[test]
    fn requires_scn_source_at_the_indexed_item() {
        let oids = || {
            [
                SnmpGetItem::new("operation_mode"),
                SnmpGetItem::new("stage"),
            ]
        };
        assert!(matches!(
            SnmpGetRequest::try_new(profiled(), "read", oids()),
            Err(SnmpInputError::Oid {
                pos: Some(1), oid, reason,
            }) if oid == "stage" && reason.contains("requires a known SCN")
        ));
        assert!(matches!(
            set_from_raw(raw_target(Some("potok_ug405")), vec![raw_set("set_stage", "3", None)]),
            Err(SnmpInputError::Oid {
                pos: Some(0), oid, reason,
            }) if oid == "set_stage" && reason.contains("requires a known SCN")
        ));
    }

    #[test]
    fn profile_addressing_indexes_known_bases_and_preserves_instances() {
        let target = profiled().discover_scn();
        let scalar = "1.3.6.1.4.1.13267.3.2.4.1";
        let instance = "1.3.6.1.4.1.13267.3.2.4.1.0";
        let indexed = "1.3.6.1.4.1.13267.3.2.5.1.1.3";
        let unknown = "1.3.6.1.4.1.32473.42";
        let mut request = SnmpGetRequest::try_new(
            target,
            "read",
            [scalar, instance, indexed, unknown].map(|oid| SnmpOidInput::Profile(oid.into())),
        )
        .unwrap();
        assert!(request.plan.needs_discovery());
        let addresses: Vec<_> = request
            .plan
            .items_mut()
            .map(|(oid, _)| oid.map(ToString::to_string))
            .collect();
        assert_eq!(
            addresses,
            [
                Some(instance.into()),
                Some(instance.into()),
                None,
                Some(unknown.into())
            ]
        );
    }

    #[test]
    fn discovery_requires_profile_support_only_for_indexed_oids() {
        let base = "1.3.6.1.4.1.32473.42";
        let unprofiled = SnmpTargetInput {
            scn: Some("CO1".into()),
            ..raw_target(None)
        };
        assert!(matches!(
            SnmpGetRequest::try_new(unprofiled, "read", [SnmpOidInput::with_scn(base)]),
            Err(SnmpInputError::Oid {
                pos: Some(0),
                reason,
                ..
            }) if reason.contains("profile with SCN indexing")
        ));
        let target = SnmpTargetInput {
            discover_scn: true,
            ..raw_target(Some("swarco"))
        };
        assert!(matches!(
            SnmpGetRequest::try_new(target.clone(), "read", [SnmpOidInput::with_scn(base)]),
            Err(SnmpInputError::Oid {
                pos: Some(0), oid, reason,
            }) if oid == base && reason.contains("profile with SCN indexing")
        ));
        assert!(
            !SnmpGetRequest::try_new(target, "read", [SnmpGetItem::new(base)])
                .unwrap()
                .plan
                .needs_discovery()
        );
    }

    #[test]
    fn invalid_explicit_scn_binding_reports_the_item_during_construction() {
        let base = SnmpOid::parse("1.3.6.1.4.1.32473.42").unwrap();
        let size = async_snmp::oid::MAX_OID_LEN - base.inner().len() - 2;
        let item = SnmpOidInput::with_scn(base.to_string());
        let target = |length| SnmpTargetInput {
            scn: Some("A".repeat(length)),
            ..profiled()
        };
        assert!(SnmpGetRequest::try_new(target(size), "read", [item.clone()]).is_ok());
        assert!(matches!(
            SnmpGetRequest::try_new(target(size + 1), "read", [item]),
            Err(SnmpInputError::Oid {
                pos: Some(0), oid, ..
            }) if oid == base.to_string()
        ));
    }

    #[test]
    fn scn_addressing_rejects_conflicting_catalog_addresses() {
        let profile = DeviceProfile::by_name("potok_ug405").unwrap();
        let target = SnmpTargetInput {
            scn: Some("CO1".into()),
            ..profiled()
        };
        for invalid in [
            profile.resolve_oid("operation_mode").unwrap(),
            profile.resolve_oid("scn").unwrap(),
            SnmpOid::parse("1.3.6.1.4.1.13267.3.2.5.1.1.3.1.1.65").unwrap(),
        ] {
            let item = SnmpOidInput::with_scn(invalid.to_string());
            assert!(matches!(
                SnmpGetRequest::try_new(target.clone(), "read", [item]),
                Err(SnmpInputError::Oid {
                    pos: Some(0),
                    reason,
                    ..
                }) if reason.contains("base OID that accepts an SCN index")
            ));
        }
    }

    #[test]
    fn malformed_numeric_oids_report_their_position() {
        let too_long = format!("1.3{}", ".0".repeat(async_snmp::oid::MAX_OID_LEN - 1));
        for target in [raw_target(None), raw_target(Some("potok_ug405"))] {
            for oid in ["", ".", "1", "3.0", "1.40", "1.3..6", &too_long] {
                let get = get_from_raw(
                    target.clone(),
                    vec![raw_get("1.3.6.1.2.1.1.1.0", false), raw_get(oid, false)],
                );
                let set = set_from_raw(
                    target.clone(),
                    vec![
                        raw_set("1.3.6.1.2.1.1.4.0", "42", Some("integer")),
                        raw_set(oid, "42", Some("integer")),
                    ],
                );
                for error in [get.unwrap_err(), set.unwrap_err()] {
                    assert!(matches!(error, SnmpInputError::Oid {
                            pos: Some(1), oid: input, ..
                        } if input == oid));
                }
            }
        }
        let get = get_from_raw(raw_target(Some("potok_ug405")), vec![raw_get("stage", true)]);
        assert!(matches!(get, Err(SnmpInputError::Oid { pos: Some(0), .. })));
    }

    #[test]
    fn named_addressing_requires_a_known_name_in_the_selected_profile() {
        for (profile, key, expected_reason) in [
            (None, "stage", "a profile is required for catalog addressing"),
            (Some("potok_ug405"), " unknown_alias ", "unknown profile object or alias"),
        ] {
            let target = raw_target(profile);
            let get = get_from_raw(target.clone(), vec![raw_get(key, false)]);
            let set = set_from_raw(target, vec![raw_set(key, "42", Some("integer"))]);
            for error in [get.unwrap_err(), set.unwrap_err()] {
                assert!(matches!(error, SnmpInputError::Oid {
                    pos: Some(0), oid, reason,
                } if oid == key && reason == expected_reason));
            }
        }
    }

    #[test]
    fn raw_request_rejects_conflicting_scn_sources_and_invalid_target_fields() {
        let target = SnmpTargetInput {
            scn: Some("CO1".into()),
            discover_scn: true,
            ..raw_target(Some("potok_ug405"))
        };
        assert!(matches!(
            get_from_raw(target, vec![]),
            Err(SnmpInputError::Target { field, value: None, reason })
                if field == "scn" && reason.contains("scn or discover_scn")
        ));
        assert!(matches!(
            get_from_raw(SnmpTargetInput::new("invalid"), vec![]),
            Err(SnmpInputError::Target { field, .. }) if field == "host"
        ));
        assert!(matches!(
            get_from_raw(raw_target(Some("unknown")), vec![]),
            Err(SnmpInputError::Target { field, .. }) if field == "profile"
        ));
    }

    #[test]
    fn validates_text_ports_for_get_and_set() {
        for port in ["", "snmp", "-1", "0", "65536"] {
            let target = SnmpTargetInput::new("127.0.0.1").with_port(port);
            for error in [
                get_from_raw(target.clone(), vec![]).unwrap_err(),
                set_from_raw(target, vec![]).unwrap_err(),
            ] {
                assert!(matches!(
                    error,
                    SnmpInputError::Target { field, value: Some(input), .. }
                        if field == "port" && input == port
                ));
            }
        }

        assert_eq!(
            get_from_raw(SnmpTargetInput::new("127.0.0.1"), vec![])
                .unwrap()
                .target()
                .address()
                .port(),
            161
        );
        assert_eq!(
            set_from_raw(SnmpTargetInput::new("::1").with_port("65535"), vec![])
                .unwrap()
                .target()
                .address()
                .port(),
            65535
        );
    }

    #[test]
    fn text_set_encodes_explicit_types_and_reports_unsupported_values() {
        let oid = "1.3.6.1.2.1.1.4.0";
        let set =
            set_from_raw(raw_target(None), vec![raw_set(oid, "01", Some("octet_string"))]).unwrap();
        assert!(matches!(
            &set.sets().next().unwrap().value,
            SnmpSetValue::Explicit(SnmpValue::OctetString(bytes)) if bytes == &[1]
        ));

        let error = set_from_raw(raw_target(None), vec![raw_set(oid, "6", Some("time_ticks"))])
            .unwrap_err();
        assert!(matches!(
            error,
            SnmpInputError::SetValue {
                pos: Some(0),
                reason,
                ..
            } if reason.contains("unsupported SNMP type for SET: TimeTicks")
        ));

        let error = set_from_raw(raw_target(None), vec![raw_set(oid, "3", None)]).unwrap_err();
        assert!(matches!(
            error,
            SnmpInputError::SetValue {
                pos: Some(0),
                oid: Some(input),
                reason,
            } if input == oid && reason.contains("no profile encoder")
        ));
    }

    #[test]
    fn profile_set_value_requires_an_instance_oid() {
        let base = "1.3.6.1.4.1.13267.3.2.4.1";
        let oid = SnmpOid::parse(base).unwrap();
        let profile_value = SnmpSetItem::profile_text(base, "3");
        assert!(matches!(
            SnmpSetRequest::try_new(profiled(), "write", [profile_value]),
            Err(SnmpInputError::SetValue {
                pos: Some(0), oid: Some(oid), reason,
            }) if oid == base && reason.contains("no profile encoder")
        ));
        let profile = DeviceProfile::by_name("potok_ug405").unwrap();
        assert!(crate::snmp::encode_set_value(&oid, "3", None, Some(profile)).is_err());
        assert!(
            set_from_raw(
                raw_target(Some("potok_ug405")),
                vec![raw_set(base, "3", Some("integer"))],
            )
            .is_ok()
        );
    }

    #[test]
    fn typed_set_reports_unsupported_values_with_their_position() {
        let oid = "1.3.6.1.4.1.32473.42";
        for value in [
            SnmpValue::TimeTicks(6),
            SnmpValue::Opaque(vec![1]),
            SnmpValue::NoSuchObject,
            SnmpValue::NoSuchInstance,
            SnmpValue::EndOfMibView,
            SnmpValue::Other("unsupported".into()),
            SnmpValue::Unknown {
                tag: 255,
                data: vec![1],
            },
        ] {
            let value_type = SnmpValueType::from(&value);
            assert!(matches!(
                SnmpSetRequest::try_new("127.0.0.1", "write", [
                    SnmpSetItem::new(oid, SnmpValue::Integer(1)),
                    SnmpSetItem::new(oid, value),
                ]),
                Err(SnmpInputError::SetValue {
                    pos: Some(1), oid: Some(input),
                    reason,
                }) if input == oid && reason == format!("unsupported SNMP type for SET: {value_type}")
            ));
        }
    }

    #[test]
    fn validates_an_oid_supplied_as_a_typed_set_value() {
        let invalid = SnmpOid::new(async_snmp::Oid::new([1]));
        let result = SnmpSetRequest::try_new(
            "127.0.0.1",
            "write",
            [SnmpSetItem::new(
                "1.3.6.1.4.1.32473.42",
                SnmpValue::Oid(invalid),
            )],
        );
        assert!(matches!(
            result,
            Err(SnmpInputError::SetValue {
                pos: Some(0),
                reason,
                ..
            }) if reason.contains("must have at least two arcs")
        ));
    }
}
