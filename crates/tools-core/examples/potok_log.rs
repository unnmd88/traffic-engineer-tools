//! Annotate a Potok SNMP agent log with the public library API.
//!
//! Run with `cargo run -p tools-core --example potok_log -- input.log > annotated.log`.

use std::{
    env,
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    path::Path,
};

use anyhow::{Context, Result, bail};
use tools_core::potok_log::annotate_snmp_agent_log;

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().collect();
    let [_, input] = args.as_slice() else {
        bail!("usage: potok_log <input.log>");
    };
    let path = Path::new(input);
    let input =
        BufReader::new(File::open(path).with_context(|| format!("opening {}", path.display()))?);
    let mut output = BufWriter::new(io::stdout().lock());

    annotate_snmp_agent_log(input, &mut output)
        .with_context(|| format!("annotating {}", path.display()))?;
    output.flush().context("writing the annotated log")
}
