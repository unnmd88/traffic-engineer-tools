use std::net::SocketAddr;

use itertools::Either::{Left, Right};

use super::{
    get::PreparedGet,
    plan::{PlannedOperation, PlannedPhaseRequest, ScenarioPlan},
    response::ScenarioOutcome,
    set::PreparedSet,
    specifications::ScenarioSpec,
};
use crate::{
    Scn,
    snmp::{
        PreparedPhaseControl, PreparedPhaseCycle, ScenarioError, SnmpOid, SnmpRequestOptions,
        SnmpValue,
    },
    stage::Stage,
};

/// Plans, prepares, and executes one pass of a declarative SNMP scenario.
///
/// # Errors
///
/// Returns an error if planning, preparation, or execution fails.
pub async fn run(
    specification: ScenarioSpec,
    options: SnmpRequestOptions,
) -> Result<ScenarioOutcome, ScenarioError> {
    specification
        .plan()?
        .prepare(options)
        .await?
        .execute()
        .await
}

impl ScenarioPlan {
    /// Opens the required transport and resolves any OIDs waiting for SCN discovery.
    ///
    /// Preparation can issue reads for discovery. SET and phase commands run in
    /// [PreparedScenario::execute].
    ///
    /// # Errors
    ///
    /// Returns an error if an SCN is required and unavailable, the transport or
    /// discovery fails, or the discovered SCN produces invalid addressing or values.
    pub async fn prepare(
        self,
        options: SnmpRequestOptions,
    ) -> Result<PreparedScenario, ScenarioError> {
        let operation = match self.into_operation() {
            PlannedOperation::Get(plan) => PreparedOperation::Get(plan.prepare(options).await?),
            PlannedOperation::Set(plan) => PreparedOperation::Set(plan.prepare(options).await?),
            PlannedOperation::RequestPhase(plan) => {
                let PlannedPhaseRequest {
                    control,
                    stage,
                    value,
                } = *plan;
                let discovery = control.discovery_profile()?;
                let (controller, scn) = control.prepare(discovery, options).await?;
                PreparedOperation::RequestPhase {
                    controller: Box::new(controller),
                    stage,
                    value,
                    scn,
                }
            }
            PlannedOperation::PhaseCycle(plan) => {
                let discovery = plan.control.discovery_profile()?;
                let (cycle, scn) = plan.prepare(discovery, options).await?;
                PreparedOperation::PhaseCycle {
                    cycle: Box::new(cycle),
                    scn,
                }
            }
        };
        Ok(PreparedScenario { operation })
    }
}

/// A scenario with transport, instance OIDs, and any write values prepared.
#[derive(Debug)]
pub struct PreparedScenario {
    operation: PreparedOperation,
}

#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep prepared GET and SET requests inline"
)]
enum PreparedOperation {
    Get(PreparedGet),
    Set(PreparedSet),
    RequestPhase {
        controller: Box<PreparedPhaseControl>,
        stage: Stage,
        value: SnmpValue,
        scn: Option<Scn>,
    },
    PhaseCycle {
        cycle: Box<PreparedPhaseCycle>,
        scn: Option<Scn>,
    },
}

impl PreparedScenario {
    /// Returns the resolved UDP address used by the prepared operation.
    pub fn peer_addr(&self) -> SocketAddr {
        match &self.operation {
            PreparedOperation::Get(request) => request.peer_addr(),
            PreparedOperation::Set(request) => request.peer_addr(),
            PreparedOperation::RequestPhase { controller, .. } => controller.peer_addr(),
            PreparedOperation::PhaseCycle { cycle, .. } => cycle.controller().peer_addr(),
        }
    }

    /// Returns the SCN supplied to the plan or discovered during preparation.
    pub const fn scn(&self) -> Option<&Scn> {
        match &self.operation {
            PreparedOperation::Get(request) => request.scn(),
            PreparedOperation::Set(request) => request.scn(),
            PreparedOperation::RequestPhase { scn, .. }
            | PreparedOperation::PhaseCycle { scn, .. } => scn.as_ref(),
        }
    }

    /// Iterates over final instance OIDs in item or phase procedure order.
    ///
    /// Phase cycles list the procedure's OIDs once. Discovery reads are part
    /// of preparation and do not appear in this list.
    pub fn oids(&self) -> impl Iterator<Item = SnmpOid> + '_ {
        match &self.operation {
            PreparedOperation::Get(request) => Left(request.oids()),
            PreparedOperation::Set(request) => Right(Left(request.oids())),
            PreparedOperation::RequestPhase { controller, .. } => {
                Right(Right(controller.oids().cloned()))
            }
            PreparedOperation::PhaseCycle { cycle, .. } => {
                Right(Right(cycle.controller().oids().cloned()))
            }
        }
    }

    /// Borrows the prepared SET so its bindings can be inspected before execution.
    pub const fn as_set(&self) -> Option<&PreparedSet> {
        match &self.operation {
            PreparedOperation::Set(request) => Some(request),
            _ => None,
        }
    }

    /// Executes one pass. Each call issues the operation again from the beginning.
    ///
    /// A phase acknowledgement confirms receipt of the command. A cycle waits
    /// after every acknowledgement, including the final one.
    ///
    /// # Errors
    ///
    /// Returns an error if an exchange fails. A failed or cancelled write scenario
    /// may have already changed the device state.
    pub async fn execute(&mut self) -> Result<ScenarioOutcome, ScenarioError> {
        match &mut self.operation {
            PreparedOperation::Get(request) => Ok(ScenarioOutcome::Get(request.execute().await?)),
            PreparedOperation::Set(request) => {
                request.execute().await?;
                Ok(ScenarioOutcome::SetAcknowledged)
            }
            PreparedOperation::RequestPhase {
                controller,
                stage,
                value,
                ..
            } => {
                controller.send_phase(value.clone()).await?;
                Ok(ScenarioOutcome::PhaseAcknowledged {
                    stage: stage.clone(),
                })
            }
            PreparedOperation::PhaseCycle { cycle, .. } => {
                cycle.execute().await?;
                Ok(ScenarioOutcome::PhaseCycleCompleted)
            }
        }
    }
}
