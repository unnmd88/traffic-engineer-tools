//! The plan data model: input items, resolved items, and readiness states.

use thiserror::Error;

use crate::Scn;

use super::oid::PlannedOid;

use crate::snmp2::{
    SnmpError, SnmpOid,
    client::Client,
    objects::{Address, AddressError, Object},
    profiles::DeviceProfile,
};

/// A request could not be planned offline.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PlanError {
    /// The list contains no items.
    #[error("provide at least one SNMP item")]
    Empty,
    /// An address could not be planned.
    #[error("cannot plan SNMP item {position}: {source}")]
    Address {
        /// Zero-based item position.
        position: usize,
        /// Why the address was rejected.
        #[source]
        source: Box<AddressError>,
    },
}

/// A pending plan could not be completed with an SCN.
#[derive(Debug, Error)]
pub enum ResolveError {
    /// SCN discovery failed.
    #[error(transparent)]
    Discovery(#[from] SnmpError),
    /// The discovered SCN could not be applied to an OID.
    #[error(transparent)]
    Address(#[from] AddressError),
}

/// One planned item: a possibly-incomplete OID, its registry object, and its result name.
#[derive(Debug, Clone)]
pub(crate) struct PlannedItem {
    pub(crate) oid: PlannedOid,
    pub(crate) object: Option<&'static Object>,
    pub(crate) name: Option<String>,
}

/// One resolved item: a complete OID, its registry object, and its result name.
#[derive(Debug, Clone)]
pub struct ReadyItem {
    /// The complete instance OID.
    pub oid: SnmpOid,
    /// The profile object recognized for this instance, if any.
    pub object: Option<&'static Object>,
    /// The result name: the caller label, or the object's canonical name.
    pub name: Option<String>,
}

/// A plan whose OIDs are complete, validated, and ready to execute.
#[derive(Debug, Clone)]
pub struct Ready {
    items: Vec<ReadyItem>,
}

impl Ready {
    pub(super) fn new(items: Vec<ReadyItem>) -> Self {
        Self { items }
    }

    /// Returns the resolved items in input order.
    pub fn items(&self) -> &[ReadyItem] {
        &self.items
    }

    pub(super) fn into_items(self) -> Vec<ReadyItem> {
        self.items
    }
}

/// A plan that still needs an SCN for one or more UTC OIDs.
#[derive(Debug, Clone)]
pub struct NeedsScn {
    profile: &'static DeviceProfile,
    items: Vec<PlannedItem>,
}

impl NeedsScn {
    /// Builds a pending plan from its profile and planned items.
    pub(crate) fn new(profile: &'static DeviceProfile, items: Vec<PlannedItem>) -> Self {
        Self { profile, items }
    }

    /// Whether the profile can discover the missing SCN.
    pub fn can_discover_scn(&self) -> bool {
        self.profile.supports_scn_discovery()
    }

    /// Reads the missing SCN through an open client.
    ///
    /// # Errors
    ///
    /// Returns an error if the discovery exchange fails.
    pub async fn discover_scn(&self, client: &Client) -> Result<Scn, SnmpError> {
        self.profile.discover_scn(client).await
    }

    /// Completes every pending OID with the supplied SCN.
    ///
    /// # Errors
    ///
    /// Returns an error if a UTC instance OID exceeds the SNMP OID limit.
    pub fn with_scn(&self, scn: &Scn) -> Result<Ready, AddressError> {
        let items = self
            .items
            .iter()
            .map(|item| {
                let oid = item.oid.resolve(scn)?;
                Ok(ReadyItem {
                    oid,
                    object: item.object,
                    name: item.name.clone(),
                })
            })
            .collect::<Result<Vec<_>, AddressError>>()?;
        Ok(Ready::new(items))
    }

    /// Discovers the SCN and completes every pending OID in one step.
    ///
    /// # Errors
    ///
    /// Returns an error if discovery fails or the discovered SCN produces an
    /// OID that exceeds the SNMP OID limit.
    pub async fn resolve(&self, client: &Client) -> Result<Ready, ResolveError> {
        let scn = self.discover_scn(client).await?;
        self.with_scn(&scn).map_err(Into::into)
    }
}

/// A plan, either ready to execute or awaiting an SCN.
#[derive(Debug, Clone)]
pub enum Plan {
    /// Every OID is complete.
    Ready(Ready),
    /// One or more OIDs still need an SCN.
    NeedsScn(NeedsScn),
}

impl Plan {
    /// Completes any pending OIDs with an already known SCN, without network access.
    ///
    /// A ready plan is returned as is.
    ///
    /// # Errors
    ///
    /// Returns an error if a UTC instance OID exceeds the SNMP OID limit.
    pub fn with_scn(self, scn: &Scn) -> Result<Ready, AddressError> {
        match self {
            Self::Ready(ready) => Ok(ready),
            Self::NeedsScn(pending) => pending.with_scn(scn),
        }
    }

    /// Discovers the SCN through the supplied client if any OIDs still need it.
    ///
    /// A ready plan is returned without contacting the agent.
    ///
    /// # Errors
    ///
    /// Returns an error if discovery fails or the discovered SCN produces an
    /// OID that exceeds the SNMP OID limit.
    pub async fn resolve(self, client: &Client) -> Result<Ready, ResolveError> {
        match self {
            Self::Ready(ready) => Ok(ready),
            Self::NeedsScn(pending) => pending.resolve(client).await,
        }
    }
}

/// An address to plan, paired with an optional result label.
#[derive(Debug, Clone)]
pub struct PlanItem {
    /// The address to resolve into an instance OID.
    pub address: Address,
    /// The result label; when `None`, the object's canonical name is used.
    pub label: Option<String>,
}

impl PlanItem {
    /// Pairs an address with an optional result label.
    pub fn new(address: Address, label: Option<String>) -> Self {
        Self { address, label }
    }
}

impl From<Address> for PlanItem {
    fn from(address: Address) -> Self {
        Self::new(address, None)
    }
}
