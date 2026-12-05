use std::collections::BTreeMap;

use duolo_core::UserError;
use serde::Serialize;

/// A command's error. One the user can act on carries its code and parameters, which the UI words in the
/// current language; any other has the code `internal`, and the UI shows a generic message with the English details.
#[derive(Debug, Serialize)]
pub struct Error {
    code: &'static str,
    params: BTreeMap<&'static str, String>,
    message: String,
}

pub type Res<T> = Result<T, Error>;

impl Error {
    pub fn internal(message: String) -> Self {
        Self { code: "internal", params: BTreeMap::new(), message }
    }
}

impl From<UserError> for Error {
    fn from(err: UserError) -> Self {
        Self { code: err.code(), params: err.params(), message: err.to_string() }
    }
}

impl From<anyhow::Error> for Error {
    fn from(err: anyhow::Error) -> Self {
        if let Some(duolo_plugin_host::PluginMessage(message)) = err.downcast_ref() {
            // A plugin's own words, already in the user's language: the UI shows them as they are.
            return Self { code: "plain", params: BTreeMap::new(), message: message.clone() };
        }
        match err.chain().find_map(|e| e.downcast_ref::<UserError>()) {
            Some(user) => Self { message: format!("{err:#}"), ..user.clone().into() },
            None => Self::internal(format!("{err:#}")),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::internal(err.to_string())
    }
}
