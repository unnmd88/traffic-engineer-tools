use std::net::SocketAddr;

use crate::{
    Scn,
    snmp::{
        Community, DeviceProfile, OidValueDisplayFn, PlannedOid, SnmpClient, SnmpError,
        SnmpInputError, SnmpOid, SnmpRequestOptions, Target, TargetSpec,
        addressing::{discovery_profile, plan_item_oid},
        site_id::discover_scn,
        target::{ResolvedTarget, parse_scn, resolve_profile},
        transport::connect,
    },
};

use super::{
    response::SnmpGetSample,
    specifications::{GetItemSpec, ValueDecoder},
};

/// A declarative GET request for one SNMP agent.
#[derive(Debug, Clone)]
pub struct GetRequest {
    pub(super) target: TargetSpec,
    pub(super) community: Community,
    pub(super) items: Vec<GetItemSpec>,
}

impl GetRequest {
    /// Describes the objects to read from an endpoint or a configured SNMP target.
    pub fn new(
        target: impl Into<TargetSpec>,
        community: impl Into<Community>,
        items: impl IntoIterator<Item: Into<GetItemSpec>>,
    ) -> Self {
        Self {
            target: target.into(),
            community: community.into(),
            items: items.into_iter().map(Into::into).collect(),
        }
    }

    /// Validates the request and resolves everything possible without network access.
    ///
    /// # Errors
    ///
    /// Returns an error if the target or any item is invalid, or the request is empty.
    pub fn plan(self) -> Result<GetPlan, SnmpInputError> {
        let target = self.target.resolve()?;
        if self.items.is_empty() {
            return Err(SnmpInputError::EmptyRequest);
        }
        let mut items = plan_get(target.profile, self.items)?;
        if let Some(scn) = &target.scn {
            items.bind_scn(scn)?;
        }
        Ok(GetPlan {
            target,
            community: self.community,
            items,
        })
    }

    /// Plans, prepares, and executes the request once.
    ///
    /// # Errors
    ///
    /// Returns an error if planning, preparation, or execution fails.
    pub async fn run(self, options: SnmpRequestOptions) -> Result<Vec<SnmpGetSample>, SnmpError> {
        self.plan()?.prepare(options).await?.execute().await
    }
}

/// A GET validated offline, with any pending SCN bindings.
#[derive(Debug, Clone)]
pub struct GetPlan {
    pub(super) target: ResolvedTarget,
    community: Community,
    items: GetItemsPlan,
}

impl GetPlan {
    /// Returns the validated endpoint before network resolution.
    pub const fn target(&self) -> &Target {
        &self.target.endpoint
    }

    /// Returns the selected profile, if any.
    pub const fn profile(&self) -> Option<&'static DeviceProfile> {
        self.target.profile
    }

    /// Returns the SCN supplied to the plan, if any.
    pub const fn scn(&self) -> Option<&Scn> {
        self.target.scn.as_ref()
    }

    /// Returns the planned items in request order.
    pub fn items(&self) -> &[PlannedGetItem] {
        self.items.items()
    }

    /// Iterates over instance OIDs and any OIDs waiting for an SCN.
    pub fn oids(&self) -> impl ExactSizeIterator<Item = &PlannedOid> {
        self.items().iter().map(|item| &item.oid)
    }

    /// Whether one or more items still need an SCN.
    pub fn needs_scn(&self) -> bool {
        self.items.needs_scn()
    }

    /// Whether preparation can discover the SCN for the pending items.
    pub fn can_discover_scn(&self) -> bool {
        self.needs_scn()
            && self
                .profile()
                .is_some_and(DeviceProfile::supports_scn_discovery)
    }

    /// Completes pending OIDs with an SCN supplied by the caller.
    ///
    /// Already resolved OIDs retain their indices.
    ///
    /// # Errors
    ///
    /// Returns an item error if the resulting instance OID is invalid.
    pub fn with_scn(mut self, scn: &Scn) -> Result<Self, SnmpInputError> {
        if self.needs_scn() {
            self.items.bind_scn(scn)?;
            self.target.scn = Some(scn.clone());
        }
        Ok(self)
    }

    /// Checks offline whether preparation can resolve every pending SCN index.
    ///
    /// # Errors
    ///
    /// Returns an item error when a pending OID needs an externally supplied SCN.
    pub fn validate_discovery(&self) -> Result<(), SnmpInputError> {
        self.items.discovery_profile().map(|_| ())
    }

    /// Opens the client and discovers the SCN if any pending OID requires it.
    ///
    /// # Errors
    ///
    /// Returns an error if an SCN is required and unavailable, the transport or
    /// discovery fails, or the discovered SCN produces invalid addressing.
    pub async fn prepare(self, options: SnmpRequestOptions) -> Result<PreparedGet, SnmpError> {
        let discovery = self.items.discovery_profile()?;
        tracing::info!("Creating SNMP read client");
        let client = connect(self.target.endpoint, self.community, options).await?;
        let discovered_scn = discover_scn(discovery, &client).await?;
        let mut items = self.items;
        if let Some(scn) = &discovered_scn {
            items.bind_scn(scn)?;
        }
        Ok(PreparedGet::new(client, items, self.target.scn.or(discovered_scn)))
    }
}

/// One GET item resolved as far as the supplied parameters allow.
#[derive(Debug, Clone)]
pub struct PlannedGetItem {
    oid: PlannedOid,
    input: GetItemSpec,
}

impl PlannedGetItem {
    /// Returns the final instance OID when all required inputs are available.
    pub fn instance_oid(&self) -> Option<&SnmpOid> {
        self.oid.instance_oid()
    }

    /// Returns the base OID and wire timestamp if this item still needs an SCN.
    pub fn pending_scn(&self) -> Option<(&SnmpOid, u32)> {
        self.oid.pending_scn()
    }

    /// Returns the caller-supplied result label, if any.
    pub fn label(&self) -> Option<&str> {
        self.input.label.as_deref()
    }

    pub(crate) const fn input(&self) -> &GetItemSpec {
        &self.input
    }

    fn into_parts(self) -> (SnmpOid, Option<String>, ValueDecoder) {
        (self.oid.into_oid(), self.input.label, self.input.decoder)
    }
}

/// The result of resolving the items of a GET without network access.
#[derive(Debug, Clone)]
pub struct GetItemsPlan {
    profile: Option<&'static DeviceProfile>,
    items: Vec<PlannedGetItem>,
}

impl GetItemsPlan {
    /// Returns the selected profile, if any.
    pub const fn profile(&self) -> Option<&'static DeviceProfile> {
        self.profile
    }

    /// Returns the items in input order.
    pub fn items(&self) -> &[PlannedGetItem] {
        &self.items
    }

    /// Whether any item still depends on an SCN.
    pub fn needs_scn(&self) -> bool {
        self.items.iter().any(|item| item.pending_scn().is_some())
    }

    /// Completes all pending OIDs with a known SCN, without network access.
    ///
    /// # Errors
    ///
    /// Returns an item error if the resulting instance OID is invalid.
    pub fn with_scn(mut self, scn: &Scn) -> Result<Self, SnmpInputError> {
        self.bind_scn(scn)?;
        Ok(self)
    }

    fn bind_scn(&mut self, scn: &Scn) -> Result<(), SnmpInputError> {
        for item in &mut self.items {
            item.oid.bind_utc_scn(scn)?;
        }
        Ok(())
    }

    fn discovery_profile(&self) -> Result<Option<&'static DeviceProfile>, SnmpInputError> {
        discovery_profile(self.profile, self.items.iter().map(|item| &item.oid))
    }

    fn into_items(self) -> Vec<PlannedGetItem> {
        self.items
    }
}

/// Resolves GET items independently of any endpoint, credentials, or network access.
///
/// Numeric OIDs are used as supplied unless an explicit UTC index is requested.
/// Names and aliases use the selected profile. If an item needs an SCN and none
/// is supplied, use [`GetItemsPlan::with_scn`] to finish it.
///
/// # Errors
///
/// Returns an error if the profile, SCN, or any of the items is invalid.
pub fn plan_get_items(
    items: impl IntoIterator<Item: Into<GetItemSpec>>,
    profile: Option<&str>,
    scn: Option<&str>,
) -> Result<GetItemsPlan, SnmpInputError> {
    let profile = resolve_profile(profile)?;
    let scn = scn.map(parse_scn).transpose()?;
    let plan = plan_get(profile, items.into_iter().map(Into::into))?;
    match scn {
        Some(scn) => plan.with_scn(&scn),
        None => Ok(plan),
    }
}

fn plan_get(
    profile: Option<&'static DeviceProfile>,
    items: impl IntoIterator<Item = GetItemSpec>,
) -> Result<GetItemsPlan, SnmpInputError> {
    let items = items
        .into_iter()
        .enumerate()
        .map(|(pos, item)| plan_get_item(profile, pos, item))
        .collect::<Result<_, _>>()?;
    Ok(GetItemsPlan { profile, items })
}

fn plan_get_item(
    profile: Option<&DeviceProfile>,
    pos: usize,
    item: GetItemSpec,
) -> Result<PlannedGetItem, SnmpInputError> {
    Ok(PlannedGetItem {
        oid: plan_item_oid(profile, pos, &item.oid, item.utc_index.as_ref())?,
        input: item,
    })
}

/// An SNMP GET with its client, instance OIDs, and response parsers prepared.
#[derive(derive_more::Debug)]
pub struct PreparedGet {
    #[debug(skip)]
    client: SnmpClient,
    scn: Option<Scn>,
    oids: Vec<async_snmp::Oid>,
    fields: Vec<PreparedGetFields>,
}

#[derive(Debug)]
struct PreparedGetFields {
    name: Option<String>,
    decoder: Option<OidValueDisplayFn>,
}

impl PreparedGet {
    fn new(client: SnmpClient, plan: GetItemsPlan, scn: Option<Scn>) -> Self {
        let profile = plan.profile();
        let (oids, fields) = plan
            .into_items()
            .into_iter()
            .map(|item| {
                let (oid, label, decoding) = item.into_parts();
                let object = profile.and_then(|profile| profile.find_instance(&oid));
                let decoder = match decoding {
                    ValueDecoder::Raw => None,
                    ValueDecoder::Profile => object.and_then(|object| object.read?.interpret),
                    ValueDecoder::Custom(decoder) => Some(decoder),
                };
                let name = label.or_else(|| object?.mib_name.map(str::to_owned));
                (oid.inner().clone(), PreparedGetFields { name, decoder })
            })
            .unzip();
        Self {
            client,
            scn,
            oids,
            fields,
        }
    }

    /// Returns the resolved UDP address of the agent.
    pub fn peer_addr(&self) -> SocketAddr {
        self.client.socket_addr()
    }

    /// Returns the supplied or discovered SCN.
    pub const fn scn(&self) -> Option<&Scn> {
        self.scn.as_ref()
    }

    /// Iterates over final instance OIDs in request order.
    pub fn oids(&self) -> impl ExactSizeIterator<Item = SnmpOid> + '_ {
        self.oids.iter().cloned().map(SnmpOid::new)
    }

    /// Reads the prepared OIDs, returning raw values and any parsed values.
    ///
    /// Each sample retains its raw value and reports a parser failure in
    /// [`SnmpGetSample::decode_error`]. This operation can be called repeatedly.
    ///
    /// # Errors
    ///
    /// Returns an error if the GET exchange fails.
    pub async fn execute(&self) -> Result<Vec<SnmpGetSample>, SnmpError> {
        let varbinds = self.client.get_wire_oids(&self.oids).await?;

        Ok(varbinds
            .into_iter()
            .zip(&self.fields)
            .map(|(varbind, fields)| {
                let (value, decode_error) =
                    match fields.decoder.map(|decode| decode(&varbind.value)) {
                        Some(Ok(value)) => (Some(value), None),
                        Some(Err(error)) => (None, Some(Box::new(error))),
                        None => (None, None),
                    };
                SnmpGetSample {
                    oid_name: fields.name.clone(),
                    oid: varbind.oid,
                    raw_value: varbind.value,
                    value,
                    decode_error,
                }
            })
            .collect())
    }
}
