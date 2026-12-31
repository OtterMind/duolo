use std::borrow::Cow;
use std::collections::BTreeMap;

use duolo_core::UserError;
use serde::{Deserialize, Serialize};

/// A command's error. One the user can act on carries its code and parameters, which the UI words in the
/// current language; any other has the code `internal`, and the UI shows a generic message with the English details.
/// A remote host sends it as it is (see `rpc`), so it reads back the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Error {
    code: Cow<'static, str>,
    params: BTreeMap<Cow<'static, str>, String>,
    message: String,
    /// For `internal`, the kind of error it came from (`duolo_core::errors::cause`), for the record of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
}

pub type Res<T> = Result<T, Error>;

impl Error {
    pub fn internal(message: String) -> Self {
        Self { code: "internal".into(), params: BTreeMap::new(), message, cause: None }
    }

    /// A request a host didn't answer in time (`client::Remote::call_timeout`); `Hosts` names the host.
    pub(crate) fn timed_out(message: String) -> Self {
        Self { code: TIMED_OUT.into(), params: BTreeMap::new(), message, cause: None }
    }

    /// The same, naming the host: one that reports an error of its own doesn't know what the desktop calls it.
    pub fn on_host(mut self, host: &str) -> Self {
        if let Some(name) = self.params.get_mut("host") {
            *name = host.to_string();
        }
        self
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    /// In the user's language, for a terminal; the UI words it from the code itself.
    pub fn localized(&self) -> String {
        let key = format!("error.{}", self.code);
        let params: Vec<(&str, &dyn std::fmt::Display)> =
            self.params.iter().map(|(name, value)| (name.as_ref(), value as _)).collect();
        match duolo_core::tf(&key, &params) {
            // No words for it: `internal`, or a code only the UI knows.
            text if text == key || self.code == "internal" => {
                duolo_core::tf("error.internal", &[("message", &self.message)])
            }
            text => text,
        }
    }
}

/// The code of [`Error::timed_out`].
pub(crate) const TIMED_OUT: &str = "timedOut";

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<UserError> for Error {
    fn from(err: UserError) -> Self {
        let params = err.params().into_iter().map(|(k, v)| (Cow::Borrowed(k), v)).collect();
        Self { code: err.code().into(), params, message: err.to_string(), cause: None }
    }
}

impl From<anyhow::Error> for Error {
    fn from(err: anyhow::Error) -> Self {
        if let Some(duolo_plugin_host::PluginMessage(message)) = err.downcast_ref() {
            // A plugin's own words, already in the user's language: the UI shows them as they are.
            return Self { code: "plain".into(), params: BTreeMap::new(), message: message.clone(), cause: None };
        }
        if let Some(remote) = err.downcast_ref::<Error>() {
            // A remote host's error, passed on unchanged.
            return remote.clone();
        }
        if let Some(user) = err.chain().find_map(|e| e.downcast_ref::<UserError>()) {
            return Self { message: format!("{err:#}"), cause: duolo_core::errors::cause(&err), ..user.clone().into() };
        }
        if let Some(user) =
            err.chain().find_map(|e| e.downcast_ref::<duolo_lan::LanError>()).and_then(crate::lan::lan_user_error)
        {
            return Self { message: format!("{err:#}"), cause: duolo_core::errors::cause(&err), ..user.into() };
        }
        Self { cause: duolo_core::errors::cause(&err), ..Self::internal(format!("{err:#}")) }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        anyhow::Error::from(err).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_what_it_sends() {
        let err: Error = UserError::ProjectNotFound.into();
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(serde_json::from_value::<Error>(json.clone()).unwrap(), err);
        assert_eq!(json["code"], err.code());
        // Passed through anyhow unchanged.
        assert_eq!(Error::from(anyhow::Error::new(err.clone())), err);
    }
}
