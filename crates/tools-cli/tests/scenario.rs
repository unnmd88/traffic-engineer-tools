use std::{fs, net::UdpSocket, process::Command};

#[test]
fn get_uses_the_overridden_target_and_times_out_after_one_exchange() {
    let agent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("scenario.yaml");
    fs::write(
        &config,
        r#"
timeout: 100ms
scenario:
  query_type: snmpget
  target:
    host: 127.0.0.1
    port: 1
  community: public
  oids:
    - oid: 1.3.6.1.2.1.1.1.0
"#,
    )
    .unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_tctl"))
        .arg("scenario")
        .arg("--config")
        .arg(config)
        .arg("--target")
        .arg(agent.local_addr().unwrap().to_string())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.to_lowercase().contains("timeout"), "{error}");

    agent.set_nonblocking(true).unwrap();
    let mut buffer = [0; 1024];
    assert!(agent.recv_from(&mut buffer).is_ok());
    assert_eq!(agent.recv_from(&mut buffer).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}
