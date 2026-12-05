//! Plugins' `bot_tools`: what Duolo Bot can do with an active plugin (docs/dispatch-bot.md). The layers above
//! the engine turn each into an action of kind `<plugin id>.<name>`; running one is `botTool/run`
//! ([`crate::Host::run_bot_tool`]).

use duolo_core::Risk;
use duolo_plugin_api::Execution;

use crate::registry::Registry;

/// One tool, with its texts in the current language and the risk the approval settings use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotTool {
    pub plugin: String,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    /// For the bot, in English.
    pub guide: String,
    pub risk: Risk,
}

impl BotTool {
    /// The action kind: `<plugin id>.<name>`.
    pub fn kind(&self) -> String {
        format!("{}.{}", self.plugin, self.name)
    }
}

/// The tools of the plugins that are on and run a program.
pub fn list(registry: &Registry) -> Vec<BotTool> {
    registry
        .active()
        .filter(|p| p.dir.is_some() && p.execution() == Some(Execution::Program))
        .flat_map(|plugin| {
            let manifest = plugin.manifest.as_ref().expect("active plugins have a manifest");
            let granted = registry.granted(plugin);
            manifest.contributes.bot_tools.iter().map(move |tool| BotTool {
                plugin: plugin.id(),
                name: tool.name.clone(),
                title: plugin.text(&tool.title),
                description: tool.description.as_deref().map(|d| plugin.text(d)),
                icon: tool.icon.clone(),
                guide: tool.guide.clone(),
                risk: tool.risk_with(&granted),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::test_builtins;
    use duolo_core::Paths;

    #[test]
    fn active_plugins_offer_their_tools_with_the_risk_raised_by_what_they_may_do() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path());
        let dir = paths.plugins().join("acme.chat");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.mjs"), "").unwrap();
        let manifest =
            "schema = 1\nid = \"acme.chat\"\nname = \"Chat\"\nversion = \"1.0.0\"\nexecution = \"program\"\n\
            capabilities = [\"net:chat.example.com\"]\n[main]\ncommand = \"node\"\nargs = [\"main.mjs\"]\n\
            [[contributes.bot_tools]]\nname = \"post\"\ntitle = \"Post to the team\"\nguide = \"Posts. Params: {}\"\n\
            risk = \"read\"\n";
        std::fs::write(dir.join(duolo_plugin_api::MANIFEST_FILE), manifest).unwrap();
        let registry = Registry::load(&paths, &test_builtins());
        assert!(list(&registry).is_empty(), "off until the user agrees");
        let plugin = registry.get("acme.chat").unwrap();
        crate::state::agree(&paths.plugin_state_file(), plugin.manifest.as_ref().unwrap()).unwrap();
        let tools = list(&Registry::load(&paths, &test_builtins()));
        assert_eq!(tools.len(), 1);
        assert_eq!((tools[0].kind(), tools[0].risk), ("acme.chat.post".to_string(), Risk::External));
    }
}
