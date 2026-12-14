use thiserror::Error;

use crate::snmp2::{
    ParseError, SnmpInputError, SnmpOid, SnmpValueType, Target,
    client::{PrepareError, Session, SessionOptions},
    objects::{AddressError, AddressPlan},
    site_id::PlannedDiscovery,
};

/// A scenario's configuration could not be planned offline.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PlanError {
    /// An invalid target or binding count.
    #[error(transparent)]
    Input(#[from] SnmpInputError),
    /// An address could not be planned.
    #[error("cannot plan SNMP binding {position}: {source}")]
    Address {
        /// Zero-based binding position.
        position: usize,
        /// Why the address was rejected.
        #[source]
        source: AddressError,
    },
    /// An instance needs an SCN and the target has no way to discover it.
    #[error(
        "SNMP binding {position} needs an SCN; supply one or select a profile with SCN discovery"
    )]
    DiscoveryUnavailable {
        /// Zero-based position of the first binding that needs an SCN.
        position: usize,
    },
    /// The profile's SCN discovery address could not be planned.
    #[error("cannot plan SCN discovery for profile {profile}: {source}")]
    DiscoveryAddress {
        /// Canonical profile name.
        profile: &'static str,
        /// Why the discovery address was rejected.
        #[source]
        source: AddressError,
    },
    /// A named SET addressed an object without a write definition.
    #[error("SNMP binding {position} references read-only object {object}")]
    ReadOnly {
        /// Zero-based binding position.
        position: usize,
        /// Canonical object name.
        object: &'static str,
    },
    /// The named object requires a different value type.
    #[error("SNMP binding {position} expects {expected}, got {actual}")]
    ValueType {
        /// Zero-based binding position.
        position: usize,
        /// The object's value type.
        expected: SnmpValueType,
        /// Type of the supplied value.
        actual: SnmpValueType,
    },
    /// Profile text encoding requires a named object.
    #[error("SNMP binding {0} needs a named object to encode its value")]
    MissingEncoder(usize),
    /// A supplied value cannot be encoded.
    #[error("cannot encode SNMP binding {position}: {source}")]
    Value {
        /// Zero-based binding position.
        position: usize,
        /// Why the value was rejected.
        #[source]
        source: ParseError,
    },
    /// The client cannot send this SET value.
    #[error("invalid wire value in SNMP binding {position}: {source}")]
    WireValue {
        /// Zero-based binding position.
        position: usize,
        /// Why the client rejected the value.
        #[source]
        source: SnmpInputError,
    },
    /// The target profile is absent or has no phase request procedure.
    #[error("select a profile with a phase request procedure")]
    UnsupportedPhase,
    /// A phase cannot be encoded for the selected profile.
    #[error("cannot encode phase at step {position}: {source}")]
    Phase {
        /// Zero-based step position, or zero for a single request.
        position: usize,
        /// Why the phase was rejected.
        #[source]
        source: ParseError,
    },
    /// The phase cycle contains no steps.
    #[error("a phase cycle needs at least one step")]
    EmptyCycle,
    /// The phase cycle step duration is zero.
    #[error("phase cycle step {0} must have a positive duration")]
    ZeroDuration(usize),
}

#[derive(Debug)]
pub(in crate::snmp2) struct RequestPlan<T> {
    target: Target,
    pub(in crate::snmp2) bindings: Vec<(AddressPlan, T)>,
    discovery: Option<(&'static str, PlannedDiscovery)>,
}

impl<T> RequestPlan<T> {
    pub(in crate::snmp2) fn new(
        target: Target,
        bindings: Vec<(AddressPlan, T)>,
    ) -> Result<Self, PlanError> {
        let pending = bindings
            .iter()
            .position(|(address, _)| address.pending_scn().is_some());
        let discovery = if let Some(position) = pending {
            let (profile, source) = target
                .profile()
                .and_then(|profile| profile.scn_discovery.map(|source| (profile.name(), source)))
                .ok_or(PlanError::DiscoveryUnavailable { position })?;
            let plan = source
                .plan()
                .map_err(|source| PlanError::DiscoveryAddress { profile, source })?;
            Some((profile, plan))
        } else {
            None
        };
        Ok(Self {
            target,
            bindings,
            discovery,
        })
    }

    pub(in crate::snmp2) fn addresses(&self) -> impl ExactSizeIterator<Item = &AddressPlan> {
        self.bindings.iter().map(|(address, _)| address)
    }

    pub(in crate::snmp2) async fn prepare(
        self,
        options: SessionOptions<'_>,
    ) -> Result<(Session, Vec<(SnmpOid, T)>), PrepareError> {
        let session = Session::open(self.target, options, self.discovery).await?;
        let bindings = self
            .bindings
            .into_iter()
            .map(|(address, value)| Ok((address.resolve(session.scn.as_ref())?, value)))
            .collect::<Result<_, AddressError>>()?;
        Ok((session, bindings))
    }
}
