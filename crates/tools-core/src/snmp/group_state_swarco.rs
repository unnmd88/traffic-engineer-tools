use std::fmt;

use serde::{Deserialize, Serialize};

/// One signal group entry from `swarcoUTCSignalGroupState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupStateSwarco {
    position: usize,
    source_code: u8,
}

impl GroupStateSwarco {
    pub(crate) const fn from_byte(position: usize, source_code: u8) -> Self {
        Self {
            position,
            source_code,
        }
    }

    /// Returns the one-based position of this entry in the SNMP response.
    pub const fn position(&self) -> usize {
        self.position
    }

    /// Returns the original byte reported by the controller.
    pub const fn source_code(&self) -> u8 {
        self.source_code
    }

    /// Decodes the original byte using the Swarco signal group state table.
    pub const fn state(&self) -> SwarcoSignalState {
        SwarcoSignalState::from_byte(self.source_code)
    }
}

impl fmt::Display for GroupStateSwarco {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        write!(f, "{:02}: ", self.position())?;
        if let Some(color) = state.color_prefix() {
            write!(f, "{color} ")?;
        }
        write!(f, "{state} (0x{:02X})", self.source_code())
    }
}

/// A state from the Swarco UTC MIB's `SignalGroupState` textual convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "camelCase")]
pub enum SwarcoSignalState {
    /// Red and yellow together.
    RedYellow,
    /// The minimum green interval.
    MinimumGreen,
    /// Green at rest.
    RestGreen,
    /// An extension of the green interval.
    GreenExtension,
    /// The MIB's past-end-green state.
    PastEndGreen,
    /// Flashing green.
    FlashingGreen,
    /// Steady yellow.
    Yellow,
    /// Red clearance and minimum red.
    #[strum(serialize = "redClearenceAndMinimumRed")]
    RedClearanceAndMinimumRed,
    /// Red at rest.
    RestRed,
    /// Red with a request.
    RedWithRequest,
    /// The MIB's red-with-prior state.
    RedWithPrior,
    /// The MIB's red-privilege state.
    RedPrivilege,
    /// Red while stopping conflicting groups.
    RedStoppingConflictGroups,
    /// The start or stop interval.
    StartStopInterval,
    /// Red with no additional state information.
    RedWithNoExtraInformation,
    /// Green with no additional state information.
    GreenWithNoExtraInformation,
    /// Pedestrian don't-walk indication.
    DontWalk,
    /// Pedestrian clearance interval.
    PedestrianClear,
    /// Pedestrian walk indication.
    Walk,
    /// The MIB's vehicle-calls state.
    VehicleCalls,
    /// The MIB's pedestrian-calls state.
    PedestrianCalls,
    /// The MIB's on state.
    On,
    /// The MIB's nexts state.
    Nexts,
    /// The MIB explicitly reserves this code.
    Reserved,
    /// The MIB has no entry for this code.
    Unknown,
}

impl SwarcoSignalState {
    /// Interprets one byte of the signal group state response.
    pub const fn from_byte(code: u8) -> Self {
        match code {
            0 => Self::RedYellow,
            1 => Self::MinimumGreen,
            2 => Self::RestGreen,
            3 => Self::GreenExtension,
            4 => Self::PastEndGreen,
            5 => Self::FlashingGreen,
            6 => Self::Yellow,
            7 => Self::RedClearanceAndMinimumRed,
            8 => Self::RestRed,
            9 => Self::RedWithRequest,
            10 => Self::RedWithPrior,
            11 => Self::RedPrivilege,
            12 => Self::RedStoppingConflictGroups,
            13 | 14 | 16..=29 => Self::Reserved,
            15 => Self::StartStopInterval,
            30 => Self::RedWithNoExtraInformation,
            31 => Self::GreenWithNoExtraInformation,
            32 => Self::DontWalk,
            33 => Self::PedestrianClear,
            34 => Self::Walk,
            35 => Self::VehicleCalls,
            36 => Self::PedestrianCalls,
            37 => Self::On,
            38 => Self::Nexts,
            _ => Self::Unknown,
        }
    }

    const fn color_prefix(self) -> Option<&'static str> {
        match self {
            Self::RedYellow => Some("RED+YELLOW"),
            Self::Yellow => Some("YELLOW"),
            Self::MinimumGreen
            | Self::RestGreen
            | Self::GreenExtension
            | Self::PastEndGreen
            | Self::FlashingGreen
            | Self::GreenWithNoExtraInformation => Some("GREEN"),
            Self::RedClearanceAndMinimumRed
            | Self::RestRed
            | Self::RedWithRequest
            | Self::RedWithPrior
            | Self::RedPrivilege
            | Self::RedStoppingConflictGroups
            | Self::RedWithNoExtraInformation => Some("RED"),
            Self::StartStopInterval
            | Self::DontWalk
            | Self::PedestrianClear
            | Self::Walk
            | Self::VehicleCalls
            | Self::PedestrianCalls
            | Self::On
            | Self::Nexts
            | Self::Reserved
            | Self::Unknown => None,
        }
    }
}
