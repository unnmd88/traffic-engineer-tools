use std::convert::Infallible;

use crate::snmp::{ParseError, SnmpValue, builders::stage_to_bitmask};

/// A phase procedure with addresses at a single stage of preparation.
#[derive(Debug, Clone, Copy)]
pub(in crate::snmp) enum PhaseProcedure<T> {
    Direct {
        command: T,
        encode: fn(u32) -> Result<SnmpValue, ParseError>,
    },
    Ug405 {
        command: T,
        operation_mode: T,
        take_over: T,
        check_operation_mode: bool,
    },
}

impl<T> PhaseProcedure<T> {
    pub(in crate::snmp) fn map<U>(self, mut map: impl FnMut(T) -> U) -> PhaseProcedure<U> {
        match self.try_map(|_, _, item| Ok::<_, Infallible>(map(item))) {
            Ok(procedure) => procedure,
            Err(never) => match never {},
        }
    }

    pub(in crate::snmp) fn try_map<U, E>(
        self,
        mut map: impl FnMut(usize, &'static str, T) -> Result<U, E>,
    ) -> Result<PhaseProcedure<U>, E> {
        Ok(match self {
            Self::Direct { command, encode } => PhaseProcedure::Direct {
                command: map(0, "phase command", command)?,
                encode,
            },
            Self::Ug405 {
                command,
                operation_mode,
                take_over,
                check_operation_mode,
            } => PhaseProcedure::Ug405 {
                command: map(0, "phase command", command)?,
                operation_mode: map(1, "operation mode", operation_mode)?,
                take_over: map(2, "take over", take_over)?,
                check_operation_mode,
            },
        })
    }

    pub(in crate::snmp) fn addresses_mut(&mut self) -> impl Iterator<Item = &mut T> {
        let addresses = match self {
            Self::Direct { command, .. } => [Some(command), None, None],
            Self::Ug405 {
                command,
                operation_mode,
                take_over,
                ..
            } => [Some(command), Some(operation_mode), Some(take_over)],
        };
        addresses.into_iter().flatten()
    }

    pub(in crate::snmp) fn addresses(&self) -> impl Iterator<Item = &T> {
        let addresses = match self {
            Self::Direct { command, .. } => [Some(command), None, None],
            Self::Ug405 {
                command,
                operation_mode,
                take_over,
                ..
            } => [Some(command), Some(operation_mode), Some(take_over)],
        };
        addresses.into_iter().flatten()
    }

    pub(in crate::snmp) fn checks_mode(&self) -> bool {
        matches!(
            self,
            Self::Ug405 {
                check_operation_mode: true,
                ..
            }
        )
    }

    pub(in crate::snmp) fn encode_stage(&self, stage: u32) -> Result<SnmpValue, ParseError> {
        match self {
            Self::Direct { encode, .. } => encode(stage),
            Self::Ug405 { .. } => stage_to_bitmask(stage).map(SnmpValue::OctetString),
        }
    }
}
