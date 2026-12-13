use std::time::Duration;

use thiserror::Error;
use tokio::time::sleep;

use crate::{Scn, stage::Stage};

use super::{
    DeviceProfile, PhaseControlError, PlannedOid, PreparedPhaseControl, SnmpPhaseControlSpec,
    SnmpRequestOptions, SnmpValue, SnmpWriteAccess, TargetSpec,
    phase_control::{encode_phase, plan_phase_control},
    registry::device_profiles::PhaseProcedure,
    target::ResolvedTarget,
};

/// One pass through an ordered list of timed phase requests on a controller.
#[derive(Debug, Clone)]
pub struct PhaseCycle {
    /// Controller and its addressing settings.
    pub target: TargetSpec,
    /// Credentials for phase commands and any associated reads.
    pub access: SnmpWriteAccess,
    /// Phase requests in execution order.
    pub steps: Vec<PhaseStep>,
}

/// A phase request and its duration after acknowledgement.
#[derive(Debug, Clone)]
pub struct PhaseStep {
    /// Phase to request from the controller.
    pub stage: Stage,
    /// Time to wait after the controller acknowledges the command.
    pub duration: Duration,
}

#[derive(Debug, Clone)]
pub(crate) struct PlannedPhaseCycle {
    pub(super) control: SnmpPhaseControlSpec,
    steps: Vec<PlannedPhaseStep>,
}

/// A validated phase sequence with a prepared controller connection.
#[derive(Debug)]
pub struct PreparedPhaseCycle {
    controller: PreparedPhaseControl,
    steps: Vec<PlannedPhaseStep>,
}

#[derive(Debug, Clone)]
struct PlannedPhaseStep {
    step: PhaseStep,
    value: SnmpValue,
}

/// An error preparing or executing a phase cycle.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum PhaseCycleError {
    /// A cycle needs at least one phase.
    #[error("phase cycle must contain at least one step")]
    Empty,
    /// A step needs a positive duration.
    #[error("phase cycle step {position} (phase {stage}) must have a positive duration")]
    ZeroDuration {
        /// Zero-based index of the invalid step.
        position: usize,
        /// Phase requested by the step.
        stage: Stage,
    },
    /// Phase control could not be prepared for this controller.
    #[error("cannot prepare phase cycle: {0}")]
    Preparation(#[from] PhaseControlError),
    /// The phase number is invalid for this controller.
    #[error("invalid phase cycle step {position} (phase {stage}): {source}")]
    InvalidPhase {
        /// Zero-based index of the invalid step.
        position: usize,
        /// Phase requested by the step.
        stage: Stage,
        /// Reason the phase could not be encoded.
        #[source]
        source: PhaseControlError,
    },
    /// A phase command failed during execution.
    #[error("phase cycle step {position} (phase {stage}) failed: {source}")]
    RequestPhase {
        /// Zero-based index of the failed step.
        position: usize,
        /// Phase requested by the step.
        stage: Stage,
        /// Failure reported by phase control.
        #[source]
        source: PhaseControlError,
    },
}

/// Validates the whole cycle and prepares one controller connection.
///
/// Preparation can discover the SCN through a read and sends no phase commands.
///
/// # Errors
///
/// Returns an error if a step is invalid or phase control cannot be prepared.
pub async fn prepare_phase_cycle(
    cycle: PhaseCycle,
    options: SnmpRequestOptions,
) -> Result<PreparedPhaseCycle, PhaseCycleError> {
    let target = cycle.target.resolve().map_err(PhaseControlError::from)?;
    let plan = plan_phase_cycle(target, cycle.access, cycle.steps)?;
    let discovery = plan
        .control
        .discovery_profile()
        .map_err(PhaseControlError::from)?;
    plan.prepare(discovery, options)
        .await
        .map(|(cycle, _)| cycle)
}

pub(super) fn plan_phase_cycle(
    target: ResolvedTarget,
    access: SnmpWriteAccess,
    steps: Vec<PhaseStep>,
) -> Result<PlannedPhaseCycle, PhaseCycleError> {
    if steps.is_empty() {
        return Err(PhaseCycleError::Empty);
    }
    let procedure = plan_phase_control(target.profile)?;
    let steps = plan_steps(&procedure, steps)?;
    let control = SnmpPhaseControlSpec::from_procedure(target, access, procedure)
        .map_err(PhaseControlError::from)?;
    Ok(PlannedPhaseCycle { control, steps })
}

impl PlannedPhaseCycle {
    pub(super) async fn prepare(
        self,
        discovery: Option<&DeviceProfile>,
        options: SnmpRequestOptions,
    ) -> Result<(PreparedPhaseCycle, Option<Scn>), PhaseCycleError> {
        let (controller, scn) = self.control.prepare(discovery, options).await?;
        Ok((
            PreparedPhaseCycle {
                controller,
                steps: self.steps,
            },
            scn,
        ))
    }
}

fn plan_steps(
    procedure: &PhaseProcedure<PlannedOid>,
    steps: Vec<PhaseStep>,
) -> Result<Vec<PlannedPhaseStep>, PhaseCycleError> {
    steps
        .into_iter()
        .enumerate()
        .map(|(position, step)| {
            if step.duration.is_zero() {
                return Err(PhaseCycleError::ZeroDuration {
                    position,
                    stage: step.stage,
                });
            }
            let value = encode_phase(procedure, &step.stage).map_err(|source| {
                PhaseCycleError::InvalidPhase {
                    position,
                    stage: step.stage.clone(),
                    source,
                }
            })?;
            Ok(PlannedPhaseStep { step, value })
        })
        .collect()
}

impl PreparedPhaseCycle {
    pub(super) fn controller(&self) -> &PreparedPhaseControl {
        &self.controller
    }

    /// Requests each phase once and waits its duration from acknowledgement.
    ///
    /// The pass includes the final wait. Each call starts at the first phase.
    ///
    /// # Errors
    ///
    /// Stops at the first failed command and returns its step position. A failed
    /// or cancelled pass may have already changed the controller's state.
    pub async fn execute(&mut self) -> Result<(), PhaseCycleError> {
        for (position, step) in self.steps.iter().enumerate() {
            self.controller
                .send_phase(step.value.clone())
                .await
                .map_err(|source| PhaseCycleError::RequestPhase {
                    position,
                    stage: step.step.stage.clone(),
                    source,
                })?;
            sleep(step.step.duration).await;
        }
        Ok(())
    }
}
