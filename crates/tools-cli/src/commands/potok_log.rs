use std::{
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Cursor, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use chrono::Local;
use tempfile::{NamedTempFile, tempfile_in};
use tools_core::potok_log::{SnmpAgentLogSummary, process_snmp_agent_log};

const REPORT_MARKER: &str = "# tctl snmp-agent-log report v1";
const TIMESTAMP_FORMAT: &str = "%Y-%m-%d %H:%M:%S,%3f";

pub fn run(input: &Path, output: Option<&Path>) -> Result<()> {
    let (summary, destination) = if input == Path::new("-") {
        process(io::stdin().lock(), output).context("processing stdin")?
    } else {
        let file = File::open(input).with_context(|| format!("opening {}", input.display()))?;
        process(BufReader::new(file), output)
            .with_context(|| format!("processing {}", input.display()))?
    };

    let mut console = io::stderr().lock();
    write_summary(&mut console, "", &summary)?;
    match destination {
        Some(path) => writeln!(console, "Output: {}", path.display())?,
        None => writeln!(console, "Output: stdout")?,
    }
    Ok(())
}

fn process(
    mut input: impl BufRead,
    output: Option<&Path>,
) -> Result<(SnmpAgentLogSummary, Option<PathBuf>)> {
    let mut first_line = Vec::new();
    input.read_until(b'\n', &mut first_line)?;
    let marker = first_line.strip_suffix(b"\n").unwrap_or(&first_line);
    let marker = marker.strip_suffix(b"\r").unwrap_or(marker);
    if marker == REPORT_MARKER.as_bytes() {
        bail!("input is already a processed SNMP agent log");
    }
    let input = Cursor::new(first_line).chain(input);

    if output == Some(Path::new("-")) {
        let mut stdout = BufWriter::new(io::stdout().lock());
        let summary = process_snmp_agent_log(input, &mut stdout)?;
        stdout.flush().context("writing to stdout")?;
        return Ok((summary, None));
    }

    let directory = output
        .and_then(Path::parent)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let default_stem = format!("processed_snmp_log_{}", Local::now().format("%Y-%m-%d_%H-%M-%S"));
    let (summary, path) = write_report(input, directory, output, &default_stem)?;
    Ok((summary, Some(path)))
}

fn write_report(
    input: impl BufRead,
    directory: &Path,
    output: Option<&Path>,
    default_stem: &str,
) -> Result<(SnmpAgentLogSummary, PathBuf)> {
    let mut body = tempfile_in(directory)
        .with_context(|| format!("creating temporary log in {}", directory.display()))?;
    let summary = {
        let mut body = BufWriter::new(&mut body);
        let summary = process_snmp_agent_log(input, &mut body)?;
        body.flush().context("writing the annotated log")?;
        summary
    };
    body.rewind().context("rewinding the annotated log")?;

    let mut report = NamedTempFile::new_in(directory)
        .with_context(|| format!("creating temporary report in {}", directory.display()))?;
    {
        let mut writer = BufWriter::new(report.as_file_mut());
        writeln!(writer, "{REPORT_MARKER}")?;
        write_summary(&mut writer, "# ", &summary)?;
        writeln!(writer)?;
        io::copy(&mut body, &mut writer)?;
        writer.flush().context("writing the report")?;
    }

    let path = publish_report(report, directory, output, default_stem)?;
    Ok((summary, path))
}

fn publish_report(
    mut report: NamedTempFile,
    directory: &Path,
    output: Option<&Path>,
    default_stem: &str,
) -> Result<PathBuf> {
    if let Some(path) = output {
        report
            .persist_noclobber(path)
            .with_context(|| format!("publishing {}", path.display()))?;
        return Ok(path.to_owned());
    }

    let mut suffix = 1;
    loop {
        let filename = if suffix == 1 {
            format!("{default_stem}.log")
        } else {
            format!("{default_stem}_{suffix}.log")
        };
        let path = directory.join(filename);
        match report.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                report = error.file;
                suffix += 1;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("publishing {}", path.display()));
            }
        }
    }
}

fn write_summary(
    mut output: impl Write,
    prefix: &str,
    summary: &SnmpAgentLogSummary,
) -> io::Result<()> {
    if let Some(period) = summary.period {
        let start = period.earliest.format(TIMESTAMP_FORMAT);
        let end = period.latest.format(TIMESTAMP_FORMAT);
        let milliseconds = period.duration().num_milliseconds();
        let seconds = milliseconds / 1000;
        let fraction = milliseconds % 1000;
        writeln!(output, "{prefix}Period: {start} .. {end}")?;
        writeln!(output, "{prefix}Duration: {seconds}.{fraction:03} s")?;
    } else {
        writeln!(output, "{prefix}Period: unavailable")?;
    }
    writeln!(output, "{prefix}Input lines: {}", summary.lines)?;
    writeln!(output, "{prefix}SET utcControlFn records: {}", summary.stage_records)?;

    let mut scns: Vec<_> = summary.scn_counts.iter().collect();
    scns.sort_unstable_by_key(|(scn, _)| scn.as_str());
    writeln!(output, "{prefix}SCNs: {}", scns.len())?;
    for (scn, count) in scns {
        writeln!(output, "{prefix}  {:?}: {count}", scn.as_str())?;
    }

    writeln!(output, "{prefix}Lines with processing issues: {}", summary.issues.len())?;
    for issue in &summary.issues {
        writeln!(output, "{prefix}  Input line {}: {}", issue.line, issue.kind)?;
    }
    Ok(())
}
