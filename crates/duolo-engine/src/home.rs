//! Duolo Bot 的首页：现在要你管的、它能做什么、快捷入口、要不要开巡检（docs/dispatch-bot.md）。
//!
//! 内容由这里给出、翻译好，电脑和手机照着显示，不各写一份；插件以后也往这里加。打开首页不花 token：
//! 点了一项只是把话填进输入框（或者直接发给 bot）。

use duolo_core::{t, Settings};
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

/// 内置的一项能力；文案都是语言包里的键。
struct Entry {
    group: &'static str,
    id: &'static str,
    /// 公共图标集里的名字。
    icon: &'static str,
    title: &'static str,
    body: &'static str,
    say: &'static str,
    /// 点了直接发给 bot；否则填进输入框等你接着写。
    send: bool,
}

const ENTRIES: [Entry; 9] = [
    Entry {
        group: "work",
        id: "split",
        icon: "git-branch",
        title: "home.split",
        body: "home.splitBody",
        say: "home.splitSay",
        send: false,
    },
    Entry {
        group: "work",
        id: "progress",
        icon: "activity",
        title: "home.progress",
        body: "home.progressBody",
        say: "home.progressSay",
        send: true,
    },
    Entry {
        group: "work",
        id: "review",
        icon: "eye",
        title: "home.review",
        body: "home.reviewBody",
        say: "home.reviewSay",
        send: false,
    },
    Entry {
        group: "schedule",
        id: "automation",
        icon: "clock",
        title: "home.automation",
        body: "home.automationBody",
        say: "home.automationSay",
        send: false,
    },
    Entry {
        group: "schedule",
        id: "patrol",
        icon: "search",
        title: "home.patrol",
        body: "home.patrolBody",
        say: "home.patrolSay",
        send: true,
    },
    Entry {
        group: "tidy",
        id: "clean",
        icon: "sparkles",
        title: "home.clean",
        body: "home.cleanBody",
        say: "home.cleanSay",
        send: true,
    },
    Entry {
        group: "tidy",
        id: "archive",
        icon: "list-checks",
        title: "home.archive",
        body: "home.archiveBody",
        say: "home.archiveSay",
        send: true,
    },
    Entry {
        group: "plugins",
        id: "makePlugin",
        icon: "code",
        title: "home.makePlugin",
        body: "home.makePluginBody",
        say: "home.makePluginSay",
        send: false,
    },
    Entry {
        group: "plugins",
        id: "findPlugin",
        icon: "zap",
        title: "home.findPlugin",
        body: "home.findPluginBody",
        say: "home.findPluginSay",
        send: false,
    },
];

/// 组的 id 和标题的键，按显示的顺序。
const GROUPS: [(&str, &str); 4] = [
    ("work", "home.group.work"),
    ("schedule", "home.group.schedule"),
    ("tidy", "home.group.tidy"),
    ("plugins", "home.group.plugins"),
];

const QUICK: [&str; 5] = ["makePlugin", "clean", "progress", "automation", "findPlugin"];

impl Engine {
    /// bot 的首页。
    pub fn bot_home(&self) -> Home {
        let settings = Settings::load(&self.paths().settings_file()).unwrap_or_default();
        let groups = GROUPS
            .iter()
            .map(|(group, title)| HomeGroup {
                id: (*group).into(),
                title: t(title),
                entries: ENTRIES
                    .iter()
                    .filter(|e| e.group == *group)
                    .map(|e| HomeEntry {
                        id: e.id.into(),
                        icon: e.icon.into(),
                        title: t(e.title),
                        body: t(e.body),
                        say: t(e.say),
                        send: e.send,
                    })
                    .collect(),
            })
            .collect();
        let patrols = crate::patrol::patrols()
            .iter()
            .map(|p| {
                let report = self.state().patrol.reports.get(p.id());
                let summary = report.map(|r| if r.items == 0 { t("home.patrolFine") } else { p.summary(r) });
                PatrolView {
                    id: p.id().into(),
                    title: p.title(),
                    body: p.body(),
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
