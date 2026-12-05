use serde::{Deserialize, Serialize};

use std::str::FromStr;

use derive_more::{Constructor, Display};

use crate::snmp::ParseError;

#[derive(Debug, Clone, Hash, Eq, PartialEq, Display, Constructor, Serialize, Deserialize)]
pub struct Stage(u32);

impl Stage {
    pub(crate) const fn number(&self) -> u32 {
        self.0
    }
}

impl FromStr for Stage {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let num = s.parse::<u32>().map_err(|_| ParseError::Common {
            message: format!("Invalid stage number: '{}'", s),
        })?;

        Ok(Self(num))
    }
}
