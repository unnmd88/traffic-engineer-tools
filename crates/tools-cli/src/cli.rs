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

/// Формат вывода
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum OutputFormat {
    /// Человекочитаемый текст (по умолчанию)
    #[default]
    Human,
    /// JSON
    Json,
    /// Pretty JSON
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

    ToScn {
        input: String,
        #[arg(short, long, value_enum, default_value_t = OutputFormat::Human)]
        output: OutputFormat,
    },

    FromScn {
        input: String,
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
