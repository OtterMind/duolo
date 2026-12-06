//! Requests awaiting explicit plugin consent. The window reads the front without consuming it.
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub fingerprint: Option<String>,
}

#[derive(Debug, Default)]
pub struct Confirmations(Mutex<VecDeque<Request>>);

impl Confirmations {
    pub fn request(&self, id: String, fingerprint: Option<String>) {
        let mut queue = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(previous) = queue.iter_mut().find(|r| r.id == id) {
            previous.fingerprint = fingerprint;
        } else {
            queue.push_back(Request { id, fingerprint });
        }
    }

    /// A settings switch the user just clicked takes precedence over unattended installations.
    pub fn request_front(&self, id: String, fingerprint: Option<String>) {
        let mut queue = self.0.lock().unwrap_or_else(|p| p.into_inner());
        queue.retain(|r| r.id != id);
        queue.push_front(Request { id, fingerprint });
    }

    /// A second update while the window is hidden must show the newest permissions.
    pub fn refresh_pending(&self, id: &str, fingerprint: &Option<String>) {
        if let Some(request) = self.0.lock().unwrap_or_else(|p| p.into_inner()).iter_mut().find(|r| r.id == id) {
            request.fingerprint.clone_from(fingerprint);
        }
    }

    pub fn front(&self) -> Option<Request> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).front().cloned()
    }

    pub fn finish(&self, request: &Request) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).retain(|r| r != request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_a_switch_promotes_and_deduplicates_only_that_plugin() {
        let pending = Confirmations::default();
        for id in ["install-a", "install-b", "install-c"] {
            pending.request(id.into(), None);
        }
        pending.request_front("install-b".into(), Some("current".into()));
        pending.request_front("manual".into(), None);
        for (id, fingerprint) in
            [("manual", None), ("install-b", Some("current")), ("install-a", None), ("install-c", None)]
        {
            let request = pending.front().unwrap();
            assert_eq!((request.id.as_str(), request.fingerprint.as_deref()), (id, fingerprint));
            pending.finish(&request);
        }
        assert!(pending.front().is_none());
    }

    #[test]
    fn reopening_keeps_the_order_and_an_old_dialog_cannot_dismiss_new_permissions() {
        let pending = Confirmations::default();
        pending.request("first".into(), Some("original".into()));
        let original = pending.front().unwrap();
        pending.request("second".into(), None);
        pending.request("first".into(), Some("intermediate".into()));
        pending.refresh_pending("unrequested", &None);
        pending.refresh_pending("first", &Some("updated".into()));
        pending.finish(&original);
        let updated = pending.front().unwrap();
        assert_eq!(updated.fingerprint.as_deref(), Some("updated"));
        assert_eq!(pending.front(), Some(updated.clone()));
        pending.finish(&updated);
        let second = pending.front().unwrap();
        assert_eq!(second.id, "second");
        pending.finish(&second);
        assert!(pending.front().is_none());
    }
}
