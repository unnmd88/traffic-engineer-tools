use std::net::SocketAddr;

use super::{
    plan::{GetItemsPlan, plan_get_items},
    target::{Target, parse_target},
};
use crate::snmp::{Community, OidValueDisplayFn, SnmpInputError, SnmpRequestOptions};

/// A declarative SNMP GET for one agent.
#[derive(Debug, Clone)]
pub struct SnmpGetRequest {
    /// The agent endpoint.
    pub target: Target,
    /// The community to send.
    pub community: Community,
    /// The name of the selected device profile.
    pub profile: Option<String>,
    /// A known SCN for all indexed items in this request.
    pub scn: Option<String>,
    /// The requested items, in order.
    pub items: Vec<ItemSpec>,
    /// Transport settings for this request.
    pub options: SnmpRequestOptions,
}

impl SnmpGetRequest {
    /// Describes a GET. Use [`crate::snmp::get`] to validate and execute it.
    ///
    /// Preparation discovers a missing SCN when an item requires it.
    pub fn new(
        target: impl Into<Target>,
        community: impl Into<Community>,
        items: impl IntoIterator<Item: Into<ItemSpec>>,
    ) -> Self {
        Self {
            target: target.into(),
            community: community.into(),
            profile: None,
            scn: None,
            items: items.into_iter().map(Into::into).collect(),
            options: SnmpRequestOptions::default(),
        }
    }

    pub(crate) fn plan(&self) -> Result<(SocketAddr, GetItemsPlan), SnmpInputError> {
        let address = parse_target(&self.target)?;
        let plan = plan_get_items(
            self.items.iter().cloned(),
            self.profile.as_deref(),
            self.scn.as_deref(),
        )?;
        Ok((address, plan))
    }
}

/// One item in a declarative GET request.
#[derive(Debug, Clone)]
pub struct ItemSpec {
    /// A numeric OID, MIB name, or profile alias.
    pub oid: String,
    /// An optional label for the result.
    pub label: Option<String>,
    /// Explicit UTC indexing for a numeric base or a UTC profile object.
    pub utc_index: Option<UtcIndexSpec>,
    /// How to decode the returned SNMP value.
    pub decoder: GetDecoder,
}

impl ItemSpec {
    /// Supplies an OID, MIB name, or alias for the planner to interpret.
    pub fn new(oid: impl Into<String>) -> Self {
        Self {
            oid: oid.into(),
            label: None,
            utc_index: None,
            decoder: GetDecoder::Profile,
        }
    }
}

impl From<&str> for ItemSpec {
    fn from(oid: &str) -> Self {
        Self::new(oid)
    }
}

impl From<String> for ItemSpec {
    fn from(oid: String) -> Self {
        Self::new(oid)
    }
}

/// Parameters of an explicit UTC SCN index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UtcIndexSpec {
    /// The decimal UTC timestamp index in `1..=86401`.
    /// Omit it for the current state (index `1`).
    pub timestamp: Option<String>,
}

/// How a GET item decodes its wire value.
#[derive(Debug, Clone, Copy)]
pub enum GetDecoder {
    /// Retain the raw value.
    Raw,
    /// Use the profile's decoder for the final instance, when available.
    Profile,
    /// Use the consumer's decoder.
    Custom(OidValueDisplayFn),
}
