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
}

pub type Res<T> = Result<T, Error>;

impl Error {
    pub fn internal(message: String) -> Self {
        Self { code: "internal".into(), params: BTreeMap::new(), message }
    }

    /// A request a host didn't answer in time (`client::Remote::call_timeout`); `Hosts` names the host.
    pub(crate) fn timed_out(message: String) -> Self {
        Self { code: TIMED_OUT.into(), params: BTreeMap::new(), message }
    }

    /// Authentication failed or a request arrived before the connection completed its `hello` handshake.
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self { code: UNAUTHORIZED.into(), params: BTreeMap::new(), message: message.into() }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    /// Formats a non-internal error in the current locale (`error.<code>`), or returns `None` for `internal` errors.
    pub fn localized(&self) -> Option<String> {
        if self.code == "internal" {
            return None;
        }
        if self.code == "plain" {
            return Some(self.message.clone());
        }
        let pairs: Vec<(&str, &dyn std::fmt::Display)> =
            self.params.iter().map(|(k, v)| (k.as_ref(), v as &dyn std::fmt::Display)).collect();
        Some(duolo_core::tf(&format!("error.{}", self.code), &pairs))
    }
}

/// The code of [`Error::timed_out`].
pub(crate) const TIMED_OUT: &str = "timedOut";

/// The code of [`Error::unauthorized`].
pub const UNAUTHORIZED: &str = "unauthorized";

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<UserError> for Error {
    fn from(err: UserError) -> Self {
        let params = err.params().into_iter().map(|(k, v)| (Cow::Borrowed(k), v)).collect();
        Self { code: err.code().into(), params, message: err.to_string() }
    }
}

impl From<anyhow::Error> for Error {
    fn from(err: anyhow::Error) -> Self {
        if let Some(duolo_plugin_host::PluginMessage(message)) = err.downcast_ref() {
            // A plugin's own words, already in the user's language: the UI shows them as they are.
            return Self { code: "plain".into(), params: BTreeMap::new(), message: message.clone() };
        }
        if let Some(remote) = err.downcast_ref::<Error>() {
            // A remote host's error, passed on unchanged.
            return remote.clone();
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
