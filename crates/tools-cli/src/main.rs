use clap::Parser;

mod cli;
mod commands;
mod logging;

use cli::Cli;

use crate::{cli::print_output, logging::init_file_logging};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let _guard = if matches!(
        cli.command,
        cli::Commands::SnmpAgentLog(_)
            | cli::Commands::ScanScn(_)
            | cli::Commands::Scenario(_)
            | cli::Commands::Snmp2Get { .. }
    ) {
        None
    } else {
        let log_dir = std::env::current_dir()
            .unwrap_or_else(|_| ".".into())
            .join("logs");
        let log_dir_str = log_dir.to_str().expect("Invalid log directory path");
        Some(init_file_logging(log_dir_str, "traffic")?)
    };

    match cli.command {
        cli::Commands::Poll { config, view } => commands::poll::run(config, view).await?,
        cli::Commands::Scenario(args) => {
            commands::scenario::run(&args.config, args.target.as_deref()).await?
        }
        cli::Commands::Snmp2Get { config } => commands::snmp2_get::run(&config).await?,
        cli::Commands::ToScn { input, output } => {
            let res = commands::scn::run_from_string(input)?;
            print_output(output, &res)?;
        }
        cli::Commands::FromScn { input, output } => {
            let res = commands::scn::run_from_scn(input)?;
            print_output(output, &res)?;
        }
        cli::Commands::ScanScn(args) => commands::scan_scn::run(*args).await?,
        cli::Commands::SnmpAgentLog(args) => {
            commands::potok_log::run(&args.input, args.output.as_deref())?;
        }
    }

    Ok(())
}
