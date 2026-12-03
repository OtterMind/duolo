//! The live status file shared by the desktop and CLI.
use crate::events::now_millis;
use anyhow::Result;
use duolo_core::{wire::TaskState, Paths, TaskId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 实时状态文件多久没更新就当桌面应用没开（它每 [`LIVE_EVERY_MS`] 写一次）。
const LIVE_STALE_MS: u64 = 10_000;
/// 桌面应用多久写一次实时状态。
pub const LIVE_EVERY_MS: u64 = 2_000;

/// 桌面应用写下的一个任务的实时状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTask {
    pub state: TaskState,
    /// 正在审阅。
    #[serde(default)]
    pub reviewing: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LiveFile {
    /// Unix 毫秒。
    at: u64,
    tasks: BTreeMap<u64, LiveTask>,
}

/// 桌面应用定时调用：写下各任务的实时状态。
pub fn write_live(paths: &Paths, tasks: impl IntoIterator<Item = (TaskId, LiveTask)>) -> Result<()> {
    let file = LiveFile { at: now_millis(), tasks: tasks.into_iter().map(|(id, live)| (id.0, live)).collect() };
    let path = paths.live_file();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&file)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// 读桌面应用写下的实时状态；桌面应用没开（文件太旧或者没有）时为 None。
pub fn read_live(paths: &Paths) -> Option<BTreeMap<TaskId, LiveTask>> {
    let file: LiveFile = serde_json::from_slice(&std::fs::read(paths.live_file()).ok()?).ok()?;
    if now_millis().saturating_sub(file.at) > LIVE_STALE_MS {
        return None;
    }
    Some(file.tasks.into_iter().map(|(id, live)| (TaskId(id), live)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_states_are_read_only_while_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        assert!(read_live(&paths).is_none());
        let live = LiveTask { state: TaskState::Writing, reviewing: false };
        write_live(&paths, [(TaskId(3), live)]).unwrap();
        assert_eq!(read_live(&paths).unwrap()[&TaskId(3)], live);
        let old = serde_json::json!({"at": 1, "tasks": {}});
        std::fs::write(paths.live_file(), old.to_string()).unwrap();
        assert!(read_live(&paths).is_none(), "stale desktop heartbeat");
    }
}
