use std::net::SocketAddr;

use crate::{
    Scn,
    snmp2::{
        BusinessValue, ParseError, SnmpError, SnmpInputError, SnmpOid, SnmpValue, Target,
        client::{PrepareError, ReadSession, Session},
        objects::{Address, AddressPlan, Object, plan_address},
    },
};

use super::{PlanError, RequestPlan, ScenarioDescriptor};

/// Reads one or more objects from an SNMP agent.
#[derive(Debug)]
pub struct Get {
    target: Target,
    addresses: Vec<Address>,
}

impl Get {
    /// Built-in catalog entry for this scenario.
    pub const DESCRIPTOR: &'static ScenarioDescriptor = &ScenarioDescriptor {
        id: "get",
        description: "Read a batch of SNMP instances.",
        requires_phase_control: false,
    };

    /// Describes the target and the instances in request order.
    pub fn new(target: Target, addresses: impl IntoIterator<Item = Address>) -> Self {
        Self {
            target,
            addresses: addresses.into_iter().collect(),
        }
    }

    /// Validates the request and resolves the addresses as far as offline inputs allow.
    pub fn plan(self) -> Result<GetPlan, PlanError> {
        let target = self.target.validate()?;
        if self.addresses.is_empty() {
            return Err(SnmpInputError::EmptyRequest.into());
        }
        let bindings = self
            .addresses
            .into_iter()
            .enumerate()
            .map(|(position, address)| {
                let plan = plan_address(target.profile(), address, target.scn())
                    .map_err(|source| PlanError::Address { position, source })?;
                let object = plan.object();
                Ok((plan, object))
            })
            .collect::<Result<_, PlanError>>()?;
        Ok(GetPlan(RequestPlan::new(target, bindings)?))
    }
}

/// An offline GET plan in request order.
#[derive(Debug)]
pub struct GetPlan(RequestPlan<Option<&'static Object>>);

impl GetPlan {
    /// Returns the address plan for each binding.
    pub fn addresses(&self) -> impl ExactSizeIterator<Item = &AddressPlan> {
        self.0.addresses()
    }

    /// Opens a read session and completes any pending instance OIDs.
    pub async fn prepare(self, options: &ReadSession) -> Result<PreparedGet, PrepareError> {
        let (session, bindings) = self.0.prepare(options.options()).await?;
        let (oids, objects) = bindings.into_iter().unzip();
        Ok(PreparedGet {
            session,
            oids,
            objects,
        })
    }
}

/// One GET result, retaining the raw value even if profile decoding fails.
#[derive(Debug)]
pub struct GetSample {
    /// Object definition for a named request.
    pub object: Option<&'static Object>,
    /// Instance OID returned by the agent.
    pub oid: SnmpOid,
    /// Raw SNMP value.
    pub raw_value: SnmpValue,
    /// Profile decoding result, when the object supplies a decoder.
    pub decoded: Option<Result<BusinessValue, ParseError>>,
}

/// A GET session and its resolved bindings.
pub struct PreparedGet {
    session: Session,
    oids: Vec<SnmpOid>,
    objects: Vec<Option<&'static Object>>,
}

impl PreparedGet {
    /// Returns the agent address used by the session.
    pub fn peer_addr(&self) -> SocketAddr {
        self.session.peer_addr()
    }

    /// Returns the supplied or discovered SCN.
    pub const fn scn(&self) -> Option<&Scn> {
        self.session.scn.as_ref()
    }

    /// Returns the resolved OIDs in request order.
    pub fn oids(&self) -> &[SnmpOid] {
        &self.oids
    }

    /// Reads the prepared addresses once. The session can be used again.
    pub async fn execute(&self) -> Result<Vec<GetSample>, SnmpError> {
        let reply = self.session.client.get_many(&self.oids).await?;
        Ok(reply
            .into_iter()
            .zip(&self.objects)
            .map(|(binding, &object)| GetSample {
                object,
                decoded: object
                    .and_then(|object| object.decode)
                    .map(|decode| decode(&binding.value)),
                oid: binding.oid,
                raw_value: binding.value,
            })
            .collect())
    }
}
