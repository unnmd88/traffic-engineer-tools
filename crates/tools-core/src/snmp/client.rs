use std::net::SocketAddr;

use async_snmp::{Auth, Client, Oid, Retry, VarBind};
use serde::{Deserialize, Serialize};
use tokio::time::Duration;

use crate::snmp::{
    SnmpError, SnmpInputError, Target, community::Community, oid::SnmpOid, value::SnmpValue,
};

const MAX_BINDINGS_PER_REQUEST: usize = 10;

pub(crate) fn validate_set_item_count(count: usize) -> Result<(), SnmpInputError> {
    match count {
        0 => Err(SnmpInputError::EmptyRequest),
        1..=MAX_BINDINGS_PER_REQUEST => Ok(()),
        _ => Err(SnmpInputError::TooManySetItems {
            count,
            max: MAX_BINDINGS_PER_REQUEST,
        }),
    }
}

/// An OID and value pair returned by an SNMP exchange.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnmpVarbind {
    /// The OID reported by the agent.
    pub oid: SnmpOid,
    /// The raw SNMP value.
    pub value: SnmpValue,
}

#[derive(Debug, Clone)]
pub struct SnmpClientConfig {
    pub target: Target,
    pub community: Community,
    pub timeout: Duration,
    pub retries: u32,
    pub retry_delay: Duration,
}

impl SnmpClientConfig {
    pub async fn connect(&self) -> Result<Client, SnmpError> {
        let target: async_snmp::Target = self.target.clone().into();
        Client::builder(target, Auth::v2c(self.community.as_str()))
            .timeout(self.timeout)
            .max_oids_per_request(MAX_BINDINGS_PER_REQUEST)
            .retry(if self.retries > 0 {
                Retry::fixed(self.retries, self.retry_delay)
            } else {
                Retry::none()
            })
            .connect()
            .await
            .map_err(|error| SnmpError::OpenTransport {
                target: self.target.to_string(),
                reason: error.to_string(),
            })
    }
}

#[derive(Clone)]
pub struct SnmpClient {
    client: Client,
    config: SnmpClientConfig,
}

impl SnmpClient {
    pub async fn new(config: SnmpClientConfig) -> Result<Self, SnmpError> {
        let client = config.connect().await?;
        Ok(Self { client, config })
    }

    pub fn config(&self) -> &SnmpClientConfig {
        &self.config
    }

    /// Reads one instance and checks that the reply contains the requested OID.
    pub async fn get(&self, oid: &SnmpOid) -> Result<SnmpVarbind, SnmpError> {
        oid.validate()?;
        let mut reply = self
            .get_wire_oids(std::slice::from_ref(oid.inner()))
            .await?;
        Ok(reply
            .pop()
            .expect("a validated single GET returns exactly one binding"))
    }

    pub(crate) async fn get_next(&self, oid: &SnmpOid) -> Result<SnmpVarbind, SnmpError> {
        let reply = self
            .client
            .get_next(oid.inner())
            .await
            .map_err(|error| map_snmp_error(self.socket_addr(), *error))?;
        Ok(SnmpVarbind {
            oid: SnmpOid::new(reply.oid),
            value: SnmpValue::from(&reply.value),
        })
    }

    /// Reads the requested instances, possibly across multiple packets.
    ///
    /// A successful result contains exactly one binding for each requested OID
    /// in input order. An empty list returns an empty result.
    pub async fn get_many(&self, oids: &[SnmpOid]) -> Result<Vec<SnmpVarbind>, SnmpError> {
        let lib_oids = oids
            .iter()
            .enumerate()
            .map(|(pos, oid)| {
                oid.validate().map_err(|error| error.at_item(pos, oid))?;
                Ok(oid.inner().clone())
            })
            .collect::<Result<Vec<_>, SnmpError>>()?;
        self.get_wire_oids(&lib_oids).await
    }

    pub(super) async fn get_wire_oids(
        &self,
        oids: &[async_snmp::Oid],
    ) -> Result<Vec<SnmpVarbind>, SnmpError> {
        let varbinds = self
            .client
            .get_many(oids)
            .await
            .map_err(|error| map_snmp_error(self.socket_addr(), *error))?;

        self.validate_response(oids.iter(), &varbinds)?;
        Ok(varbinds
            .into_iter()
            .map(|vb| SnmpVarbind {
                oid: SnmpOid::new(vb.oid),
                value: SnmpValue::from(&vb.value),
            })
            .collect())
    }

    /// Sends all bindings in one SET and verifies the acknowledgement.
    ///
    /// A timeout or invalid acknowledgement can leave the result of the write unknown.
    pub async fn set_many(&self, sets: &[(SnmpOid, SnmpValue)]) -> Result<(), SnmpError> {
        validate_set_item_count(sets.len())?;
        let varbinds: Vec<(async_snmp::Oid, async_snmp::Value)> = sets
            .iter()
            .enumerate()
            .map(|(pos, (oid, value))| {
                oid.validate().map_err(|error| error.at_item(pos, oid))?;
                let value =
                    async_snmp::Value::try_from(value).map_err(|error| error.at_item(pos, oid))?;
                Ok((oid.inner().clone(), value))
            })
            .collect::<Result<Vec<_>, SnmpError>>()?;

        self.set_wire_values(&varbinds).await
    }

    pub(super) async fn set_wire_values(
        &self,
        varbinds: &[(async_snmp::Oid, async_snmp::Value)],
    ) -> Result<(), SnmpError> {
        let response = self
            .client
            .set_many(varbinds)
            .await
            .map_err(|error| map_snmp_error(self.socket_addr(), *error))?;
        self.validate_response(varbinds.iter().map(|(oid, _)| oid), &response)
    }

    fn validate_response<'a>(
        &self,
        expected: impl ExactSizeIterator<Item = &'a Oid>,
        response: &[VarBind],
    ) -> Result<(), SnmpError> {
        if expected.len() != response.len() {
            return Err(SnmpError::InvalidResponse {
                target: self.socket_addr(),
                reason: format!("expected {} bindings, got {}", expected.len(), response.len()),
            });
        }
        for (position, (oid, reply)) in expected.zip(response).enumerate() {
            if oid != &reply.oid {
                return Err(SnmpError::InvalidResponse {
                    target: self.socket_addr(),
                    reason: format!(
                        "binding {} expected OID {oid}, got {}",
                        position + 1,
                        reply.oid
                    ),
                });
            }
        }
        Ok(())
    }

    pub fn socket_addr(&self) -> SocketAddr {
        self.client.peer_addr()
    }
}

fn map_snmp_error(peer: SocketAddr, error: async_snmp::Error) -> SnmpError {
    match error {
        async_snmp::Error::Network { target, source } => {
            tracing::warn!(target: "snmp network error", "{source}");
            SnmpError::Network {
                target,
                reason: source.to_string(),
            }
        }
        async_snmp::Error::Timeout {
            target, retries, ..
        } => SnmpError::Timeout { target, retries },
        async_snmp::Error::Snmp {
            target,
            status,
            index,
            oid,
        } => SnmpError::Protocol {
            target,
            status: status.to_string(),
            status_code: status.as_i32(),
            index,
            oid: oid.map(|o| o.to_string()),
        },
        async_snmp::Error::MalformedResponse { target } => SnmpError::InvalidResponse {
            target,
            reason: "malformed response".into(),
        },
        _ => SnmpError::Client {
            target: peer,
            reason: error.to_string(),
        },
    }
}
