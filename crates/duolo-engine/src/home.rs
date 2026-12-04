//! Duolo Bot 的首页：现在要你管的、它能做什么、快捷入口、要不要开巡检（docs/dispatch-bot.md）。
//!
//! 内容由这里给出、翻译好，电脑和手机照着显示，不各写一份；插件以后也往这里加。打开首页不花 token：
//! 点了一项只是把话填进输入框（或者直接发给 bot）。

use duolo_core::text::format_bytes;
use duolo_core::{t, tf, Settings};
use serde::Serialize;

use crate::engine::Engine;

/// 首页。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Home {
    /// 按组列出的能力。
    pub groups: Vec<HomeGroup>,
    /// 快捷入口（能力的 id）。
    pub quick: Vec<String>,
    /// 每个巡检：开没开、最近发现了什么。
    pub patrols: Vec<PatrolView>,
    /// 还没问过要不要开巡检（首页问一次）。
    pub ask_patrols: bool,
    /// 上次巡检的时间，Unix 秒。
    pub patrolled_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeGroup {
    pub id: String,
    pub title: String,
    pub entries: Vec<HomeEntry>,
}

/// 一项能力：点了把 `say` 填进输入框（`send` 时直接发给 bot）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeEntry {
    pub id: String,
    /// 公共图标集里的名字（`duolo_plugin_api::manifest::ICONS`）。
    pub icon: String,
    pub title: String,
    pub body: String,
    pub say: String,
    pub send: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatrolView {
    pub id: String,
    pub title: String,
    pub body: String,
    pub enabled: bool,
    /// 最近一次发现了什么，一句话；没跑过时为 None。
    pub summary: Option<String>,
    /// 最近一次发现了几件要处理的事。
    pub items: u32,
}

/// 内置的能力：（组, id, 图标, 直接发给 bot）。文案的键是 `home.<id>`、`home.<id>Body`、`home.<id>Say`。
const ENTRIES: [(&str, &str, &str, bool); 9] = [
    ("work", "split", "git-branch", false),
    ("work", "progress", "activity", true),
    ("work", "review", "eye", false),
    ("schedule", "automation", "clock", false),
    ("schedule", "patrol", "search", true),
    ("tidy", "clean", "sparkles", true),
    ("tidy", "archive", "list-checks", true),
    ("plugins", "makePlugin", "code", false),
    ("plugins", "findPlugin", "zap", false),
];

const GROUPS: [&str; 4] = ["work", "schedule", "tidy", "plugins"];

const QUICK: [&str; 5] = ["makePlugin", "clean", "progress", "automation", "findPlugin"];

impl Engine {
    /// bot 的首页。
    pub fn bot_home(&self) -> Home {
        let settings = Settings::load(&self.paths().settings_file()).unwrap_or_default();
        let groups = GROUPS
            .iter()
            .map(|group| HomeGroup {
                id: (*group).into(),
                title: t(&format!("home.group.{group}")),
                entries: ENTRIES
                    .iter()
                    .filter(|(g, ..)| g == group)
                    .map(|(_, id, icon, send)| HomeEntry {
                        id: (*id).into(),
                        icon: (*icon).into(),
                        title: t(&format!("home.{id}")),
                        body: t(&format!("home.{id}Body")),
                        say: t(&format!("home.{id}Say")),
                        send: *send,
                    })
                    .collect(),
            })
            .collect();
        let patrols = crate::patrol::patrols()
            .iter()
            .map(|p| {
                let report = self.state().patrol.reports.get(p.id());
                let summary = report.map(|r| match (r.items, r.bytes) {
                    (0, _) => t("home.patrolFine"),
                    (n, 0) => tf("home.patrolItems", &[("count", &n)]),
                    (n, bytes) => {
                        tf(&format!("home.patrol.{}.found", p.id()), &[("count", &n), ("size", &format_bytes(bytes))])
                    }
                });
                PatrolView {
                    id: p.id().into(),
                    title: t(&format!("home.patrol.{}", p.id())),
                    body: t(&format!("home.patrol.{}.body", p.id())),
                    enabled: settings.patrol_enabled(p.id()),
                    summary,
                    items: report.map_or(0, |r| r.items),
                }
            })
            .collect();
        Home {
            groups,
            quick: QUICK.map(String::from).to_vec(),
            patrols,
            ask_patrols: settings.patrols_asked.is_none(),
            patrolled_at: self.state().patrol.last_run_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::tests::engine_with_repo;

    #[test]
    fn every_quick_entry_is_a_capability_and_the_patrol_question_is_asked_once() {
        duolo_core::i18n::set_locale("en");
        let (_dir, engine, _) = engine_with_repo();
        let home = engine.bot_home();
        let ids: Vec<&str> = home.groups.iter().flat_map(|g| g.entries.iter().map(|e| e.id.as_str())).collect();
        assert!(home.quick.iter().all(|q| ids.contains(&q.as_str())));
        assert!(home.groups.iter().all(|g| !g.entries.is_empty()));
        assert!(home.ask_patrols && home.patrols.iter().all(|p| p.enabled && p.summary.is_none()));
        duolo_core::Settings::update(&engine.paths().settings_file(), |s| s.patrols_asked = Some(true)).unwrap();
        assert!(!engine.bot_home().ask_patrols);
    }
}
