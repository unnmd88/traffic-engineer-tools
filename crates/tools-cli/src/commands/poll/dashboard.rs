use chrono::Local;
use tokio::{
    sync::broadcast,
    time::{Duration, MissedTickBehavior, interval, timeout},
};
use tools_core::{
    DT_FMT,
    monitor::{
        MonitorCommandError, MonitorEvent, MonitorHandle, MonitorSnapshot, MonitorSubscription,
    },
};

use super::{
    compact,
    render::{LINE_DOUBLE_LN, format_snapshot},
};
use crate::cli::PollView;

pub async fn run(
    handle: &MonitorHandle,
    subscription: MonitorSubscription,
    view: PollView,
) -> Result<(), MonitorCommandError> {
    let MonitorSubscription {
        mut snapshot,
        mut events,
    } = subscription;
    let monitor_id = *handle.id();
    let app_created_at = Local::now();
    let app_created_at_fmt = app_created_at.format(DT_FMT);
    let mut refresh = interval(Duration::from_millis(100));
    refresh.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        clear_screen();
        let now = Local::now();
        match view {
            PollView::Classic => {
                let uptime = now - app_created_at;
                println!(
                    "{LINE_DOUBLE_LN}Monitor ID: {monitor_id}\nUptime: {}m {}s. Started: {app_created_at_fmt}\n{LINE_DOUBLE_LN}\n{}",
                    uptime.num_minutes(),
                    uptime.num_seconds() % 60,
                    format_snapshot(&snapshot.tasks),
                );
            }
            PollView::Compact => {
                let width = crossterm::terminal::size()
                    .map(|(width, _)| usize::from(width))
                    .unwrap_or(80)
                    .max(1);
                print!("{}", compact::format_snapshot(&snapshot.tasks, app_created_at, now, width));
            }
        }

        let updated = match view {
            PollView::Classic => wait_for_update(&snapshot, &mut events).await,
            PollView::Compact => {
                match timeout(Duration::from_secs(1), wait_for_update(&snapshot, &mut events)).await
                {
                    Ok(updated) => updated,
                    Err(_) => continue,
                }
            }
        };
        if !updated {
            return Ok(());
        }
        loop {
            refresh.tick().await;
            match handle.get_snapshot().await {
                Err(MonitorCommandError::QueueFull { .. }) => {}
                result => {
                    snapshot = result?;
                    break;
                }
            }
        }
    }
}

async fn wait_for_update(
    snapshot: &MonitorSnapshot,
    events: &mut broadcast::Receiver<MonitorEvent>,
) -> bool {
    loop {
        match events.recv().await {
            Ok(event)
                if event.metadata.monitor_id != snapshot.monitor_id
                    || event.metadata.seq >= snapshot.next_seq =>
            {
                return true;
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => return true,
            Err(broadcast::error::RecvError::Closed) => return false,
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn clear_screen() {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(b"\x1b[H\x1b[2J\x1b[3J");
    let _ = out.flush();
}

#[cfg(target_os = "windows")]
fn clear_screen() {
    use std::io::stdout;

    use crossterm::{
        cursor::MoveTo,
        execute,
        terminal::{Clear, ClearType},
    };
    let _ = execute!(stdout(), Clear(ClearType::All), MoveTo(0, 0));
}

#[cfg(test)]
mod tests {
    use tools_core::{
        monitor::{
            Monitor, PollSchedule, ScenarioSpec, SnmpGetScenarioSpec, SnmpGetSpec, TaskConfig,
        },
        polling::AttemptConfig,
    };

    use super::*;

    fn task(name: &str) -> TaskConfig {
        let request =
            SnmpGetSpec::from_raw("127.0.0.1".to_string(), 161, "public".to_string(), None, vec![])
                .unwrap();
        let attempt = AttemptConfig::try_new(Duration::from_millis(10), 0, Duration::ZERO).unwrap();
        let scenario = ScenarioSpec::SnmpGet(
            SnmpGetScenarioSpec::try_new(
                request,
                PollSchedule::FixedDelay {
                    delay: Duration::from_secs(1),
                },
                attempt,
            )
            .unwrap(),
        );
        TaskConfig::try_new(name.to_string(), scenario, 0).unwrap()
    }

    #[tokio::test]
    async fn subscription_updates_skip_events_already_in_the_snapshot() {
        let running = Monitor::new().spawn();
        let handle = running.handle();
        let mut events = handle.subscribe();
        handle.register_task(task("first")).await.unwrap();
        let snapshot = handle.get_snapshot().await.unwrap();
        handle.register_task(task("second")).await.unwrap();

        assert!(wait_for_update(&snapshot, &mut events).await);
        assert!(matches!(events.try_recv(), Err(broadcast::error::TryRecvError::Empty)));
        running.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn subscription_updates_finish_after_covered_events_and_channel_closure() {
        let running = Monitor::new().spawn();
        let handle = running.handle();
        let mut events = handle.subscribe();
        handle.register_task(task("first")).await.unwrap();
        let snapshot = handle.get_snapshot().await.unwrap();
        running.shutdown().await.unwrap();

        assert!(!wait_for_update(&snapshot, &mut events).await);
    }

    #[tokio::test]
    async fn subscription_updates_request_refresh_after_lagging() {
        let running = Monitor::new().spawn();
        let handle = running.handle();
        let mut source_events = handle.subscribe();
        let (sender, mut events) = broadcast::channel(1);
        for name in ["first", "second", "third"] {
            handle.register_task(task(name)).await.unwrap();
            sender.send(source_events.recv().await.unwrap()).unwrap();
        }
        let snapshot = handle.get_snapshot().await.unwrap();
        drop(sender);

        assert!(wait_for_update(&snapshot, &mut events).await);
        assert!(!wait_for_update(&snapshot, &mut events).await);
        running.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn subscription_updates_request_refresh_when_the_application_changes() {
        let running = Monitor::new().spawn();
        let handle = running.handle();
        handle.register_task(task("first")).await.unwrap();
        let snapshot = handle.get_snapshot().await.unwrap();
        let other_running = Monitor::new().spawn();
        let other = other_running.handle();
        let mut events = other.subscribe();
        other.register_task(task("other")).await.unwrap();

        assert!(wait_for_update(&snapshot, &mut events).await);
        running.shutdown().await.unwrap();
        other_running.shutdown().await.unwrap();
    }
}
