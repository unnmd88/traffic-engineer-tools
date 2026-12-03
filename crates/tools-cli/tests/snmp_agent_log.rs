use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const INPUT: &[u8] =
    b"2026-11-25 11:36:20,000 - SET 1.3.6.1.4.1.13267.3.2.4.2.1.5.1.6.67.79.48.48.53.52 \x01\n";

fn command(directory: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tctl"));
    command.current_dir(directory).arg("snmp-agent-log");
    command
}

#[test]
fn creates_a_report_and_rejects_it_as_input() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    fs::write(directory.join("snmp_agent.log"), INPUT).unwrap();

    let first = command(directory).output().unwrap();
    let console = String::from_utf8(first.stderr).unwrap();
    assert!(first.status.success(), "{console}");
    assert!(first.stdout.is_empty());
    let path = console
        .lines()
        .find_map(|line| line.strip_prefix("Output: "))
        .unwrap();
    let filename = Path::new(path).file_name().unwrap().to_str().unwrap();
    assert!(filename.starts_with("processed_snmp_log_"));
    assert!(filename.ends_with(".log"));
    let report = fs::read_to_string(directory.join(path)).unwrap();
    assert!(report.starts_with("# tctl snmp-agent-log report v1\n"));
    assert!(report.contains("# Input lines: 1"));
    assert!(report.contains("#   \"CO0054\": 1"));
    assert!(report.contains(" | hexstr: 01 stage: 1 scn: \"CO0054\""));

    let rerun = command(directory)
        .args([path, "-o", "rerun.log"])
        .output()
        .unwrap();
    assert!(!rerun.status.success());
    assert!(
        String::from_utf8(rerun.stderr)
            .unwrap()
            .contains("already a processed SNMP agent log")
    );
    assert!(!directory.join("rerun.log").exists());
}

#[test]
fn streams_stdin_to_stdout_and_preserves_existing_reports() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let mut stream = command(directory)
        .args(["-", "-o", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    stream.stdin.take().unwrap().write_all(INPUT).unwrap();
    let stream = stream.wait_with_output().unwrap();
    let console = String::from_utf8(stream.stderr).unwrap();
    assert!(stream.status.success(), "{console}");
    assert!(console.contains("Input lines: 1"));
    assert!(console.contains("Output: stdout"));
    assert!(stream.stdout.starts_with(b"2026-11-25"));
    assert!(
        stream
            .stdout
            .ends_with(b" | hexstr: 01 stage: 1 scn: \"CO0054\"\n")
    );
    assert_eq!(fs::read_dir(directory).unwrap().count(), 0);

    fs::write(directory.join("snmp_agent.log"), INPUT).unwrap();
    fs::write(directory.join("occupied.log"), b"existing output").unwrap();
    let conflict = command(directory)
        .args(["-o", "occupied.log"])
        .output()
        .unwrap();
    assert!(!conflict.status.success());
    assert_eq!(fs::read(directory.join("occupied.log")).unwrap(), b"existing output");
    assert_eq!(fs::read_dir(directory).unwrap().count(), 2);
}
