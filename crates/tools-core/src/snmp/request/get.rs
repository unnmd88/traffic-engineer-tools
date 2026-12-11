use super::{
    plan::{GetItemsPlan, plan_get_items},
    prepare::{PreparedGet, SnmpRequestOptions, prepare_get_items},
    specifications::SnmpGetScenarioSpecification,
    target::{Target, validate_target},
};
use crate::snmp::{Community, DeviceProfile, SnmpError, SnmpInputError};

impl SnmpGetScenarioSpecification {
    /// Validates the scenario and plans its instance OIDs without network access.
    ///
    /// # Errors
    ///
    /// Returns an input error if the endpoint, profile, SCN, or an item is invalid,
    /// or if an indexed item needs discovery and the profile cannot provide it.
    pub fn plan(self) -> Result<SnmpGetScenarioPlan, SnmpInputError> {
        let target = validate_target(self.target)?;
        let items = plan_get_items(self.items, self.profile.as_deref(), self.scn.as_deref())?;
        let discovery_profile = items.discovery_profile()?;
        Ok(SnmpGetScenarioPlan {
            target,
            community: self.community,
            items,
            discovery_profile,
            options: self.options,
        })
    }
}

/// A validated SNMP GET scenario ready for network preparation.
#[derive(Debug, Clone)]
pub struct SnmpGetScenarioPlan {
    target: Target,
    community: Community,
    items: GetItemsPlan,
    discovery_profile: Option<&'static DeviceProfile>,
    options: SnmpRequestOptions,
}

impl SnmpGetScenarioPlan {
    /// Opens the client and discovers the SCN when required by the plan.
    ///
    /// # Errors
    ///
    /// Returns an error if the transport cannot be opened, discovery fails, or
    /// the discovered SCN produces an invalid instance OID.
    pub async fn prepare(self) -> Result<PreparedGet, SnmpError> {
        prepare_get_items(
            self.target,
            self.community,
            self.items,
            self.discovery_profile,
            self.options,
        )
        .await
    }
}
