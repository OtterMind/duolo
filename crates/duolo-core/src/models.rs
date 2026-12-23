//! The models an agent offers, as it lists them (docs/design/task-models.md).

use serde::{Deserialize, Serialize};

/// One model an agent offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    /// What the agent takes to pick it.
    pub id: String,
    /// The agent's name for it; empty when it gives none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The one the agent uses when none is chosen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    /// A known id that the agent omits from its interactive picker.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Reasoning levels in the order advertised by this model. An empty list offers no selector.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    /// The agent's Fast service tier, absent when the model has no speed selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_tier: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default_fast: bool,
}

impl ModelInfo {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), ..Self::default() }
    }
}
