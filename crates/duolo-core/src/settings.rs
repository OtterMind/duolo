//! 界面里修改的偏好设置，保存在 `~/.duolo/settings.json`。
//!
//! 和 `config.toml` 分开：`config.toml` 由用户手写，程序只读不写；这里的内容由界面修改。

use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::store::{load_json, save_json};

/// 跟随系统语言。
pub const LANGUAGE_AUTO: &str = "auto";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 界面语言：`auto` 跟随系统，或者语言代码（`en`、`zh-CN`、`ja` 等，见 `app/src/i18n`）。
    pub language: String,
    /// 说完后是否整理成指令；没有设置过时用 `config.toml` 里的 `voice.organize`。
    pub voice_organize: Option<bool>,
    /// 语音输入要认准的词（产品名、库名、人名……），识别时当热词发给服务器。
    #[serde(default)]
    pub voice_words: Vec<String>,
    /// 上次叫来审阅的 Agent（插件 id）。任务自己没选过时用它，再没有就用 `config.toml` 的 `reviewer`。
    pub reviewer: Option<String>,
    /// 上次选的运行方式（`terminal` / `chat`），新任务的 Agent 支持的话照着用。
    pub surface: Option<crate::Surface>,
    /// 每种 Agent（插件 id）用哪个账号：账号文件夹的路径，没有记录时用默认账号（不设插件的 `[account].home_env`）。
    pub accounts: std::collections::BTreeMap<String, String>,
    /// 一个账号的额度用完时自动换下一个账号接着做；没有设置过时开着。
    pub auto_switch_account: Option<bool>,
    /// 任务等你确认、回答问题或出错时发系统通知；没有设置过时开着。
    #[serde(default)]
    pub notify_needs_you: Option<bool>,
    /// 任务写完、审完时发系统通知；没有设置过时开着。
    #[serde(default)]
    pub notify_done: Option<bool>,
    /// 在后台自动检查 Duolo 的新版本；没有设置过时开着。
    #[serde(default)]
    pub auto_check_updates: Option<bool>,
    /// 配好对的手机能不能打开这台电脑本机的网页（localhost 预览）；没有设置过时开着。
    #[serde(default)]
    pub phone_localhost: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: LANGUAGE_AUTO.into(),
            voice_organize: None,
            voice_words: Vec::new(),
            reviewer: None,
            surface: None,
            accounts: Default::default(),
            auto_switch_account: None,
            notify_needs_you: None,
            notify_done: None,
            auto_check_updates: None,
            phone_localhost: None,
        }
    }
}

impl Settings {
    /// 读取；文件损坏时按默认值（只是偏好，下次修改时会重新写好）。
    pub fn load(path: &Path) -> Result<Self> {
        match load_json(path) {
            Err(err) if err.chain().any(|e| e.is::<serde_json::Error>()) => Ok(Self::default()),
            result => result,
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_auto_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::load(&path).unwrap().language, LANGUAGE_AUTO);
        Settings { language: "ja".into(), ..Settings::default() }.save(&path).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded.language, "ja");
        assert_eq!(loaded.voice_organize, None);
    }

    #[test]
    fn damaged_file_is_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{\"language\":").unwrap();
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
    }
}
