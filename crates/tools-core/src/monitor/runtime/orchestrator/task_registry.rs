use std::collections::BTreeMap;

use crate::monitor::{MonitorCommandError, MonitorId, MonitorSnapshot, TaskConfig, TaskId};

use super::entry::Entry;

pub(in crate::monitor::runtime) struct TaskRegistry {
    pub(super) entries: BTreeMap<TaskId, Entry>,
    next_id: u64,
}

impl Default for TaskRegistry {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            next_id: 1,
        }
    }
}

impl TaskRegistry {
    pub(super) fn entry_mut(&mut self, id: TaskId) -> Result<&mut Entry, MonitorCommandError> {
        self.entries
            .get_mut(&id)
            .ok_or(MonitorCommandError::TaskNotFound(id))
    }

    pub(in crate::monitor::runtime) fn register(&mut self, config: TaskConfig) -> TaskId {
        let id = TaskId(self.next_id);
        self.next_id += 1;
        self.entries.insert(id, Entry::new(id, config));
        id
    }

    pub(in crate::monitor::runtime) fn snapshot(
        &self,
        id: MonitorId,
        next_seq: u64,
    ) -> MonitorSnapshot {
        MonitorSnapshot {
            monitor_id: id,
            next_seq,
            tasks: self.entries.values().map(Entry::snapshot).collect(),
        }
    }
}
