use tokio::sync::{
    mpsc::{
        self,
        error::{SendError, TrySendError},
    },
    watch,
};

use super::MonitorId;

pub(super) struct ChannelSender<T> {
    sender: mpsc::Sender<T>,
    monitor_id: MonitorId,
    saturated: watch::Sender<bool>,
}

impl<T> Clone for ChannelSender<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            monitor_id: self.monitor_id,
            saturated: self.saturated.clone(),
        }
    }
}

impl<T> ChannelSender<T> {
    pub(super) fn monitored(
        sender: mpsc::Sender<T>,
        monitor_id: MonitorId,
        saturated: watch::Sender<bool>,
    ) -> Self {
        Self {
            sender,
            monitor_id,
            saturated,
        }
    }

    pub(super) async fn send(&self, message: impl Into<T>) -> Result<(), SendError<()>> {
        self.reserve().await?.send(message.into());
        Ok(())
    }

    pub(super) fn send_while_running(&self, message: impl Into<T>) -> Result<(), SendError<()>> {
        self.reserve_while_running()?.send(message.into());
        Ok(())
    }

    pub(super) async fn reserve(&self) -> Result<mpsc::Permit<'_, T>, SendError<()>> {
        match self.try_reserve() {
            Ok(permit) => Ok(permit),
            Err(TrySendError::Closed(())) => Err(SendError(())),
            Err(TrySendError::Full(())) => self.sender.reserve().await,
        }
    }

    /// Rejects new work on saturation, leaving reliable reservations available for results.
    pub(super) fn reserve_while_running(&self) -> Result<mpsc::Permit<'_, T>, SendError<()>> {
        if *self.saturated.borrow() {
            return Err(SendError(()));
        }
        self.try_reserve().map_err(|_| SendError(()))
    }

    fn try_reserve(&self) -> Result<mpsc::Permit<'_, T>, TrySendError<()>> {
        let result = self.sender.try_reserve();
        if matches!(result, Err(TrySendError::Full(())))
            && self
                .saturated
                .send_if_modified(|full| !std::mem::replace(full, true))
        {
            tracing::error!(
                monitor_id = %self.monitor_id,
                capacity = self.sender.max_capacity(),
                "ordered monitor queue is full; shutting down"
            );
        }
        result
    }

    pub(super) async fn closed(&self) {
        self.sender.closed().await;
    }

    #[cfg(test)]
    pub(super) fn for_test(sender: mpsc::Sender<T>) -> Self {
        Self::monitored(sender, MonitorId::generate(), watch::channel(false).0)
    }

    #[cfg(test)]
    pub(super) fn raw(&self) -> &mpsc::Sender<T> {
        &self.sender
    }
}
