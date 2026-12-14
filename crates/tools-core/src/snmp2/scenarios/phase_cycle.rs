use std::{net::SocketAddr, time::Duration};

use thiserror::Error;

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

/// Runs one timed sequence of phase requests using one controller session.
#[derive(Debug)]
pub struct PhaseCycle {
    target: Target,
    steps: Vec<PhaseStep>,
}

/// One phase request and the time to wait after acknowledgement.
#[derive(Debug)]
pub struct PhaseStep {
    /// The requested phase.
    pub stage: Stage,
    /// The wait after the controller acknowledges the command.
    pub duration: Duration,
}

impl PhaseCycle {
    /// Built-in catalog entry for this scenario.
    pub const DESCRIPTOR: &'static ScenarioDescriptor = &ScenarioDescriptor {
        id: "phase_cycle",
        description: "Run one timed sequence of controller phase requests.",
        requires_phase_control: true,
    };

    /// Describes a single pass in step order.
    pub fn new(target: Target, steps: impl IntoIterator<Item = PhaseStep>) -> Self {
        Self {
            target,
            steps: steps.into_iter().collect(),
        }
    }

    /// Checks every step and plans the phase procedure offline.
    pub fn plan(self) -> Result<PhaseCyclePlan, PlanError> {
        if self.steps.is_empty() {
            return Err(PlanError::EmptyCycle);
        }
        let phase = PhasePlan::new(self.target)?;
        let steps = self
            .steps
            .into_iter()
            .enumerate()
            .map(|(position, step)| {
                if step.duration.is_zero() {
                    return Err(PlanError::ZeroDuration(position));
                }
                let value = phase.encode(position, &step.stage)?;
                Ok((step, value))
            })
            .collect::<Result<_, PlanError>>()?;
        Ok(PhaseCyclePlan { phase, steps })
    }
}

/// A validated sequence of phase requests.
#[derive(Debug)]
pub struct PhaseCyclePlan {
    phase: PhasePlan,
    steps: Vec<(PhaseStep, SnmpValue)>,
}

impl PhaseCyclePlan {
    /// Returns the planned addresses for the phase procedure used by all steps.
    pub fn addresses(&self) -> impl ExactSizeIterator<Item = &AddressPlan> {
        self.phase.addresses()
    }

    /// Opens one controller session and resolves the phase procedure's instance OIDs.
    pub async fn prepare(self, options: &WriteSession) -> Result<PreparedPhaseCycle, PrepareError> {
        Ok(PreparedPhaseCycle {
            phase: self.phase.prepare(options).await?,
            steps: self.steps,
        })
    }
}

/// A phase request failed during a cycle.
#[derive(Debug, Error)]
#[error("phase cycle failed at step {position} (phase {stage}): {source}")]
pub struct PhaseCycleError {
    /// Zero-based position of the failed step.
    pub position: usize,
    /// Phase requested by the step.
    pub stage: Stage,
    /// Why the phase procedure stopped.
    #[source]
    pub source: PhaseExecutionError,
}

/// A phase cycle ready to run through its steps on one controller.
pub struct PreparedPhaseCycle {
    phase: PreparedPhase,
    steps: Vec<(PhaseStep, SnmpValue)>,
}

impl PreparedPhaseCycle {
    /// Returns the agent address used by the session.
    pub fn peer_addr(&self) -> SocketAddr {
        self.phase.session.peer_addr()
    }

    /// Returns the supplied or discovered SCN.
    pub const fn scn(&self) -> Option<&Scn> {
        self.phase.session.scn.as_ref()
    }

    /// Returns the resolved procedure OIDs once, in wire order.
    pub fn oids(&self) -> impl ExactSizeIterator<Item = &SnmpOid> {
        self.phase.oids()
    }

    /// Executes one pass, including the wait after the final acknowledgement.
    ///
    /// Each call starts at the first step. Failed or cancelled passes may
    /// already have changed the controller state.
    pub async fn execute(&mut self) -> Result<(), PhaseCycleError> {
        for (position, (step, value)) in self.steps.iter().enumerate() {
            self.phase
                .send(value)
                .await
                .map_err(|source| PhaseCycleError {
                    position,
                    stage: step.stage.clone(),
                    source,
                })?;
            tokio::time::sleep(step.duration).await;
        }
        Ok(())
    }
}
