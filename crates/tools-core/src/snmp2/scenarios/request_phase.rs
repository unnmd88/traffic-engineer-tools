use std::net::SocketAddr;

use crate::{
    Scn,
    snmp2::{
        SnmpOid, SnmpValue, Target,
        client::{PrepareError, WriteSession},
        objects::AddressPlan,
        phase::{PhasePlan, PreparedPhase},
    },
    stage::Stage,
};

use super::{PhaseExecutionError, PlanError, ScenarioDescriptor};

/// Requests one phase using the controller's profile.
#[derive(Debug)]
pub struct RequestPhase {
    target: Target,
    stage: Stage,
}

impl RequestPhase {
    /// Built-in catalog entry for this scenario.
    pub const DESCRIPTOR: &'static ScenarioDescriptor = &ScenarioDescriptor {
        id: "request_phase",
        description: "Send one phase request and wait for its acknowledgement.",
        requires_phase_control: true,
    };

    /// Describes a phase request for a profiled controller.
    pub fn new(target: Target, stage: Stage) -> Self {
        Self { target, stage }
    }

    /// Checks the phase number and plans the profile's OIDs offline.
    pub fn plan(self) -> Result<RequestPhasePlan, PlanError> {
        let phase = PhasePlan::new(self.target)?;
        let value = phase.encode(0, &self.stage)?;
        Ok(RequestPhasePlan {
            phase,
            stage: self.stage,
            value,
        })
    }
}

/// A phase request validated against the controller profile.
#[derive(Debug)]
pub struct RequestPhasePlan {
    phase: PhasePlan,
    stage: Stage,
    value: SnmpValue,
}

impl RequestPhasePlan {
    /// Returns the address plan for each binding in the phase procedure.
    pub fn addresses(&self) -> impl ExactSizeIterator<Item = &AddressPlan> {
        self.phase.addresses()
    }

    /// Opens a write session and resolves the procedure's instance OIDs.
    pub async fn prepare(
        self,
        options: &WriteSession,
    ) -> Result<PreparedRequestPhase, PrepareError> {
        Ok(PreparedRequestPhase {
            phase: self.phase.prepare(options).await?,
            stage: self.stage,
            value: self.value,
        })
    }
}

/// The agent acknowledged the request. The active phase can be read separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseAcknowledged {
    /// The requested phase.
    pub stage: Stage,
}

/// A reusable session for sending the planned phase request.
pub struct PreparedRequestPhase {
    phase: PreparedPhase,
    stage: Stage,
    value: SnmpValue,
}

impl PreparedRequestPhase {
    /// Returns the agent address used by the session.
    pub fn peer_addr(&self) -> SocketAddr {
        self.phase.session.peer_addr()
    }

    /// Returns the supplied or discovered SCN.
    pub const fn scn(&self) -> Option<&Scn> {
        self.phase.session.scn.as_ref()
    }

    /// Returns the procedure's resolved instance OIDs in wire order.
    pub fn oids(&self) -> impl ExactSizeIterator<Item = &SnmpOid> {
        self.phase.oids()
    }

    /// Sends the phase request once and returns the acknowledgement.
    ///
    /// An exchange failure can leave the result of the command unknown.
    pub async fn execute(&mut self) -> Result<PhaseAcknowledged, PhaseExecutionError> {
        self.phase.send(&self.value).await?;
        Ok(PhaseAcknowledged {
            stage: self.stage.clone(),
        })
    }
}
