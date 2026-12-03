use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use tokio::sync::mpsc::{
    self,
    error::{SendError, TrySendError},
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
        capacity: usize,
    ) -> Self {
        Self {
            sender,
            queue: Arc::new(QueueAdmission {
                depth: AtomicUsize::new(0),
                capacity,
                monitor_id,
            }),
        }
    }

    /// Enqueues an internal message regardless of the request admission limit.
    pub(super) fn send(&self, message: impl Into<T>) -> Result<(), SendError<()>> {
        let message = message.into();
        self.queue.depth.fetch_add(1, Ordering::Relaxed);
        self.send_counted(message)
    }

    pub(super) fn try_send_request(&self, message: impl Into<T>) -> Result<(), TrySendError<()>> {
        if self.is_closed() {
            return Err(TrySendError::Closed(()));
        }
        let message = message.into();
        if let Err(depth) =
            self.queue
                .depth
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |depth| {
                    (depth < self.queue.capacity).then_some(depth + 1)
                })
        {
            tracing::warn!(
                monitor_id = %self.queue.monitor_id,
                queue_depth = depth,
                capacity = self.admission_limit(),
                "monitor rejected request at queue admission limit"
            );
            return Err(TrySendError::Full(()));
        }
        self.send_counted(message)
            .map_err(|_| TrySendError::Closed(()))
    }

    pub(super) fn admission_limit(&self) -> usize {
        self.queue.capacity
    }

    pub(super) fn depth(&self) -> usize {
        let depth = self.queue.depth.load(Ordering::Relaxed);
        if self.is_closed() { 0 } else { depth }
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
        Self::monitored(sender, MonitorId::generate(), usize::MAX)
    }
}
