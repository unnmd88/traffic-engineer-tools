//! Resolves addresses into OID recipes and builds the plan.

use std::num::NonZeroU32;

use crate::Scn;

use super::{
    model::{NeedsScn, Plan, PlanError, PlanItem, PlannedItem, Ready, ReadyItem},
    oid::{PlannedOid, build_utc_oid, oid_from_arcs, validate_utc_base},
};

use crate::snmp2::{
    SnmpOid,
    objects::{Address, AddressError, Object, ObjectAddress, UtcTimestamp},
    profiles::DeviceProfile,
};

/// Plans instance OIDs offline in input order.
///
/// Each [`PlanItem`] pairs an [`Address`] with an optional result label. Named
/// addresses use the selected profile. A UTC object without a site leaves the
/// plan [`Plan::NeedsScn`]; complete it with [`NeedsScn::resolve`] or
/// [`NeedsScn::with_scn`]. Every item keeps its registry [`Object`] when one is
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
        Ok(Plan::NeedsScn(NeedsScn::new(profile, items)))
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
        Ok(Plan::Ready(Ready::new(items)))
    }
}

/// Resolves one address into its OID recipe and, when a profile object is
/// involved, that object.
fn plan_address(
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
fn plan_default_object_oid(object: &Object) -> Result<PlannedOid, AddressError> {
    match object.address {
        ObjectAddress::Scalar(base) => {
            let oid = oid_from_arcs(base.iter().copied().chain([0]));
            oid.validate()?;
            Ok(PlannedOid::Ready(oid))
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
