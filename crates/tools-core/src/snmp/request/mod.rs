//! Declarative SNMP request, response, and preparation types.
//!
//! [`get`] and [`set`] hold the declarative requests and their item types,
//! [`target`] the endpoint and credentials, and [`plan`] resolves OIDs without
//! network access. [`response`] holds the shapes returned by the client and a
//! prepared GET, and [`prepare`] opens the transport, resolves the remaining
//! OIDs and values, and returns a prepared GET or SET for execution.

pub(crate) mod get;
pub(crate) mod plan;
pub(crate) mod prepare;
pub(crate) mod response;
pub(crate) mod set;
pub(crate) mod target;

pub use get::{GetDecoder, ItemSpec, SnmpGetRequest, UtcIndexSpec};
pub use plan::{GetItemsPlan, PlannedGetItem, plan_get_items};
pub use response::{SnmpGetSample, SnmpVarbind};
pub use set::{SnmpOidInput, SnmpSetItem, SnmpSetRequest, SnmpSetValue, SnmpSetValueInput};
pub use target::{ScnSource, SnmpTarget, SnmpTargetInput, SnmpWriteAccess, Target, parse_target};

#[cfg(test)]
mod tests;
