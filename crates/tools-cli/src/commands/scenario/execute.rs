use std::{fs, path::Path, time::Instant};

use anyhow::{Context, Result};
use tools_core::snmp::ScenarioOutcome;

use super::{
    config,
    render::{format_metrics, format_sample},
};

pub async fn run(path: &Path, target: Option<&str>) -> Result<()> {
    let content = fs::read_to_string(path)
        .with_context(|| format!("Read scenario configuration {}", path.display()))?;
    let (spec, options) = config::load(&content, target)
        .with_context(|| format!("Load scenario configuration {}", path.display()))?;

    let preparation_started = Instant::now();
    let mut prepared = spec.plan()?.prepare(options).await?;
    let execution_started = Instant::now();
    let outcome = prepared.execute().await?;
    let execution = execution_started.elapsed();
    let preparation = execution_started.duration_since(preparation_started);

    match outcome {
        ScenarioOutcome::Get(samples) => {
            for (index, sample) in samples.iter().enumerate() {
                if index > 0 {
                    println!();
                }
                println!("{}", format_sample(sample));
            }
        }
        ScenarioOutcome::SetAcknowledged => println!("Agent acknowledged the SET"),
        ScenarioOutcome::PhaseAcknowledged { stage } => {
            println!("Controller acknowledged the request for phase {stage}");
        }
        ScenarioOutcome::PhaseCycleCompleted => println!("Phase cycle completed"),
        _ => println!("SNMP scenario completed"),
    }

    println!("\n{}", format_metrics(preparation, execution));
    Ok(())
}
