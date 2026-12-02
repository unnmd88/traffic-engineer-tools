use serde::{Deserialize, Serialize};

use std::fmt::{self, Display, Formatter, write};

use tokio::time::error::Elapsed;

use crate::{
    snmp::{
        group_state_potok_ug405::{GroupStateDefinition, GroupStatePotokUg405},
        group_state_swarco::GroupStateSwarco,
    },
    stage::Stage,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BusinessValue {
    Stage(Stage),
    StageUg405 {
        number: Stage,
        hex: String,
    },
    Integer32(i32),
    Unsigned32(u32),
    Unsigned64(u64),
    Flags {
        bits: Vec<bool>,
    },
    Text(String),
    SiteId {
        bytes: Vec<u8>,
    },
    GroupStatePotokUg405 {
        groups: Vec<GroupStatePotokUg405>,
    },
    /// The state of each signal group returned by Swarco.
    GroupStateSwarco {
        /// Entries in the order reported by the controller.
        groups: Vec<GroupStateSwarco>,
    },
}

impl Display for BusinessValue {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stage(s) => write!(f, "{s}"),
            Self::StageUg405 { number, hex } => write!(f, "{number}"),
            Self::Integer32(v) => write!(f, "{v}"),
            Self::Unsigned32(v) => write!(f, "{v}"),
            Self::Unsigned64(v) => write!(f, "{v}"),
            Self::Flags { bits } => {
                let s: String = bits.iter().map(|v| if *v { '1' } else { '0' }).collect();
                write!(f, "{s}")
            }
            Self::Text(s) => write!(f, "{s}"),
            Self::SiteId { bytes } => write!(f, "{}", String::from_utf8_lossy(&bytes)),
            Self::GroupStatePotokUg405 { groups } => {
                //write!(f, "\n")?;
                for g in groups.iter() {
                    write!(f, "\n")?;
                    let num_group = g.num_group();
                    match g.state() {
                        Some(s) => {
                            let (group, arrow) = s.split_state();
                            write!(f, "G{num_group}={group} → A={arrow}")?;
                        }
                        None => {
                            write!(
                                f,
                                "Group № {num_group}: unexpected state code {}",
                                g.source_code()
                            )?;
                        }
                    }
                }
                Ok(())
            }
            Self::GroupStateSwarco { groups } => {
                if let Some((first, rest)) = groups.split_first() {
                    write!(f, "{first}")?;
                    for group in rest {
                        write!(f, "\n{group}")?;
                    }
                }
                Ok(())
            }
        }
    }
}
