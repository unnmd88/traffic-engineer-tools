use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    path::Path,
};

use anyhow::{Context, Result};
use tools_core::potok_log::annotate_snmp_agent_log;

pub fn run(path: &Path) -> Result<()> {
    let input = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut output = BufWriter::new(io::stdout().lock());
    annotate_snmp_agent_log(BufReader::new(input), &mut output)
        .with_context(|| format!("annotating {}", path.display()))?;
    output.flush().context("writing the annotated log")
}
