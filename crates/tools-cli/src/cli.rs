use std::{fmt::Display, path::PathBuf};

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::Serialize;

#[derive(Parser)]
#[command(version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

/// SCN conversion output format.
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum OutputFormat {
    /// Human-readable text.
    #[default]
    Human,
    /// Compact JSON.
    Json,
    /// Indented JSON.
    PrettyJson,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum PollView {
    Classic,
    #[default]
    Compact,
}

#[derive(Subcommand)]
pub enum Commands {
    Poll {
        #[arg(short, long)]
        config: PathBuf,
        #[arg(long, value_enum, default_value_t = PollView::default())]
        view: PollView,
    },

    /// Execute one scenario from a YAML file.
    Scenario(Box<ScenarioArgs>),

    /// Try the experimental SNMP GET flow with a YAML file.
    Snmp2Get {
        /// GET configuration file.
        #[arg(short, long)]
        config: PathBuf,
    },

    /// Encode an ASCII SCN as an SNMP UTC table index.
    #[command(after_help = "Examples
  tctl to-scn CO101
  tctl to-scn CO101 --output json

The UTC index for CO101 is .1.5.67.79.49.48.49.")]
    ToScn {
        /// Site Control Number (SCN) in ASCII, such as CO101.
        #[arg(value_name = "SCN")]
        input: String,
        /// Output format for the SCN and its UTC index.
        #[arg(short, long, value_enum, default_value_t = OutputFormat::Human)]
        output: OutputFormat,
    },

    /// Decode an SNMP UTC table index into an ASCII SCN.
    #[command(after_help = "Examples
  tctl from-scn .1.5.67.79.49.48.49
  tctl from-scn .1.5.67.79.49.48.49 --output pretty-json

The length in the index counts the decimal ASCII codes. Both examples decode to CO101.")]
    FromScn {
        /// UTC index in the form .1.<length>.<decimal ASCII codes>.
        #[arg(value_name = "UTC_INDEX")]
        input: String,
        /// Output format for the SCN and its UTC index.
        #[arg(short, long, value_enum, default_value_t = OutputFormat::Human)]
        output: OutputFormat,
    },

    /// Probe how a controller exposes its SCN over SNMP.
    ScanScn(Box<crate::commands::scan_scn::ScanScnArgs>),

    /// Annotate a Potok SNMP agent log and summarize its records.
    #[command(after_help = "Examples
  tctl snmp-agent-log
  tctl snmp-agent-log input.log -o report.log
  tctl snmp-agent-log - -o - < input.log > annotated.log

By default, the report is written to ./processed_snmp_log_<date>_<time>.log.
File reports include the summary in the header. The summary and output
destination are also printed to stderr.")]
    SnmpAgentLog(Box<SnmpAgentLogArgs>),
}

#[derive(Args)]
pub struct ScenarioArgs {
    /// Scenario configuration file.
    #[arg(short, long)]
    pub config: PathBuf,
    /// Override the configured endpoint with a host and optional port.
    #[arg(long, value_name = "HOST[:PORT]")]
    pub target: Option<String>,
}

#[derive(Args)]
pub struct SnmpAgentLogArgs {
    /// Input log path. Use '-' to read from stdin.
    #[arg(default_value = "snmp_agent.log")]
    pub input: PathBuf,
    /// Report path. Use '-' to stream annotated lines to stdout.
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,
}

/// Универсальная функция для вывода результата в нужном формате
pub fn print_output<T: Display + Serialize>(format: OutputFormat, value: &T) -> Result<()> {
    match format {
        OutputFormat::Human => println!("{value}"),
        OutputFormat::Json => println!("{}", serde_json::to_string(value)?),
        OutputFormat::PrettyJson => println!("{}", serde_json::to_string_pretty(value)?),
    }
    Ok(())
}
