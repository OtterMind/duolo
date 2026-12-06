//! 连接要记住的东西，存在 `~/.duolo/link.json`（只有自己能读：里面有私钥和配对密码）。

use std::path::Path;

use anyhow::Result;
use duolo_core::store::{load_json, save_json};
use duolo_core::CommandResult;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Saved {
    /// 下面的设备和手机属于哪个服务器；换了服务器就重新登记。
    pub server: String,
    /// 这台电脑的私钥（base64）。公钥登记在服务器上，手机用它加密。
    pub key: String,
    /// 在服务器上的设备编号。
    pub device: String,
    /// 配对好的手机。
    pub phones: Vec<PhoneRecord>,
    /// Survives unpairing the last phone and upgrading from a file with existing phones.
    #[serde(default)]
    pub ever_paired: bool,
    /// Only a new first pairing makes this installation eligible for the launch-at-login offer.
    #[serde(default)]
    pub offer_launch_at_login: bool,
    /// 给出去、还没有手机用上的配对密码。
    pub pairings: Vec<OpenPairing>,
    /// 执行过的命令：同一个编号只执行一次，再来就回同样的结果。
    pub done: Vec<DoneCommand>,
    /// 开始执行、还没记下结果的命令。电脑在这期间退出时，重发的命令据此知道上次可能已经执行了一部分。
    pub running: Vec<RunningCommand>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PhoneRecord {
    /// 手机在服务器上的设备编号。
    pub id: String,
    pub name: String,
    pub platform: String,
    /// 手机的公钥（base64）。
    pub key: String,
    /// 配对时的密码（base64），和两边的公钥一起算出密钥。
    pub secret: String,
    /// Unix 毫秒。
    pub paired_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OpenPairing {
    pub secret: String,
    /// Unix 毫秒，过了这个时间服务器上的配对码也失效了。
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoneCommand {
    pub id: String,
    /// 执行的时间（Unix 毫秒）。
    pub at: u64,
    pub result: CommandResult,
    /// 手机发出命令的时间（Unix 毫秒）。手机时钟快时它比 `at` 晚，要记到它过期之后才能忘。
    #[serde(default)]
    pub sent: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningCommand {
    pub id: String,
    /// 开始执行的时间（Unix 毫秒）。
    pub at: u64,
    /// 手机发出命令的时间（Unix 毫秒）。
    #[serde(default)]
    pub sent: u64,
}

/// 执行过的命令编号至少记这么久（比服务器离线信箱的 7 天多一天）。
pub const DONE_TTL_MS: u64 = 8 * 24 * 60 * 60 * 1000;

impl Saved {
    /// 读取；文件损坏时从头来（重新配对就好）。
    pub fn load(path: &Path) -> Self {
        let mut saved: Self = load_json(path).unwrap_or_default();
        saved.ever_paired |= !saved.phones.is_empty();
        saved
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)?;
        // 有私钥和配对密码：只让自己读写。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    /// Consume the pairing secret and announce the first phone only after the new identity is durable.
    pub(crate) fn pair(&mut self, path: &Path, phone: PhoneRecord) -> Result<bool> {
        let mut next = self.clone();
        next.pairings.retain(|p| p.secret != phone.secret);
        next.phones.retain(|p| p.id != phone.id);
        next.phones.push(phone);
        let first = !self.ever_paired;
        next.offer_launch_at_login |= first;
        next.ever_paired = true;
        next.save(path)?;
        *self = next;
        Ok(first)
    }

    /// 去掉过期的配对密码和太旧的命令记录。
    pub fn prune(&mut self, now: u64) {
        self.pairings.retain(|p| p.expires_at > now);
        let keep = |at: u64, sent: u64| now.saturating_sub(at.max(sent)) <= DONE_TTL_MS;
        self.done.retain(|d| keep(d.at, d.sent));
        self.running.retain(|r| keep(r.at, r.sent));
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.running.iter().any(|r| r.id == id)
    }

    pub fn result_of(&self, id: &str) -> Option<&CommandResult> {
        self.done.iter().find(|d| d.id == id).map(|d| &d.result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_legacy_pairing_is_remembered_even_after_unpairing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("link.json");
        assert!(!Saved::load(&path).ever_paired);
        std::fs::write(&path, r#"{"phones":[{"id":"existing"}]}"#).unwrap();
        let mut saved = Saved::load(&path);
        assert!(saved.ever_paired);
        assert!(!saved.offer_launch_at_login);
        saved.phones.clear();
        saved.save(&path).unwrap();
        assert!(Saved::load(&path).ever_paired);
    }

    #[test]
    fn pairing_can_retry_after_a_failed_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("link.json");
        std::fs::create_dir(&path).unwrap();
        let secret = String::from("test secret");
        let mut saved =
            Saved { pairings: vec![OpenPairing { secret: secret.clone(), expires_at: u64::MAX }], ..Saved::default() };
        let before = saved.clone();
        let phone = PhoneRecord { id: "phone".into(), secret, ..PhoneRecord::default() };
        assert!(saved.pair(&path, phone.clone()).is_err());
        assert_eq!(saved, before);
        std::fs::remove_dir(&path).unwrap();
        assert!(saved.pair(&path, phone).unwrap());
        assert!(saved.pairings.is_empty());
        assert!(saved.offer_launch_at_login);
        assert_eq!(Saved::load(&path), saved);
        assert!(!saved.pair(&path, PhoneRecord { id: "second".into(), ..PhoneRecord::default() }).unwrap());
    }

    #[test]
    fn saves_privately_and_prunes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("link.json");
        assert_eq!(Saved::load(&path), Saved::default());
        let mut saved = Saved {
            pairings: vec![
                OpenPairing { secret: "old".into(), expires_at: DONE_TTL_MS + 100 },
                OpenPairing { secret: "new".into(), expires_at: DONE_TTL_MS + 300 },
            ],
            done: vec![
                DoneCommand { id: "a".into(), at: 0, result: CommandResult::default(), sent: 0 },
                DoneCommand { id: "b".into(), at: DONE_TTL_MS, result: CommandResult::default(), sent: 0 },
                // 手机时钟快：按发出的时间算，还要记着，不然重放时 `is_expired` 也拦不住。
                DoneCommand { id: "c".into(), at: 0, result: CommandResult::default(), sent: 10 * DONE_TTL_MS },
            ],
            running: vec![
                RunningCommand { id: "r1".into(), at: 0, sent: 0 },
                RunningCommand { id: "r2".into(), at: DONE_TTL_MS, sent: 0 },
            ],
            ..Saved::default()
        };
        saved.prune(DONE_TTL_MS + 200);
        assert_eq!(saved.pairings.len(), 1);
        assert_eq!(saved.result_of("b"), Some(&CommandResult::default()));
        assert_eq!(saved.result_of("a"), None);
        assert!(saved.result_of("c").is_some());
        assert!(!saved.is_running("r1") && saved.is_running("r2"));
        saved.save(&path).unwrap();
        assert_eq!(Saved::load(&path), saved);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
