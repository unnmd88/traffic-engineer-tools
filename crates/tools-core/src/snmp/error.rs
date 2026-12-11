use std::{fmt::Display, net::SocketAddr};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{PhaseControlError, PhaseCycleError};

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

/// An error while preparing or exchanging an SNMP request.
#[derive(Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SnmpError {
    /// The client could not open its transport.
    #[error("cannot open SNMP transport for {target}: {reason}")]
    OpenTransport {
        /// The remote address or hostname.
        target: String,
        /// The transport's diagnostic.
        reason: String,
    },
    /// The exchange failed at the transport layer.
    #[error("network error communicating with {target}: {reason}")]
    Network {
        /// The remote address.
        target: SocketAddr,
        /// The transport's diagnostic.
        reason: String,
    },
    /// The client received no matching reply before exhausting its retries.
    #[error("SNMP timeout for {target} after {retries} retries")]
    Timeout {
        /// The remote address.
        target: SocketAddr,
        /// The number of retries performed by the SNMP client.
        retries: u32,
    },
    /// The agent returned a nonzero SNMP error-status.
    #[error(
        "SNMP protocol error from {target}: {status} (error-index {index}{binding})",
        binding = oid.as_deref().map_or_else(String::new, |oid| format!(", OID {oid}"))
    )]
    Protocol {
        /// The responding agent.
        target: SocketAddr,
        /// The name or textual representation of the status.
        status: String,
        /// The numeric SNMP error-status.
        status_code: i32,
        /// The wire error-index. Bindings start at 1, and 0 identifies no binding.
        index: u32,
        /// The request OID identified by the error-index when available.
        oid: Option<String>,
    },
    /// The response was malformed or did not match the request.
    #[error("invalid SNMP response from {target}: {reason}")]
    InvalidResponse {
        /// The responding agent.
        target: SocketAddr,
        /// Why the response was rejected.
        reason: String,
    },
    /// The device profile or its response could not provide an SCN.
    #[error(
        "SCN discovery for profile '{profile}' failed{binding}: {reason}",
        binding = oid.as_deref().map_or_else(String::new, |oid| format!(" at OID {oid}"))
    )]
    ScnDiscovery {
        /// The canonical profile name.
        profile: String,
        /// The response OID, when available.
        oid: Option<String>,
        /// Why discovery could not provide an SCN.
        reason: String,
    },
    /// An input error found while preparing or using the client.
    #[error(transparent)]
    Input(#[from] SnmpInputError),
    /// Another failure reported by the SNMP client.
    #[error("SNMP client error for {target}: {reason}")]
    Client {
        /// The remote address.
        target: SocketAddr,
        /// The client's diagnostic.
        reason: String,
    },
}

/// A target field, OID, or SET value could not be validated or encoded.
///
/// The variants and their context identify the rejected input. The diagnostic
/// text is intended for display.
#[derive(Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SnmpInputError {
    /// A request needs at least one binding.
    #[error("SNMP request must contain at least one binding")]
    EmptyRequest,
    /// A SET exceeds the number of bindings the client can send in one packet.
    #[error("SNMP SET has {count} bindings, but one request supports at most {max}")]
    TooManySetItems {
        /// Supplied number of bindings.
        count: usize,
        /// Maximum number of bindings in one SET.
        max: usize,
    },
    /// A target field could not be used.
    #[error(
        "invalid SNMP target field '{field}'{input}: {reason}",
        input = value.as_deref().map_or_else(String::new, |value| format!(" ('{value}')"))
    )]
    Target {
        /// The target field name: `host`, `port`, `profile`, or `scn`.
        field: String,
        /// The supplied value, when a single value identifies the error.
        value: Option<String>,
        /// Why the field was rejected.
        reason: String,
    },
    /// An OID or profile object could not be parsed or resolved.
    #[error("SNMP OID '{oid}'{position}: {reason}", position = item_position(*pos))]
    Oid {
        /// The supplied OID or object name.
        oid: String,
        /// The zero-based item position, when processing a request.
        pos: Option<usize>,
        /// Why the address was rejected.
        reason: String,
    },
    /// A SET value could not be parsed or encoded.
    #[error(
        "cannot encode SNMP SET value{position}{binding}: {reason}",
        position = item_position(*pos),
        binding = oid.as_deref().map_or_else(String::new, |oid| format!(" for '{oid}'"))
    )]
    SetValue {
        /// The supplied object name or resolved instance, when available.
        oid: Option<String>,
        /// The zero-based item position, when processing a request.
        pos: Option<usize>,
        /// Why the value was rejected.
        reason: String,
    },
}

impl SnmpInputError {
    pub(super) fn oid(oid: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::Oid {
            oid: oid.into(),
            pos: None,
            reason: reason.into(),
        }
    }

    pub(super) fn set_value(oid: Option<String>, reason: impl Into<String>) -> Self {
        Self::SetValue {
            oid,
            pos: None,
            reason: reason.into(),
        }
    }

    pub(super) fn set_value_at(pos: usize, oid: impl Display, reason: impl Display) -> Self {
        Self::SetValue {
            oid: Some(oid.to_string()),
            pos: Some(pos),
            reason: reason.to_string(),
        }
    }

    pub(super) fn at_item(mut self, pos: usize, address: impl Display) -> Self {
        match &mut self {
            Self::Oid {
                oid, pos: index, ..
            } => {
                *oid = address.to_string();
                *index = Some(pos);
            }
            Self::SetValue {
                oid, pos: index, ..
            } => {
                *oid = Some(address.to_string());
                *index = Some(pos);
            }
            Self::Target { .. } | Self::EmptyRequest | Self::TooManySetItems { .. } => {}
        }
        self
    }
}

fn item_position(pos: Option<usize>) -> String {
    pos.map_or_else(String::new, |pos| format!(" at position {pos}"))
}

/// A value could not be parsed or interpreted.
#[derive(Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[error("{message}")]
pub struct ParseError {
    message: String,
}

impl ParseError {
    /// Creates a diagnostic for a value parser.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub(super) fn invalid_type(expected: impl Display, actual: impl Display) -> Self {
        Self::new(format!("expected {expected}, but got {actual}"))
    }

    pub(super) fn invalid_value(value: impl Display, reason: impl Display) -> Self {
        Self::new(format!("invalid value: {value}, reason: {reason}"))
    }
}
