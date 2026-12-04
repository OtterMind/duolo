//! What is wrong with a plugin. Each problem has a code whose text lives in `locales/*.json` under
//! `pluginCheck.*`, so `duolo plugin check`, the plugins page and the host all say the same thing in the
//! user's language. Details that come from a parser (TOML syntax, a `when` expression) stay in English.

use duolo_core::tf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The plugin is not loaded.
    Error,
    /// The plugin loads, but something is off (a missing translation, a color replaced for contrast).
    Warning,
}

macro_rules! codes {
    ($($variant:ident => $key:literal),* $(,)?) => {
        /// The kinds of problem. The text of each is `locales/<lang>.json` → its key.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Code {
            $($variant),*
        }

        impl Code {
            pub const ALL: &'static [Code] = &[$(Code::$variant),*];

            pub fn key(self) -> &'static str {
                match self {
                    $(Code::$variant => $key),*
                }
            }
        }
    };
}

codes! {
    Unreadable => "pluginCheck.unreadable",
    Syntax => "pluginCheck.syntax",
    Schema => "pluginCheck.schema",
    IdFormat => "pluginCheck.idFormat",
    IdReserved => "pluginCheck.idReserved",
    IdFolder => "pluginCheck.idFolder",
    Version => "pluginCheck.version",
    Engines => "pluginCheck.engines",
    EnginesNewer => "pluginCheck.enginesNewer",
    Execution => "pluginCheck.execution",
    MainMissing => "pluginCheck.mainMissing",
    MainUnused => "pluginCheck.mainUnused",
    CapabilityData => "pluginCheck.capabilityData",
    CapabilityMissing => "pluginCheck.capabilityMissing",
    Reserved => "pluginCheck.reserved",
    Duplicate => "pluginCheck.duplicate",
    Asset => "pluginCheck.asset",
    AssetType => "pluginCheck.assetType",
    AssetSize => "pluginCheck.assetSize",
    Color => "pluginCheck.color",
    ColorUnknown => "pluginCheck.colorUnknown",
    ColorRequired => "pluginCheck.colorRequired",
    Contrast => "pluginCheck.contrast",
    When => "pluginCheck.when",
    Action => "pluginCheck.action",
    Icon => "pluginCheck.icon",
    Group => "pluginCheck.group",
    Hook => "pluginCheck.hook",
    Cron => "pluginCheck.cron",
    Activation => "pluginCheck.activation",
    Text => "pluginCheck.text",
    LocaleMissing => "pluginCheck.localeMissing",
    LocaleKeys => "pluginCheck.localeKeys",
    Value => "pluginCheck.value",
    Shortcut => "pluginCheck.shortcut",
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub severity: Severity,
    pub code: Code,
    /// Values for the placeholders in the text, e.g. `("id", "acme.x")`.
    pub params: Vec<(&'static str, String)>,
}

impl Problem {
    pub fn error(code: Code, params: &[(&'static str, &dyn ToString)]) -> Self {
        Self::new(Severity::Error, code, params)
    }

    pub fn warning(code: Code, params: &[(&'static str, &dyn ToString)]) -> Self {
        Self::new(Severity::Warning, code, params)
    }

    fn new(severity: Severity, code: Code, params: &[(&'static str, &dyn ToString)]) -> Self {
        Self { severity, code, params: params.iter().map(|(k, v)| (*k, v.to_string())).collect() }
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// The text in the current language.
    pub fn message(&self) -> String {
        let vars: Vec<(&str, &dyn std::fmt::Display)> =
            self.params.iter().map(|(k, v)| (*k, v as &dyn std::fmt::Display)).collect();
        tf(self.code.key(), &vars)
    }

    /// The value of one placeholder (for tests and the plugins page).
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_english_text_with_its_placeholders() {
        duolo_core::i18n::set_locale("en");
        for code in Code::ALL {
            let text = duolo_core::t(code.key());
            assert_ne!(text, code.key(), "locales/en.json has no {}", code.key());
        }
        let problem = Problem::error(Code::IdFolder, &[("id", &"acme.x"), ("folder", &"x")]);
        assert_eq!(problem.message().matches("acme.x").count(), 1, "{}", problem.message());
        assert!(!problem.message().contains('{'), "{}", problem.message());
    }
}
