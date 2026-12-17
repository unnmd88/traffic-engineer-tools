//! Offline planning of SNMP requests, split by readiness to execute.
//!
//! [`plan`] resolves addresses into OIDs without any network access. The result
//! is either [`Plan::Ready`], when every instance OID is complete, or
//! [`Plan::Pending`], when one or more UTC objects still need a site (SCN).
//! Complete a pending plan with [`Pending::resolve`] (discover + apply) or
//! [`Pending::with_scn`] (apply a known SCN). Executors ([`PreparedGet`] and
//! [`PreparedSet`]) then run the ready plan against a client.

use std::num::NonZeroU32;

use thiserror::Error;

use crate::Scn;

use super::{
    SnmpError, SnmpOid,
    client::SnmpClient,
    objects::{Address, AddressError, Object, ObjectAddress, UtcTimestamp},
    profiles::DeviceProfile,
};

mod get;
mod set;

pub use get::{GetSample, PreparedGet};
pub use set::{PreparedSet, SetValue};

/// An OID produced by planning an address: complete, or awaiting a site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlannedOid {
    /// A complete instance OID.
    Ready(SnmpOid),
    /// A UTC instance that still needs its site identifier.
    NeedsSite {
        /// The base OID to which the UTC index will be appended.
        base: SnmpOid,
        /// The selected UTC timestamp.
        timestamp: UtcTimestamp,
    },
}

impl PlannedOid {
    /// Returns whether this OID still needs a site identifier.
    pub(crate) fn needs_site(&self) -> bool {
        matches!(self, Self::NeedsSite { .. })
    }

    /// Completes this OID, using the supplied site identifier for a pending
    /// UTC instance.
    ///
    /// # Errors
    ///
    /// Returns an error if the completed UTC instance OID is invalid.
    pub(crate) fn resolve(&self, scn: &Scn) -> Result<SnmpOid, AddressError> {
        match self {
            Self::Ready(oid) => Ok(oid.clone()),
            Self::NeedsSite { base, timestamp } => build_utc_oid(base, *timestamp, scn),
        }
    }
}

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

/// A plan whose every OID is complete and ready to execute.
#[derive(Debug, Clone)]
pub struct Ready {
    /// The resolved items in input order.
    pub items: Vec<ReadyItem>,
}

/// A plan that still needs an SCN for one or more UTC OIDs.
#[derive(Debug, Clone)]
pub struct Pending {
    profile: &'static DeviceProfile,
    items: Vec<PlannedItem>,
}

impl Pending {
    /// Whether the profile can discover the missing SCN.
    pub fn can_discover_scn(&self) -> bool {
        self.profile.supports_scn_discovery()
    }

    /// Reads the missing SCN through an open client.
    ///
    /// # Errors
    ///
    /// Returns an error if the discovery exchange fails.
    pub async fn discover_scn(&self, client: &SnmpClient) -> Result<Scn, SnmpError> {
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
        Ok(Ready { items })
    }

    /// Discovers the SCN and completes every pending OID in one step.
    ///
    /// # Errors
    ///
    /// Returns an error if discovery fails or the discovered SCN produces an
    /// OID that exceeds the SNMP OID limit.
    pub async fn resolve(&self, client: &SnmpClient) -> Result<Ready, ResolveError> {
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
    Pending(Pending),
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

/// Plans instance OIDs offline in input order.
///
/// Each [`PlanItem`] pairs an [`Address`] with an optional result label. Named
/// addresses use the selected profile. A UTC object without a site leaves the
/// plan [`Plan::Pending`]; complete it with [`Pending::resolve`] or
/// [`Pending::with_scn`]. Every item keeps its registry [`Object`] when one is
/// recognized, so executors can derive decoding or value encoding, and its
/// result name: the supplied label, or the object's canonical name.
///
/// # Errors
///
/// Returns an error for an empty list or for the first invalid address.
pub fn plan(
    profile: Option<&'static DeviceProfile>,
    items: impl IntoIterator<Item = PlanItem>,
) -> Result<Plan, PlanError> {
    let items = items
        .into_iter()
        .enumerate()
        .map(|(position, item)| {
            let PlanItem { address, label } = item;
            let (oid, object) = plan_address(profile, address).map_err(|source| {
                PlanError::Address {
                    position,
                    source: Box::new(source),
                }
            })?;
            let name = label.or_else(|| object.map(|object| object.name().to_owned()));
            Ok(PlannedItem { oid, object, name })
        })
        .collect::<Result<Vec<_>, PlanError>>()?;

    if items.is_empty() {
        return Err(PlanError::Empty);
    }
    if items.iter().any(|item| item.oid.needs_site()) {
        // Every pending OID originates from a named address, which already
        // required a profile during address resolution.
        let profile = profile.expect("a pending plan requires a selected profile");
        Ok(Plan::Pending(Pending { profile, items }))
    } else {
        let items = items
            .into_iter()
            .map(|item| ReadyItem {
                oid: match item.oid {
                    PlannedOid::Ready(oid) => oid,
                    PlannedOid::NeedsSite { .. } => unreachable!("checked above"),
                },
                object: item.object,
                name: item.name,
            })
            .collect();
        Ok(Plan::Ready(Ready { items }))
    }
}

/// Resolves one address into its OID recipe and, when a profile object is
/// involved, that object.
pub(crate) fn plan_address(
    profile: Option<&DeviceProfile>,
    address: Address,
) -> Result<(PlannedOid, Option<&'static Object>), AddressError> {
    match address {
        Address::Oid(oid) => {
            oid.validate()?;
            // Read-only enrichment: recognize a literal instance for decoding.
            let object = profile.and_then(|profile| profile.object_by_instance(&oid));
            Ok((PlannedOid::Ready(oid), object))
        }
        Address::UtcBase {
            base,
            timestamp,
            site,
        } => {
            let object = profile.and_then(|profile| profile.object_by_base(&base));
            let oid = build_utc_oid(&base, timestamp, &site)?;
            Ok((PlannedOid::Ready(oid), object))
        }
        Address::Named { object } => {
            let object = lookup_object(profile, &object)?;
            Ok((plan_default_object_oid(object)?, Some(object)))
        }
        Address::NamedUtc { object, timestamp } => {
            let object = lookup_object(profile, &object)?;
            Ok((plan_utc_timestamp(object, timestamp)?, Some(object)))
        }
        Address::NamedUtcSite {
            object,
            timestamp,
            site,
        } => {
            let object = lookup_object(profile, &object)?;
            Ok((plan_utc_site(object, timestamp, &site)?, Some(object)))
        }
        Address::NamedRing { object, ring } => {
            let object = lookup_object(profile, &object)?;
            Ok((plan_ring(object, ring)?, Some(object)))
        }
    }
}

/// Looks up a selector as a name/alias or a numeric base OID in the profile.
fn lookup_object(
    profile: Option<&DeviceProfile>,
    selector: &str,
) -> Result<&'static Object, AddressError> {
    let profile = profile.ok_or_else(|| AddressError::MissingProfile(selector.to_owned()))?;
    if SnmpOid::looks_numeric(selector) {
        let base = SnmpOid::parse(selector)?;
        profile
            .object_by_base(&base)
            .ok_or(AddressError::UnknownBase {
                profile: profile.name(),
                base,
            })
    } else {
        profile
            .object(selector)
            .ok_or_else(|| AddressError::UnknownObject {
                profile: profile.name(),
                object: selector.to_owned(),
            })
    }
}

/// Builds the OID recipe for a named object's default instance.
pub(crate) fn plan_default_object_oid(object: &Object) -> Result<PlannedOid, AddressError> {
    match object.address {
        ObjectAddress::Scalar(base) => {
            Ok(PlannedOid::Ready(oid_from_arcs(base.iter().copied().chain([0]))))
        }
        ObjectAddress::Utc(base) => Ok(PlannedOid::NeedsSite {
            base: oid_from_arcs(base.iter().copied()),
            timestamp: UtcTimestamp::CURRENT,
        }),
        ObjectAddress::Ring { .. } => Err(AddressError::MissingRing(object.name())),
    }
}

/// Builds the OID recipe for a named UTC object at an explicit timestamp,
/// leaving the site identifier pending.
fn plan_utc_timestamp(
    object: &Object,
    timestamp: UtcTimestamp,
) -> Result<PlannedOid, AddressError> {
    let ObjectAddress::Utc(base) = object.address else {
        return Err(AddressError::UnexpectedUtcIndex(object.name()));
    };
    let base = oid_from_arcs(base.iter().copied());
    // A pending UTC index still needs room for the timestamp, the length arc,
    // and at least one site byte.
    validate_utc_base(&base, 1)?;
    Ok(PlannedOid::NeedsSite { base, timestamp })
}

/// Builds the OID recipe for a named UTC object with an explicit site.
fn plan_utc_site(
    object: &Object,
    timestamp: UtcTimestamp,
    site: &Scn,
) -> Result<PlannedOid, AddressError> {
    let ObjectAddress::Utc(base) = object.address else {
        return Err(AddressError::UnexpectedUtcIndex(object.name()));
    };
    build_utc_oid(&oid_from_arcs(base.iter().copied()), timestamp, site).map(PlannedOid::Ready)
}

/// Builds the OID recipe for a named ring object.
fn plan_ring(object: &Object, ring: NonZeroU32) -> Result<PlannedOid, AddressError> {
    let ObjectAddress::Ring { prefix, suffix } = object.address else {
        return Err(AddressError::UnexpectedRing(object.name()));
    };
    let oid = oid_from_arcs(
        prefix
            .iter()
            .copied()
            .chain([ring.get()])
            .chain(suffix.iter().copied()),
    );
    oid.validate()?;
    Ok(PlannedOid::Ready(oid))
}

/// Builds a full instance OID from a base OID, a UTC timestamp, and a site identifier.
pub(crate) fn build_utc_oid(
    base: &SnmpOid,
    timestamp: UtcTimestamp,
    scn: &Scn,
) -> Result<SnmpOid, AddressError> {
    validate_utc_base(base, scn.len())?;
    let length = u32::try_from(scn.len())
        .map_err(|_| AddressError::UtcAddressTooLong(base.clone(), scn.len()))?;
    let arcs = base
        .inner()
        .arcs()
        .iter()
        .copied()
        .chain([timestamp.arc(), length])
        .chain(scn.iter_bytes().map(u32::from));
    let oid = oid_from_arcs(arcs);
    oid.validate()?;
    Ok(oid)
}

fn validate_utc_base(base: &SnmpOid, scn_len: usize) -> Result<(), AddressError> {
    base.validate()?;
    let remaining = async_snmp::oid::MAX_OID_LEN.saturating_sub(base.inner().len());
    if scn_len > remaining.saturating_sub(2) {
        return Err(AddressError::UtcAddressTooLong(base.clone(), scn_len));
    }
    Ok(())
}

fn oid_from_arcs(arcs: impl IntoIterator<Item = u32>) -> SnmpOid {
    SnmpOid::new(async_snmp::Oid::new(arcs))
}
