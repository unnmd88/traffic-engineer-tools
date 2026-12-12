use thiserror::Error;

use crate::snmp::{PhaseControlError, PhaseCycleError, SnmpError, SnmpInputError};

/// A failure while planning, preparing, or executing a declarative SNMP scenario.
#[derive(Error, Debug, Clone)]
#[non_exhaustive]
pub enum ScenarioError {
    /// An endpoint, OID, SCN, or other scenario input could not be used.
    #[error(transparent)]
    Input(#[from] SnmpInputError),
    /// An SNMP transport or exchange failed.
    #[error(transparent)]
    Snmp(SnmpError),
    /// An individual phase request could not be planned or sent.
    #[error(transparent)]
    PhaseControl(#[from] PhaseControlError),
    /// A phase cycle could not be planned, prepared, or completed.
    #[error(transparent)]
    PhaseCycle(#[from] PhaseCycleError),
}

impl From<SnmpError> for ScenarioError {
    fn from(error: SnmpError) -> Self {
        match error {
            SnmpError::Input(error) => Self::Input(error),
            error => Self::Snmp(error),
        }
    }
}
