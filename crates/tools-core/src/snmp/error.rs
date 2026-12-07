use std::{
    net::{AddrParseError, SocketAddr},
    num::ParseIntError,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::SnmpProfile;

#[derive(Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnmpError {
    #[error("network error communicating with {target}: {reason}")]
    Network { target: SocketAddr, reason: String },
    #[error("SNMP timeout for {target} after {retries} retries")]
    Timeout { target: SocketAddr, retries: u32 },
    #[error("authentication failed for {target}")]
    Auth { target: SocketAddr },
    #[error("SNMP protocol error from {target}: {status} at index {index}")]
    Protocol {
        target: SocketAddr,
        status: String,
        index: u32,
        oid: Option<String>,
    },
    #[error("Invalid OID: {0}")]
    InvalidOid(String),
    #[error("Error parse raw SNMP value: {0}")]
    ParseRawValue(String),
    #[error("Unexpected value in oid: expected: {expected} actual: {actual}")]
    UnexpectedValueType { expected: String, actual: String },
    #[error("Error to set scn. Profile: {profile}, Reason: {message}")]
    ScnError { profile: String, message: String },
    #[error("Can`t resolve oid: {0}")]
    ResolveOid(String),
    /// An OID item could not be resolved.
    #[error("OID at position {pos} ('{oid}'): {source}")]
    InvalidItemOid {
        /// The zero-based item position.
        pos: usize,
        /// The requested OID, object name, or alias.
        oid: String,
        /// The reason the OID could not be resolved.
        #[source]
        source: Box<SnmpError>,
    },
    #[error("Internal SNMP error: {0}")]
    Internal(String),
    #[error("Convert bytes to scn error: {0}")]
    ConvertScn(String),
    #[error("Unsupported value for snmp-set: {value}")]
    UnsupportedForSet { value: String },
    /// The declared SNMP type or profile could not encode a SET value.
    #[error("cannot encode SNMP SET value at position {pos} ('{oid}'): {source}")]
    SetValueEncoding {
        /// Zero-based position in the request.
        pos: usize,
        /// The supplied address or the instance selected by the profile.
        oid: String,
        /// Reason encoding failed.
        #[source]
        source: ParseError,
    },
    /// A SET binding could not be represented on the wire.
    #[error("invalid SNMP SET value at position {pos}: {source}")]
    InvalidSetValue {
        /// Zero-based position in the request.
        pos: usize,
        /// Reason the value cannot be sent.
        #[source]
        source: Box<SnmpError>,
    },
}

/// Ошибка парсинга значения в доменный тип.
#[derive(Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParseError {
    #[error("invalid length: {message} (min: {min}, max: {max}, got: {provide})")]
    InvalidLength {
        message: String,
        min: usize,
        max: usize,
        provide: usize,
    },
    #[error("invalid value: {value}, reason: {reason}")]
    InvalidValue { value: String, reason: String },
    #[error("expected {expected}, but got {actual}")]
    InvalidType { expected: String, actual: String },
    #[error("{name} can`t be empty")]
    CantBeEmpty { name: String },
    /// The input looks like a numeric OID but is malformed.
    #[error("invalid numeric OID: '{oid}'")]
    InvalidOid {
        /// The supplied numeric OID.
        oid: String,
    },
    #[error("unknown alias: '{alias}'")]
    UnknownAlias { alias: String },
    #[error("{message}")]
    Common { message: String },
}

#[derive(Error, Debug, Clone)]
pub enum SnmpQueryError {
    /// The raw target must contain an IP address.
    #[error("invalid SNMP target IP address '{host}': {source}")]
    InvalidHost {
        /// Address supplied as text.
        host: String,
        /// Address parsing error.
        #[source]
        source: AddrParseError,
    },
    /// A remote port must be an integer in the range 1 through 65535.
    #[error("invalid SNMP target port '{port}': expected an integer in 1..=65535")]
    InvalidPort {
        /// Port supplied as text.
        port: String,
        /// The integer parsing error.
        #[source]
        source: ParseIntError,
    },
    /// The raw target names an unknown profile.
    #[error("{0}")]
    InvalidProfile(String),
    /// A target SCN could not be parsed.
    #[error("invalid SCN: {0}")]
    InvalidScn(#[source] crate::scn::ScnError),
    /// A raw target selects both a supplied SCN and discovery.
    #[error("set either scn or discover_scn on an SNMP target")]
    ConflictingScnSources,
    /// A raw community could not be parsed.
    #[error("invalid {field}: {source}")]
    InvalidCommunity {
        /// Name of the field supplying the community.
        field: &'static str,
        /// Reason the community is invalid.
        #[source]
        source: ParseError,
    },
    #[error("invalid snmp-oid(pos: {pos}): {oid}")]
    InvalidSnmpOid { pos: usize, oid: String },
    /// An address rule could not be applied to an item.
    #[error(transparent)]
    InvalidOidTarget(SnmpError),
    /// An indexed OID needs an explicit SCN source.
    #[error("OID at position {pos} ('{oid}') requires a known SCN or explicit discovery")]
    MissingScn {
        /// Zero-based item position.
        pos: usize,
        /// Requested OID or object key.
        oid: String,
    },
    /// An indexed OID needs discovery, which requires a profile that supports it.
    #[error(
        "OID at position {pos} ('{oid}') requires SCN discovery, which is unavailable with profile {profile:?}"
    )]
    UnsupportedScnDiscovery {
        /// Zero-based item position.
        pos: usize,
        /// Requested OID or object key.
        oid: String,
        /// Selected profile, if any.
        profile: Option<SnmpProfile>,
    },
    /// A SET value could not be encoded during offline validation.
    #[error(transparent)]
    InvalidSetValue(SnmpError),
}
