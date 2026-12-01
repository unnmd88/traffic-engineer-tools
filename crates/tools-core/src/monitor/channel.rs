use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use tokio::sync::{
    mpsc::{
        self,
        error::{SendError, TrySendError},
    },
    watch,
};

use super::MonitorId;

pub(super) struct ChannelSender<T> {
    sender: mpsc::UnboundedSender<T>,
    queue: Arc<QueueAdmission>,
}

struct QueueAdmission {
    // Includes senders that have claimed admission but have yet to publish the message.
    depth: AtomicUsize,
    capacity: usize,
    monitor_id: MonitorId,
    saturated: watch::Sender<bool>,
}

impl<T> Clone for ChannelSender<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            queue: Arc::clone(&self.queue),
        }
    }
}

impl<T> ChannelSender<T> {
    pub(super) fn monitored(
        sender: mpsc::UnboundedSender<T>,
        monitor_id: MonitorId,
        saturated: watch::Sender<bool>,
        capacity: usize,
    ) -> Self {
        Self {
            sender,
            queue: Arc::new(QueueAdmission {
                depth: AtomicUsize::new(0),
                capacity,
                monitor_id,
                saturated,
            }),
        }
    }

    /// Enqueues a worker message regardless of the command admission limit.
    pub(super) fn send(&self, message: impl Into<T>) -> Result<(), SendError<()>> {
        let message = message.into();
        self.queue.depth.fetch_add(1, Ordering::Relaxed);
        self.send_counted(message)
    }

    pub(super) fn send_while_running(&self, message: impl Into<T>) -> Result<(), TrySendError<()>> {
        if self.is_closed() {
            return Err(TrySendError::Closed(()));
        }
        if *self.queue.saturated.borrow() {
            return Err(TrySendError::Full(()));
        }
        let message = message.into();
        if self
            .queue
            .depth
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |depth| {
                (depth < self.queue.capacity).then_some(depth + 1)
            })
            .is_err()
        {
            if self
                .queue
                .saturated
                .send_if_modified(|full| !std::mem::replace(full, true))
            {
                tracing::error!(
                    monitor_id = %self.queue.monitor_id,
                    capacity = self.admission_limit(),
                    "monitor queue admission limit reached; shutting down"
                );
            }
            return Err(TrySendError::Full(()));
        }
        self.send_counted(message)
            .map_err(|_| TrySendError::Closed(()))
    }

    pub(super) fn admission_limit(&self) -> usize {
        self.queue.capacity
    }

    pub(super) fn message_received(&self) {
        self.queue.depth.fetch_sub(1, Ordering::Relaxed);
    }

    fn send_counted(&self, message: T) -> Result<(), SendError<()>> {
        self.sender.send(message).map_err(|_| {
            self.message_received();
            SendError(())
        })
    }

    pub(super) fn is_closed(&self) -> bool {
        self.sender.is_closed()
    }

    pub(super) async fn closed(&self) {
        self.sender.closed().await;
    }

    #[cfg(test)]
    pub(super) fn for_test(sender: mpsc::UnboundedSender<T>) -> Self {
        Self::monitored(sender, MonitorId::generate(), watch::channel(false).0, usize::MAX)
    }
}
