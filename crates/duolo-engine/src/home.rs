//! Duolo Bot's home: what needs you now, what it can do, shortcuts, whether to turn on patrols (docs/dispatch-bot.md).
//!
//! The content is built and translated here, and desktop and phones show it as is instead of each keeping a copy; plugins will add to it.
//! Opening the home costs no tokens: picking an entry only fills the input (or sends it to the bot).

use duolo_core::{t, tf, Settings};
use serde::Serialize;

use crate::engine::Engine;

/// The home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Home {
    /// Capabilities by group.
    pub groups: Vec<HomeGroup>,
    /// Shortcuts (capability ids).
    pub quick: Vec<String>,
    /// Each patrol: whether it's on, what it found last.
    pub patrols: Vec<PatrolView>,
    /// Whether to turn on patrols hasn't been asked yet (the home asks once).
    pub ask_patrols: bool,
    /// Last patrol time, Unix seconds.
    pub patrolled_at: Option<u64>,
    /// Wake-ups the bot set for itself, which the user may cancel.
    pub wakes: Vec<WakeView>,
}

/// A wake-up the bot set (`duolo wake add`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeView {
    pub id: u64,
    pub message: String,
    /// When it fires, in a few words.
    pub when: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeGroup {
    pub id: String,
    pub title: String,
    pub entries: Vec<HomeEntry>,
}

/// A capability: picking it fills the input with `say` (sends it to the bot when `send`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeEntry {
    pub id: String,
    /// A name from the shared icon set (`duolo_plugin_api::manifest::ICONS`).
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
    /// What it found last time, in a sentence; None if it never ran.
    pub summary: Option<String>,
    /// How many things it found to handle last time.
    pub items: u32,
}

/// A built-in capability; all text is locale keys.
struct Entry {
    group: &'static str,
    id: &'static str,
    /// A name from the shared icon set.
    icon: &'static str,
    title: &'static str,
    body: &'static str,
    say: &'static str,
    /// Picking it sends straight to the bot; otherwise it fills the input for you to continue.
    send: bool,
}

const ENTRIES: [Entry; 10] = [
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
        group: "work",
        id: "memory",
        icon: "book-open",
        title: "home.memory",
        body: "home.memoryBody",
        say: "home.memorySay",
        send: true,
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

/// Group ids and their title keys, in display order.
const GROUPS: [(&str, &str); 4] = [
    ("work", "home.group.work"),
    ("schedule", "home.group.schedule"),
    ("tidy", "home.group.tidy"),
    ("plugins", "home.group.plugins"),
];

const QUICK: [&str; 5] = ["makePlugin", "clean", "progress", "automation", "findPlugin"];

impl Engine {
    /// The bot's home.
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
            .collect::<Vec<_>>();
        // Actions that offer themselves (plugins' bot tools) get a group of their own.
        let offered: Vec<HomeEntry> = self
            .actions()
            .iter()
            .filter_map(|a| {
                let card = a.card()?;
                let say = tf("home.toolSay", &[("tool", &card.title)]);
                Some(HomeEntry {
                    id: a.kind().into(),
                    icon: card.icon,
                    title: card.title,
                    body: card.body,
                    say,
                    send: false,
                })
            })
            .collect();
        let mut groups = groups;
        if !offered.is_empty() {
            groups.push(HomeGroup { id: "tools".into(), title: t("home.group.tools"), entries: offered });
        }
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
            wakes: self
                .state()
                .bot_wakes
                .iter()
                .map(|w| WakeView {
                    id: w.id,
                    message: w.message.clone(),
                    when: crate::wake::describe_when(self.state(), w),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::actions::{Action, Card, Described};
    use crate::engine::tests::engine_with_repo;
    use crate::engine::Engine;
    use duolo_core::{Risk, State};
    use serde_json::Value;

    /// An action from a source, like a plugin's bot tool.
    struct Offered(&'static str);

    impl Action for Offered {
        fn kind(&self) -> &str {
            self.0
        }
        fn risk(&self) -> Risk {
            Risk::Read
        }
        fn guide(&self) -> &str {
            "say hi"
        }
        fn check(&self, _: &Engine, _: &Value) -> anyhow::Result<()> {
            Ok(())
        }
        fn describe(&self, _: &State, _: &Value) -> Described {
            Described::default()
        }
        fn run(&self, _: &Mutex<Engine>, _: &Value) -> anyhow::Result<String> {
            Ok("hi".into())
        }
        fn card(&self) -> Option<Card> {
            Some(Card { icon: "zap".into(), title: "Greet".into(), body: "Says hi".into() })
        }
    }

    #[test]
    fn action_sources_add_actions_and_home_cards_but_never_replace_built_ins() {
        duolo_core::i18n::set_locale("en");
        let (_dir, mut engine, _) = engine_with_repo();
        engine.add_action_source(Arc::new(|| {
            vec![Arc::new(Offered("acme.greet.hi")) as Arc<dyn Action>, Arc::new(Offered("worktree.clean"))]
        }));
        let kinds: Vec<String> = engine.actions().iter().map(|a| a.kind().to_string()).collect();
        assert_eq!(kinds.iter().filter(|k| k.as_str() == "worktree.clean").count(), 1);
        assert!(engine.action("worktree.clean").unwrap().card().is_none(), "the built-in one wins");
        assert!(kinds.contains(&"acme.greet.hi".to_string()));
        let home = engine.bot_home();
        let tools = home.groups.iter().find(|g| g.id == "tools").unwrap();
        assert_eq!(tools.entries.len(), 1);
        assert_eq!((tools.entries[0].id.as_str(), tools.entries[0].say.as_str()), ("acme.greet.hi", "Use Greet: "));
    }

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
