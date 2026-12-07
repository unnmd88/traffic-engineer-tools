use std::str::FromStr;

use serde::{Deserialize, Serialize};
use strum::Display;

use crate::snmp::{ParseError, oid::SnmpOid, registry::device_profiles::builtin_profile};

pub const POTOK_UG405_PROFILE: SnmpProfile = SnmpProfile::PotokUg405;

#[derive(Debug, Clone, Copy, PartialEq, Display, Serialize, Deserialize)]
pub enum SnmpProfile {
    Swarco,
    PotokS,
    PotokUg405,
    PotokUtmc,
    PeekUg405,
    SignalSxtp,
}

impl SnmpProfile {
    /// Returns the supplied numeric OID or resolves an object name to its base OID.
    ///
    /// To request an instance by name, supply the name to [`crate::snmp::SnmpGetItem::new`]
    /// or [`crate::snmp::SnmpSetItem::new`].
    ///
    /// # Errors
    ///
    /// Returns an error if a numeric OID is invalid or the profile has no matching name.
    pub fn resolve_oid(&self, raw: &str) -> Result<SnmpOid, ParseError> {
        let raw = raw.trim();
        if SnmpOid::looks_numeric(raw) {
            return SnmpOid::parse(raw).map_err(|_| ParseError::InvalidOid {
                oid: raw.to_string(),
            });
        }

        builtin_profile(*self)
            .and_then(|profile| profile.find(raw))
            .and_then(|object| object.base_oid())
            .ok_or_else(|| ParseError::UnknownAlias {
                alias: raw.to_string(),
            })
    }
}

impl FromStr for SnmpProfile {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let cleaned = s.trim().to_lowercase();

        match cleaned.as_str() {
            "swarco" => Ok(Self::Swarco),
            "potok_s" => Ok(Self::PotokS),
            "potok_ug405" => Ok(Self::PotokUg405),
            "potok_utmc" => Ok(Self::PotokUtmc),
            "peek" => Ok(Self::PeekUg405),
            "signal_sxtp" => Ok(Self::SignalSxtp),
            _ => Err(format!(
                "Unknown profile: '{s}'. Available: 'swarco', 'potok_s', 'potok_ug405', 'potok_utmc', 'peek', 'signal_sxtp'",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SnmpProfile;
    use crate::snmp::{
        BusinessValue, SnmpOid, SnmpValue, registry::device_profiles::builtin_profile,
    };
    use std::collections::HashSet;

    #[test]
    fn site_id_parser_is_available_for_the_instance() {
        for oid in [
            "1.3.6.1.4.1.13267.3.2.5.1.1.2.0",
            ".1.3.6.1.4.1.13267.3.2.5.1.1.2.0",
        ] {
            let oid = SnmpOid::parse(oid).unwrap();
            let profile = builtin_profile(SnmpProfile::PotokUg405).unwrap();
            let object = profile.find_instance(&oid).unwrap();
            let parser = object.read.unwrap().interpret.unwrap();
            let value = parser(&SnmpValue::OctetString(b"CO101".to_vec())).unwrap();
            assert!(matches!(value, BusinessValue::SiteId { bytes } if bytes == b"CO101"));
        }
    }

    #[test]
    fn scalar_metadata_does_not_match_other_instances_or_indexed_oids() {
        for oid in [
            "1.3.6.1.4.1.13267.3.2.5.1.1.2",
            "1.3.6.1.4.1.13267.3.2.5.1.1.2.1",
            "1.3.6.1.4.1.13267.3.2.5.1.1.2.0.0",
            "1.3.6.1.4.1.13267.3.2.5.1.1.3.0",
        ] {
            let oid = SnmpOid::parse(oid).unwrap();
            assert!(
                builtin_profile(SnmpProfile::PotokUg405)
                    .unwrap()
                    .find_instance(&oid)
                    .is_none()
            );
        }
    }

    #[test]
    fn aliases_are_unique_and_resolvable_within_profile() {
        let profiles = [
            SnmpProfile::Swarco,
            SnmpProfile::PotokS,
            SnmpProfile::PotokUg405,
            SnmpProfile::PotokUtmc,
            SnmpProfile::PeekUg405,
            SnmpProfile::SignalSxtp,
        ];

        for profile in profiles {
            let mut seen: HashSet<String> = HashSet::new();
            let Some(device) = builtin_profile(profile) else {
                continue;
            };
            for object in device.objects {
                for alias in object.aliases {
                    let key = alias.trim().to_lowercase();
                    assert!(seen.insert(key), "duplicate alias '{alias}' in profile {profile:?}");
                    assert!(
                        matches!(profile.resolve_oid(alias), Ok(oid) if Some(&oid) == object.base_oid().as_ref()),
                        "alias '{alias}' does not resolve to {:?} in profile {profile:?}",
                        object.mib_name,
                    );
                }
            }
        }
    }
}
