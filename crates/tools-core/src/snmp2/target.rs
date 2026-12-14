use crate::{Scn, snmp};

use super::{client::Endpoint, profiles::DeviceProfile};

/// An agent endpoint and the optional device context used to resolve its OIDs.
#[derive(Debug, Clone)]
pub struct Target {
    pub(super) endpoint: Endpoint,
    pub(super) profile: Option<&'static DeviceProfile>,
    pub(super) scn: Option<Scn>,
}

impl Target {
    /// Uses an IP address or hostname, with port 161 as the default.
    pub fn new(endpoint: impl Into<Endpoint>) -> Self {
        Self {
            endpoint: endpoint.into(),
            profile: None,
            scn: None,
        }
    }

    /// Selects the device profile.
    #[must_use]
    pub const fn with_profile(mut self, profile: &'static DeviceProfile) -> Self {
        self.profile = Some(profile);
        self
    }

    /// Supplies a known SCN for offline resolution.
    #[must_use]
    pub fn with_scn(mut self, scn: Scn) -> Self {
        self.scn = Some(scn);
        self
    }

    /// Returns the configured endpoint.
    pub const fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Returns the selected profile.
    pub const fn profile(&self) -> Option<&'static DeviceProfile> {
        self.profile
    }

    /// Returns the caller-supplied SCN.
    pub const fn scn(&self) -> Option<&Scn> {
        self.scn.as_ref()
    }

    pub(super) fn validate(mut self) -> Result<Self, snmp::SnmpInputError> {
        self.endpoint = snmp::target::validate_target(self.endpoint)?;
        Ok(self)
    }
}
