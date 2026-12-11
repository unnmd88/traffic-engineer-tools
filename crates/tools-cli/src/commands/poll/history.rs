use std::{future::pending, path::Path};

use anyhow::{Context, ensure};
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncWrite, AsyncWriteExt, BufWriter},
    sync::broadcast::{self, error::RecvError},
    task::JoinHandle,
};
use tools_core::monitor::MonitorEvent;

pub async fn open(path: &Path) -> anyhow::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await
        .with_context(|| format!("cannot open history file {}", path.display()))
}

pub async fn write<W>(
    writer: W,
    mut events: broadcast::Receiver<MonitorEvent>,
) -> anyhow::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let mut writer = BufWriter::new(writer);
    let mut skipped = 0_u64;
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(RecvError::Closed) => break,
            Err(RecvError::Lagged(count)) => {
                skipped = skipped.saturating_add(count);
                tracing::warn!(
                    skipped = count,
                    "history writer lagged; event journal is incomplete"
                );
                continue;
            }
        };
        let mut line = serde_json::to_vec(&event).context("cannot serialize history event")?;
        line.push(b'\n');
        writer
            .write_all(&line)
            .await
            .context("cannot write history event")?;
        writer.flush().await.context("cannot flush history file")?;
    }
    writer.flush().await.context("cannot flush history file")?;
    ensure!(skipped == 0, "event journal is incomplete ({skipped} skipped)");
    Ok(())
}

pub async fn wait(writer: &mut Option<JoinHandle<anyhow::Result<()>>>) -> anyhow::Result<()> {
    let result = match writer.as_mut() {
        Some(writer) => writer.await,
        None => pending().await,
    };
    writer.take();
    result.context("history writer task failed")?
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt, BufReader, duplex};
    use tools_core::monitor::{EventData, Monitor, MonitorId};

    use super::*;
    use crate::commands::poll::config;

    fn event() -> MonitorEvent {
        serde_json::from_value(serde_json::json!({
            "metadata": {
                "seq": 0,
                "at": "2026-11-07T00:00:00Z",
                "monitor_id": MonitorId::generate(),
                "task_id": 1,
                "generation": 0,
                "revision": 1
            },
            "data": {
                "type": "operation_finished",
                "context": { "operation_id": 0, "generation": 0, "revision": 1 },
                "report": {
                    "started_at": "2026-11-07T00:00:00Z",
                    "finished_at": "2026-11-07T00:00:01.200Z",
                    "elapsed": { "secs": 1, "nanos": 200000000 },
                    "completion": {
                        "type": "returned",
                        "detail": {
                            "type": "snmp_get",
                            "report": {
                                "config": {
                                    "timeout": { "secs": 1, "nanos": 0 },
                                    "retries": 1,
                                    "retry_delay": { "secs": 0, "nanos": 100000000 }
                                },
                                "attempts": [
                                    {
                                        "started_after": { "secs": 0, "nanos": 0 },
                                        "elapsed": { "secs": 1, "nanos": 0 },
                                        "outcome": "TimedOut"
                                    },
                                    {
                                        "started_after": { "secs": 1, "nanos": 100000000 },
                                        "elapsed": { "secs": 0, "nanos": 100000000 },
                                        "outcome": { "Failed": {
                                            "error": { "Client": {
                                                "target": "127.0.0.1:161",
                                                "reason": "first line\nsecond line"
                                            } },
                                            "retryable": false
                                        } }
                                    }
                                ],
                                "outcome": "NonRetryableFailure"
                            }
                        }
                    }
                }
            }
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn events_are_flushed_as_single_json_lines_before_the_channel_closes() {
        let (writer, reader) = duplex(4096);
        let (sender, receiver) = broadcast::channel(1);
        let task = tokio::spawn(write(writer, receiver));
        let expected = event();
        sender.send(expected.clone()).unwrap();
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(1), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(line.lines().count(), 1);
        let decoded: MonitorEvent = serde_json::from_str(&line).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), serde_json::to_value(expected).unwrap());
        drop(sender);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn writer_errors_close_the_receiver_and_reach_the_caller() {
        let (writer, reader) = duplex(4096);
        drop(reader);
        let (sender, receiver) = broadcast::channel(1);
        let mut task = Some(tokio::spawn(write(writer, receiver)));
        sender.send(event()).unwrap();
        let error = wait(&mut task).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert_eq!(sender.receiver_count(), 0);
        assert!(task.is_none());
    }

    #[tokio::test]
    async fn lag_leaves_a_sequence_gap_and_is_reported_after_draining() {
        let (writer, reader) = duplex(4096);
        let (sender, events) = broadcast::channel(1);
        let mut last = event();
        sender.send(last.clone()).unwrap();
        last.metadata.seq = 1;
        sender.send(last).unwrap();
        drop(sender);

        let error = write(writer, events).await.unwrap_err();
        assert_eq!(error.to_string(), "event journal is incomplete (1 skipped)");
        let mut lines = BufReader::new(reader).lines();
        let line = lines.next_line().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<MonitorEvent>(&line)
                .unwrap()
                .metadata
                .seq,
            1
        );
        assert!(lines.next_line().await.unwrap().is_none());
    }

    async fn record_session(path: &Path) -> MonitorId {
        let file = open(path).await.unwrap();
        let monitor = Monitor::new();
        let mut writer = Some(tokio::spawn(write(file, monitor.subscribe())));
        let running = monitor.spawn();
        let handle = running.handle();
        let monitor_id = *handle.id();
        let mut config = config::load_from_yaml(
            "tasks:\n  - name: idle\n    interval: 1s\n    limit: 0\n    attempt_config:\n      timeout: 1s\n      retries: 0\n      retry_delay: 0s\n    query:\n      query_type: snmpget\n      target:\n        host: 127.0.0.1\n      community: public\n      oids:\n        - oid: 1.3.6.1.2.1.1.1.0\n",
        )
        .unwrap();
        let id = handle
            .register_task(config.tasks.remove(0).config)
            .await
            .unwrap();
        handle.remove_task(id).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            running.shutdown().await.unwrap();
            wait(&mut writer).await.unwrap();
        })
        .await
        .unwrap();
        monitor_id
    }

    #[tokio::test]
    async fn shutdown_drains_events_and_later_sessions_append_to_the_file() {
        let path =
            std::env::temp_dir().join(format!("tctl-history-{}.jsonl", MonitorId::generate()));
        let first = record_session(&path).await;
        let second = record_session(&path).await;
        let content = tokio::fs::read_to_string(&path).await.unwrap();
        tokio::fs::remove_file(&path).await.unwrap();
        let events: Vec<MonitorEvent> = content
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events.len(), 4);
        assert_ne!(first, second);
        for (session, monitor_id) in events.chunks_exact(2).zip([first, second]) {
            assert_eq!(session[0].metadata.monitor_id, monitor_id);
            assert_eq!(session[1].metadata.monitor_id, monitor_id);
            assert_eq!(session[0].metadata.seq, 0);
            assert_eq!(session[1].metadata.seq, 1);
            assert_eq!(session[0].metadata.task_id, session[1].metadata.task_id);
            assert!(matches!(session[0].data, EventData::TaskRegistered(_)));
            assert!(matches!(session[1].data, EventData::TaskRemoved));
        }
    }
}
