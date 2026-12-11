use serde::{Deserialize, Serialize};

use super::plan::SnmpSetValue;
use crate::{snmp::PhaseStep, stage::Stage};

/// The kind of operation represented by a scenario plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OperationKind {
    /// Read a list of objects.
    Get,
    /// Write a list of bindings.
    Set,
    /// Request one phase.
    RequestPhase,
    /// Run one timed phase cycle.
    PhaseCycle,
}

/// A planned scenario description that omits communities and decoder callbacks.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ScenarioDescription {
    /// Configured remote address or hostname.
    pub target: String,
    /// Name of the selected device profile.
    pub profile: Option<String>,
    /// SCN supplied to the specification or bound offline.
    pub scn: Option<String>,
    /// Whether preparation needs to discover an SCN.
    pub discover_scn: bool,
    /// Configured operation.
    pub operation: OperationDescription,
}

/// The configured inputs for a scenario operation.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum OperationDescription {
    /// Objects to read, in request order.
    Get(Vec<SnmpGetItemDescription>),
    /// Bindings to write, in request order.
    Set(Vec<SnmpSetItemDescription>),
    /// Requested phase.
    RequestPhase(Stage),
    /// Timed phase requests, in execution order.
    PhaseCycle(Vec<PhaseStep>),
}

/// A configured GET item, before preparation resolves its final instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SnmpGetItemDescription {
    /// The optional consumer-supplied name.
    pub name: Option<String>,
    /// The requested numeric OID, object name, or alias.
    pub oid: String,
    /// Whether to append an SCN index to a numeric base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_scn: bool,
    /// The explicitly supplied UTC timestamp index, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_timestamp: Option<String>,
}

/// A configured SET item, before preparation resolves its final instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SnmpSetItemDescription {
    /// The optional consumer-supplied name.
    pub name: Option<String>,
    /// The requested numeric OID, object name, or alias.
    pub oid: String,
    /// The explicit SNMP value or text for the profile encoder.
    pub value: SnmpSetValue,
    /// Whether to append an SCN index to a numeric base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_scn: bool,
    /// The explicitly supplied UTC timestamp index, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_timestamp: Option<String>,
}
