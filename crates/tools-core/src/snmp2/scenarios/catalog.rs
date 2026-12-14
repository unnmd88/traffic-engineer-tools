use crate::snmp2::profiles::DeviceProfile;

use super::{Get, PhaseCycle, RequestPhase, Set};

/// Offline metadata for a built-in scenario.
#[derive(Debug)]
pub struct ScenarioDescriptor {
    /// Identifier used to look up this scenario.
    pub id: &'static str,
    /// What one execution of this scenario does.
    pub description: &'static str,
    pub(super) requires_phase_control: bool,
}

impl ScenarioDescriptor {
    /// Checks the selected profile's capabilities offline.
    ///
    /// GET and SET are available without a profile when using numeric OIDs.
    pub fn supports(&self, profile: Option<&DeviceProfile>) -> bool {
        !self.requires_phase_control || profile.is_some_and(DeviceProfile::supports_phase_requests)
    }
}

/// Lists all built-in scenarios.
pub const fn catalog() -> &'static [&'static ScenarioDescriptor] {
    &[
        Get::DESCRIPTOR,
        Set::DESCRIPTOR,
        RequestPhase::DESCRIPTOR,
        PhaseCycle::DESCRIPTOR,
    ]
}

/// Looks up a built-in scenario by its identifier.
pub fn find(id: &str) -> Option<&'static ScenarioDescriptor> {
    catalog().iter().copied().find(|scenario| scenario.id == id)
}
