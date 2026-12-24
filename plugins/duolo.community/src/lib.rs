//! ReadmeX's community in Duolo (docs/readmex-community.md): a built-in plugin. Its window
//! (`app/src/plugins/community/`) is docked at the right of the main window and shows one community's group chat
//! and ReadmeX's AI headlines; this side talks to ReadmeX ([`readmex`]) and keeps the sign-in: the session cookie
//! in the system's credential store, never shown to the window. Every command is a job: it waits on the network.
//!
//! Signing in is with a code ReadmeX mails, or in the browser with GitHub or Google ([`browser`]): ReadmeX hands
//! the session back to this computer only.

pub const PLUGIN_ID: &str = "duolo.community";

mod browser;
mod readmex;

use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine;
use duolo_plugin_api::protocol::{
    method, CommandRunParams, ErrorCode, InitializeResult, SecretSetParams, SecretValue, StorageKey, StorageSetParams,
    StorageValue,
};
use duolo_plugin_api::{HostApi, HostApiExt, Job, NativeEntry, NativePlugin, PluginError};
use readmex::{Failure, Jar, Method};
use serde_json::{json, Value};

const COMMANDS: &[&str] = &[
    "status",
    "sendCode",
    "signInWithCode",
    "providers",
    "browserSignIn",
    "browserState",
    "cancelSignIn",
    "signOut",
    "setCommunity",
    "room",
    "join",
    "messages",
    "send",
    "delete",
    "read",
    "attachment",
    "headlines",
];
/// The community whose group the window shows until the user picks another.
const DEFAULT_COMMUNITY: &str = "duolo";
const SESSION_KEY: &str = "session";
const COMMUNITY_KEY: &str = "community";
/// The email last sent a code, filled in next time.
const EMAIL_KEY: &str = "email";
/// ReadmeX's chat messages are at most this long.
const MAX_BODY_CHARS: usize = 4000;
/// How many of ReadmeX's top stories the headlines show.
const HEADLINES: usize = 20;
/// A picture goes to the window in parts of this many bytes: an answer is at most the host's `MAX_MESSAGE_BYTES`, and
/// base64 makes it a third larger. A multiple of 3, so the parts' base64 put together is the whole picture's.
const PICTURE_PART: usize = 3 * 160 * 1024;

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry {
        id: PLUGIN_ID.into(),
        manifest: None,
        make: Arc::new(|| Box::new(Community::default())),
        own_process: false,
    }
}

#[derive(Default)]
struct Community {
    shared: Arc<Shared>,
}

/// What the jobs share: the host, the session, and the last picture downloaded.
#[derive(Default)]
struct Shared {
    host: OnceLock<Arc<dyn HostApi>>,
    session: Mutex<Session>,
    /// The session's generation, the picture's id, and `(mime, bytes)`: the window asks for a picture part by part.
    picture: Mutex<Option<(u64, String, Picture)>>,
    /// The sign-in in the browser.
    browser: Mutex<browser::Flow>,
}

/// A picture's mime type and bytes.
type Picture = Arc<(String, Vec<u8>)>;

/// The session as read from the credential store (`jar` is `None` until read). `generation` changes when a session
/// begins or ends (the user signs in or out, ReadmeX ends it): an answer to a request made before that doesn't
/// touch the session after it.
#[derive(Default)]
struct Session {
    generation: u64,
    jar: Option<Jar>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared").finish_non_exhaustive()
    }
}

impl NativePlugin for Community {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        let _ = self.shared.host.set(host);
        Ok(InitializeResult {
            commands: COMMANDS.iter().map(|c| c.to_string()).collect(),
            hooks: vec![],
            events: vec![],
        })
    }

    fn command_job(&mut self, params: &CommandRunParams) -> Option<Job> {
        let shared = self.shared.clone();
        let command = params.command.clone();
        let args = params.args.first().cloned().unwrap_or_else(|| "{}".into());
        Some(Box::new(move || {
            let args: Value = serde_json::from_str(&args).map_err(|e| invalid(e.to_string()))?;
            Shared::run(&shared, &command, &args)
        }))
    }
}

fn invalid(detail: impl Into<String>) -> PluginError {
    PluginError::new(ErrorCode::InvalidParams, detail)
}

fn failed(failure: Failure) -> PluginError {
    PluginError::new(ErrorCode::CommandFailed, failure.message())
}

impl Shared {
    fn host(&self) -> Result<&Arc<dyn HostApi>, PluginError> {
        self.host.get().ok_or_else(|| PluginError::new(ErrorCode::Busy, "not started"))
    }

    fn run(self: &Arc<Self>, command: &str, args: &Value) -> Result<Value, PluginError> {
        let text = |name: &str| args.get(name).and_then(Value::as_str).unwrap_or_default().trim().to_string();
        let seq = |name: &str| args.get(name).and_then(Value::as_u64);
        match command {
            "status" => self.status(),
            "sendCode" => self.send_code(&text("email")),
            "signInWithCode" => self.sign_in_with_code(&text("email"), &text("code")),
            "providers" => {
                // What ReadmeX has set up: a provider it hasn't can't sign anyone in.
                let config = self.call(Method::Get, "/api/auth/native/config", None)?;
                Ok(browser::providers(&config))
            }
            "browserSignIn" => browser::start(self, &text("provider")),
            "browserState" => Ok(self.browser.lock().unwrap_or_else(|p| p.into_inner()).state()),
            // What the sign-in's state was: `done`, it had signed in already.
            "cancelSignIn" => Ok(self.browser.lock().unwrap_or_else(|p| p.into_inner()).cancel_only(seq("flow"))),
            "signOut" => self.sign_out(),
            "setCommunity" => self.set_community(&text("community")),
            "room" => self.room(),
            "join" => {
                // The community the window shows: one saved since isn't joined in its place.
                let slug = text("community").to_ascii_lowercase();
                if !valid_slug(&slug) {
                    return Err(invalid(format!("{slug:?} is not a community")));
                }
                self.call(
                    Method::Post,
                    &format!("/api/communities/{slug}/membership"),
                    Some(&json!({ "active": true })),
                )?;
                Ok(Value::Null)
            }
            "messages" => {
                let room = uuid(&text("room"))?;
                let query = match (seq("after"), seq("before")) {
                    (Some(after), _) => format!("?after={after}"),
                    (None, Some(before)) => format!("?before={before}"),
                    (None, None) => String::new(),
                };
                let page = self.call(Method::Get, &format!("/api/chat/rooms/{room}/messages{query}"), None)?;
                Ok(messages(&page, seq("after")))
            }
            "send" => {
                let room = uuid(&text("room"))?;
                let body = text("body");
                if body.is_empty() || body.chars().count() > MAX_BODY_CHARS {
                    return Err(invalid("the message is empty or too long"));
                }
                let mut message =
                    json!({ "body": body, "clientId": uuid(&text("clientId"))?, "lang": readmex::lang() });
                if let Some(reply) = args.get("replyTo").and_then(Value::as_str) {
                    message["replyTo"] = json!(uuid(reply)?);
                }
                let sent = self.call(Method::Post, &format!("/api/chat/rooms/{room}/messages"), Some(&message))?;
                Ok(json!({ "id": sent.get("id"), "seq": sent.get("seq") }))
            }
            "delete" => {
                let id = uuid(&text("id"))?;
                self.call(Method::Post, &format!("/api/chat/messages/{id}"), Some(&json!({ "action": "delete" })))?;
                Ok(Value::Null)
            }
            "read" => {
                let room = uuid(&text("room"))?;
                let seq = seq("seq").ok_or_else(|| invalid("no seq"))?;
                // Only for someone signed in; reading as a guest marks nothing.
                if self.jar()?.1.is_empty() {
                    return Ok(Value::Null);
                }
                self.call(Method::Post, &format!("/api/chat/rooms/{room}/read"), Some(&json!({ "seq": seq })))?;
                Ok(Value::Null)
            }
            "attachment" => {
                let id = uuid(&text("id"))?;
                let part = seq("part").unwrap_or(0) as usize;
                let picture = self.picture(&id)?;
                let (mime, bytes) = picture.as_ref();
                let parts = bytes.len().div_ceil(PICTURE_PART).max(1);
                if part >= parts {
                    return Err(invalid(format!("no part {part}")));
                }
                let end = bytes.len().min((part + 1) * PICTURE_PART);
                let data = base64::engine::general_purpose::STANDARD.encode(&bytes[part * PICTURE_PART..end]);
                Ok(json!({ "mime": mime, "parts": parts, "data": data }))
            }
            "headlines" => {
                // ReadmeX's hot list, as its phone apps show it: its first page is the top twenty, in the order of
                // the home page's headlines.
                let page = self.call(Method::Get, "/api/news?sort=popular", None)?;
                Ok(headlines(&page))
            }
            other => Err(PluginError::new(ErrorCode::UnknownMethod, other)),
        }
    }

    /// `{ user, community, origin, email }`: who is signed in (`null` for no one), the community shown, ReadmeX's
    /// site, and the email last sent a code (`null` for none).
    fn status(&self) -> Result<Value, PluginError> {
        let user = if self.jar()?.1.is_empty() { Value::Null } else { self.user()? };
        self.status_of(user)
    }

    /// The status with `user` signed in (`null` for no one).
    fn status_of(&self, user: Value) -> Result<Value, PluginError> {
        let community = self.community()?;
        let email: StorageValue = self.host()?.call_as(method::STORAGE_GET, StorageKey { key: EMAIL_KEY.into() })?;
        let email = email.value.as_str().filter(|e| valid_email(e)).map(str::to_string);
        Ok(json!({ "user": user, "community": community, "origin": readmex::ORIGIN, "email": email }))
    }

    /// The signed-in user as the window shows them; `null`, and the session forgotten, when ReadmeX doesn't know
    /// the session any more.
    fn user(&self) -> Result<Value, PluginError> {
        let (generation, _) = self.jar()?;
        let boot = match self.call(Method::Get, "/api/mobile/v1/bootstrap", None) {
            Ok(boot) => boot,
            // The session ended ([`Shared::call`] forgot it): signed out now.
            Err(_) if self.jar()?.1.is_empty() => return Ok(Value::Null),
            Err(err) => return Err(err),
        };
        let user = signed_in(&boot).map_err(failed)?;
        if user.is_null() {
            // Only the session it was asked with: someone may have signed in since.
            self.store(Some(generation), Jar::default())?;
        }
        Ok(user)
    }

    /// ReadmeX mails a sign-in code to `email`, when it has an account with it (it answers the same either way).
    /// The email is kept to fill in next time.
    fn send_code(&self, email: &str) -> Result<Value, PluginError> {
        if !valid_email(email) {
            return Err(PluginError::new(ErrorCode::CommandFailed, duolo_core::t("community.error.badEmail")));
        }
        let params = StorageSetParams { key: EMAIL_KEY.into(), value: json!(email) };
        self.host()?.call_as::<Value>(method::STORAGE_SET, params)?;
        let body = json!({ "action": "sendSignInCode", "email": email });
        readmex::request(Method::Post, "/api/auth/native/email", Some(&body), &Jar::default()).map_err(failed)?;
        Ok(Value::Null)
    }

    fn sign_in_with_code(&self, email: &str, code: &str) -> Result<Value, PluginError> {
        if !valid_email(email) || code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid("no email or code"));
        }
        // A sign-in of its own: one begun before it that answers later doesn't replace it.
        let generation = self.store(None, Jar::default())?;
        let body = json!({ "action": "signInWithCode", "email": email, "otp": code });
        let answer =
            readmex::request(Method::Post, "/api/auth/native/email", Some(&body), &Jar::default()).map_err(failed)?;
        match self.begin(generation, &answer.set_cookies, || true)? {
            Some(status) => {
                // Signed in: a sign-in still waiting in the browser isn't wanted.
                self.browser.lock().unwrap_or_else(|p| p.into_inner()).cancel();
                Ok(status)
            }
            // Someone signed in or out since: that stays, and is what the window shows.
            None => self.status(),
        }
    }

    /// Signs in with the session ReadmeX set, for the sign-in begun as generation `seen` ([`Shared::store`] with
    /// `None`). Who it is is read first, with that session; it is kept only then, and only if no other sign-in or
    /// sign-out came since and `wanted()`, asked while keeping it: a cancel lands before or after, never between.
    /// Returns the status, or `None` when the session wasn't kept.
    fn begin(
        &self,
        seen: u64,
        set_cookies: &[String],
        wanted: impl FnOnce() -> bool,
    ) -> Result<Option<Value>, PluginError> {
        let mut jar = Jar::default();
        for cookie in set_cookies {
            jar.set(cookie);
        }
        if jar.is_empty() {
            return Err(failed(Failure::Unexpected));
        }
        let boot = readmex::request(Method::Get, "/api/mobile/v1/bootstrap", None, &jar).map_err(failed)?;
        for cookie in &boot.set_cookies {
            jar.set(cookie);
        }
        let user = signed_in(&boot.json).map_err(failed)?;
        if user.is_null() || jar.is_empty() {
            return Err(failed(Failure::SignedOut));
        }
        if !self.commit(seen, jar, wanted)? {
            return Ok(None);
        }
        self.status_of(user).map(Some)
    }

    /// Keeps `jar` as a new session if it is still generation `seen` and `wanted()` (see [`Shared::begin`]).
    /// Returns whether it was kept.
    fn commit(&self, seen: u64, jar: Jar, wanted: impl FnOnce() -> bool) -> Result<bool, PluginError> {
        let mut session = self.session.lock().unwrap_or_else(|p| p.into_inner());
        if session.generation != seen || !wanted() {
            return Ok(false);
        }
        self.keep(&mut session, jar, true)?;
        Ok(true)
    }

    fn sign_out(&self) -> Result<Value, PluginError> {
        self.browser.lock().unwrap_or_else(|p| p.into_inner()).cancel();
        if !self.jar()?.1.is_empty() {
            // Ended on ReadmeX too, when it can be reached; forgotten here either way.
            let _ = self.call(Method::Post, "/api/auth/sign-out", Some(&json!({})));
        }
        self.store(None, Jar::default())?;
        self.status()
    }

    fn set_community(&self, slug: &str) -> Result<Value, PluginError> {
        let slug = slug.to_ascii_lowercase();
        if !valid_slug(&slug) {
            return Err(PluginError::new(ErrorCode::CommandFailed, duolo_core::t("community.error.badName")));
        }
        let params = StorageSetParams { key: COMMUNITY_KEY.into(), value: json!(slug) };
        self.host()?.call_as::<Value>(method::STORAGE_SET, params)?;
        self.status()
    }

    /// The community shown: the user's choice, or Duolo's own.
    fn community(&self) -> Result<String, PluginError> {
        let saved: StorageValue =
            self.host()?.call_as(method::STORAGE_GET, StorageKey { key: COMMUNITY_KEY.into() })?;
        Ok(saved.value.as_str().filter(|s| valid_slug(s)).unwrap_or(DEFAULT_COMMUNITY).to_string())
    }

    /// The community's group: `{ room: {id, title}, community: {slug, name, iconUrl, members, joined} }`.
    fn room(&self) -> Result<Value, PluginError> {
        let slug = self.community()?;
        // Its page is "not found" for a community that isn't there, or isn't public.
        let detail = match self.fetch(Method::Get, &format!("/api/mobile/v1/communities/{slug}"), None) {
            Err(Failure::Refused { status: 404, .. }) => return Err(failed(Failure::NoCommunity)),
            other => other.map_err(failed)?,
        };
        let community = detail.get("community").cloned().unwrap_or_default();
        let opened = self.call(Method::Post, "/api/chat/rooms", Some(&json!({ "kind": "community", "ref": slug })))?;
        let room = opened.get("room").cloned().unwrap_or_default();
        if room.get("id").and_then(Value::as_str).is_none() {
            return Err(failed(Failure::Unexpected));
        }
        Ok(json!({
            "room": { "id": room.get("id"), "title": room.get("title") },
            "community": {
                "slug": slug,
                "name": community.get("name"),
                "iconUrl": community.get("iconUrl"),
                "members": community.get("members"),
                "joined": community.get("joined").and_then(Value::as_bool).unwrap_or(false),
            },
        }))
    }

    /// A request with the session, which follows the cookies ReadmeX sets; one ReadmeX no longer knows is
    /// forgotten.
    fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value, PluginError> {
        self.fetch(method, path, body).map_err(failed)
    }

    fn fetch(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value, Failure> {
        let (generation, jar) = self.jar().map_err(|e| Failure::Local(e.message))?;
        match readmex::request(method, path, body, &jar) {
            Ok(answer) => {
                if !answer.set_cookies.is_empty() {
                    let mut next = jar.clone();
                    let mut changed = false;
                    for cookie in &answer.set_cookies {
                        changed |= next.set(cookie);
                    }
                    // Only a session refreshed; signed out, nothing new is kept.
                    if changed && !jar.is_empty() {
                        self.store(Some(generation), next).map_err(|e| Failure::Local(e.message))?;
                    }
                }
                Ok(answer.json)
            }
            Err(Failure::SignedOut) if !jar.is_empty() => {
                self.store(Some(generation), Jar::default()).map_err(|e| Failure::Local(e.message))?;
                Err(Failure::SignedOut)
            }
            Err(failure) => Err(failure),
        }
    }

    /// The session's cookies (empty for a guest), with its generation for [`Shared::store`].
    fn jar(&self) -> Result<(u64, Jar), PluginError> {
        let mut session = self.session.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(jar) = session.jar.as_ref() {
            return Ok((session.generation, jar.clone()));
        }
        let saved: SecretValue = self.host()?.call_as(method::SECRETS_GET, StorageKey { key: SESSION_KEY.into() })?;
        let jar = Jar::parse(saved.value.as_deref().unwrap_or_default());
        session.jar = Some(jar.clone());
        Ok((session.generation, jar))
    }

    /// Keeps `jar` as the session (an empty one forgets it), in the credential store too. `seen`: the generation
    /// the change comes from, an answer's; left alone when the session began or ended since. `None`: the user
    /// signs in or out. A session that ends or begins is a new generation. Returns the generation now.
    fn store(&self, seen: Option<u64>, jar: Jar) -> Result<u64, PluginError> {
        // Held while the credential store is written, so changes land in order.
        let mut session = self.session.lock().unwrap_or_else(|p| p.into_inner());
        if seen.is_some_and(|g| g != session.generation) {
            return Ok(session.generation);
        }
        let new = seen.is_none() || jar.is_empty();
        self.keep(&mut session, jar, new)?;
        Ok(session.generation)
    }

    /// Writes `jar` to the credential store and keeps it; `new`: it is a new generation.
    fn keep(&self, session: &mut Session, jar: Jar, new: bool) -> Result<(), PluginError> {
        let key = SESSION_KEY.to_string();
        if jar.is_empty() {
            self.host()?.call_as::<Value>(method::SECRETS_DELETE, StorageKey { key })?;
        } else {
            self.host()?.call_as::<Value>(method::SECRETS_SET, SecretSetParams { key, value: jar.header() })?;
        }
        session.jar = Some(jar);
        if new {
            session.generation += 1;
            // A private picture isn't shown to whoever comes next.
            *self.picture.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        Ok(())
    }

    /// A message's picture, downloaded once for the parts the window asks for one after another.
    fn picture(&self, id: &str) -> Result<Picture, PluginError> {
        let (generation, jar) = self.jar()?;
        // Only the session's own: one downloaded for someone before isn't anyone else's.
        if let Some((seen, last, picture)) = self.picture.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            if *seen == generation && last == id {
                return Ok(picture.clone());
            }
        }
        let picture = Arc::new(readmex::image(&format!("/api/chat/attachments/{id}"), &jar).map_err(failed)?);
        *self.picture.lock().unwrap_or_else(|p| p.into_inner()) = Some((generation, id.to_string(), picture.clone()));
        Ok(picture)
    }
}

/// A community's name on ReadmeX: lowercase letters, digits, `_` and `-`.
fn valid_slug(slug: &str) -> bool {
    (2..=40).contains(&slug.len())
        && slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Who ReadmeX's bootstrap says is signed in, as the window shows them; `null` for no one. Only ReadmeX's own
/// `user: null` says so: an answer without it (a proxy's page that isn't JSON) is a failure, and the session stays.
fn signed_in(boot: &Value) -> Result<Value, Failure> {
    let user = boot.get("user").ok_or(Failure::Unexpected)?;
    if !user.is_object() {
        return Ok(Value::Null);
    }
    // `id` tells accounts apart: a username is freed when its account is renamed or deleted.
    Ok(json!({
        "id": user.get("id"),
        "username": user.get("username"),
        "displayName": user.get("displayName"),
        "avatarUrl": user.get("avatarUrl"),
    }))
}

/// Looks like an email address: ReadmeX checks it properly.
fn valid_email(email: &str) -> bool {
    (3..=320).contains(&email.len())
        && email.split_once('@').is_some_and(|(name, domain)| !name.is_empty() && domain.contains('.'))
        && !email.chars().any(char::is_whitespace)
}

/// ReadmeX's ids, which go into paths: checked to be just that.
fn uuid(text: &str) -> Result<String, PluginError> {
    let ok = text.len() == 36
        && text
            .char_indices()
            .all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() });
    ok.then(|| text.to_ascii_lowercase()).ok_or_else(|| invalid(format!("{text:?} is not an id")))
}

/// What the window uses of a message (`Message` in its `api.ts`); ReadmeX's AI requests, badges and the like stay
/// out.
const MESSAGE_FIELDS: &[&str] = &[
    "id",
    "seq",
    "body",
    "kind",
    "author",
    "authorName",
    "authorAvatar",
    "mine",
    "deleted",
    "replyTo",
    "clientId",
    "stickerId",
    "createdAt",
];
const ATTACHMENT_FIELDS: &[&str] = &["id", "name", "mime", "kind", "size"];

fn pick(value: &Value, fields: &[&str]) -> Value {
    fields.iter().filter_map(|f| Some(((*f).to_string(), value.get(*f)?.clone()))).collect()
}

/// The most a page of messages takes in an answer, leaving room in the host's `MAX_MESSAGE_BYTES` for the rest.
const PAGE_BYTES: usize = 768 * 1024;

/// A page of messages, for the window: its messages, whether there are more, where the next look for new ones
/// starts (`cursor`), and whether the user may write here. `after`: the page is what came after that position.
///
/// A page over [`PAGE_BYTES`] (ReadmeX sends up to 100 messages of up to 12,000 characters) is cut short: a page
/// of new ones keeps its oldest and says there are more, its cursor where ReadmeX's would be for what was kept
/// (the highest position delivered); the latest page or one of history keeps its newest, the older ones are
/// history to load.
fn messages(page: &Value, after: Option<u64>) -> Value {
    let all = page.get("messages").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut has_more = page.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
    let mut cursor = page.get("syncCursor").or_else(|| page.get("head")).and_then(Value::as_u64);
    let mut list: Vec<Value> = all
        .iter()
        .map(|m| {
            let mut out = pick(m, MESSAGE_FIELDS);
            let attachments = m.get("attachments").and_then(Value::as_array).into_iter().flatten();
            out["attachments"] = attachments.map(|a| pick(a, ATTACHMENT_FIELDS)).collect();
            out
        })
        .collect();
    let sizes: Vec<usize> = list.iter().map(|m| m.to_string().len() + 1).collect();
    if sizes.iter().sum::<usize>() > PAGE_BYTES {
        // At least one message, so the window always gets somewhere.
        let fits = |sizes: &mut dyn Iterator<Item = &usize>| {
            let mut total = 0;
            sizes
                .take_while(|n| {
                    total += **n;
                    total <= PAGE_BYTES
                })
                .count()
                .max(1)
        };
        has_more = true;
        if let Some(after) = after {
            let kept = fits(&mut sizes.iter());
            list.truncate(kept);
            let position = |m: &Value| m.get("pos").or_else(|| m.get("seq")).and_then(Value::as_u64).unwrap_or(0);
            cursor = Some(all[..kept].iter().map(position).fold(after, u64::max));
        } else {
            let kept = fits(&mut sizes.iter().rev());
            list.drain(..list.len() - kept);
        }
    }
    json!({
        "messages": list,
        "hasMore": has_more,
        "cursor": cursor,
        "canPost": page.get("canPost").and_then(Value::as_bool).unwrap_or(false),
        "ai": page.get("ai").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// ReadmeX's top stories of the day (at most [`HEADLINES`]), each with its page on ReadmeX.
fn headlines(page: &Value) -> Value {
    let list = page.get("stories").and_then(Value::as_array).cloned().unwrap_or_default();
    let items: Vec<Value> = list
        .iter()
        .filter_map(|h| {
            let slug =
                h.get("slug").and_then(Value::as_str).filter(|s| !s.is_empty() && !s.contains(['/', '?', '#']))?;
            Some(json!({
                "id": h.get("id"),
                "title": h.get("title"),
                "source": h.get("source_name"),
                "url": format!("{}/story/{slug}", readmex::ORIGIN),
            }))
        })
        .take(HEADLINES)
        .collect();
    json!({ "headlines": items })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use duolo_plugin_api::protocol::MAX_MESSAGE_BYTES;
    use std::collections::HashMap;

    /// Storage and the credential store, in memory. `on_secret`: runs as the credential store is changed, as
    /// the user might act while it answers.
    #[derive(Default)]
    pub(crate) struct FakeHost {
        storage: Mutex<HashMap<String, Value>>,
        secrets: Mutex<HashMap<String, String>>,
        pub(crate) on_secret: Mutex<Option<Box<dyn Fn() + Send>>>,
    }

    impl HostApi for FakeHost {
        fn call(&self, name: &str, params: Value) -> Result<Value, PluginError> {
            let key = params["key"].as_str().unwrap_or_default().to_string();
            Ok(match name {
                method::STORAGE_GET => json!({ "value": self.storage.lock().unwrap().get(&key).cloned() }),
                method::STORAGE_SET => {
                    self.storage.lock().unwrap().insert(key, params["value"].clone());
                    Value::Null
                }
                method::SECRETS_GET => json!({ "value": self.secrets.lock().unwrap().get(&key).cloned() }),
                method::SECRETS_SET => {
                    if let Some(hook) = self.on_secret.lock().unwrap().as_ref() {
                        hook();
                    }
                    self.secrets.lock().unwrap().insert(key, params["value"].as_str().unwrap().into());
                    Value::Null
                }
                method::SECRETS_DELETE => {
                    if let Some(hook) = self.on_secret.lock().unwrap().as_ref() {
                        hook();
                    }
                    self.secrets.lock().unwrap().remove(&key);
                    Value::Null
                }
                other => return Err(PluginError::new(ErrorCode::UnknownMethod, other)),
            })
        }
    }

    pub(crate) fn plugin() -> Arc<Shared> {
        plugin_with(Arc::new(FakeHost::default()))
    }

    pub(crate) fn plugin_with(host: Arc<FakeHost>) -> Arc<Shared> {
        let shared = Arc::new(Shared::default());
        let _ = shared.host.set(host);
        shared
    }

    #[test]
    fn a_sign_in_begun_earlier_does_not_replace_a_later_one() {
        let shared = plugin();
        // Bob's code goes out, then Alice's; Alice's answer comes first.
        let bob = shared.store(None, Jar::default()).unwrap();
        let alice = shared.store(None, Jar::default()).unwrap();
        assert!(shared.commit(alice, Jar::parse("s=alice"), || true).unwrap());
        assert!(!shared.commit(bob, Jar::parse("s=bob"), || true).unwrap());
        assert_eq!(shared.jar().unwrap().1.header(), "s=alice");
        let saved: SecretValue =
            shared.host().unwrap().call_as(method::SECRETS_GET, StorageKey { key: SESSION_KEY.into() }).unwrap();
        assert_eq!(saved.value.as_deref(), Some("s=alice"));
        // Signing out after a sign-in began: its late answer doesn't sign anyone in.
        let carol = shared.store(None, Jar::default()).unwrap();
        shared.store(None, Jar::default()).unwrap();
        assert!(!shared.commit(carol, Jar::parse("s=carol"), || true).unwrap());
        assert!(shared.jar().unwrap().1.is_empty());
    }

    #[test]
    fn only_readmex_saying_so_signs_out() {
        let boot =
            json!({ "user": { "id": "u1", "username": "ada", "displayName": "Ada", "avatarUrl": null, "role": "x" } });
        assert_eq!(
            signed_in(&boot),
            Ok(json!({ "id": "u1", "username": "ada", "displayName": "Ada", "avatarUrl": null }))
        );
        assert_eq!(signed_in(&json!({ "apiVersion": 1, "user": null })), Ok(Value::Null));
        // A proxy's page reads as no JSON at all: not a sign-out.
        assert_eq!(signed_in(&Value::Null), Err(Failure::Unexpected));
        assert_eq!(signed_in(&json!({ "apiVersion": 1 })), Err(Failure::Unexpected));
    }

    #[test]
    fn the_last_email_is_filled_in() {
        let shared = plugin();
        assert!(shared.run("status", &json!({})).unwrap()["email"].is_null());
        // Not an email: nothing is sent, nor kept.
        let bad = shared.run("sendCode", &json!({ "email": "ada" })).unwrap_err();
        assert_eq!(bad.message, duolo_core::t("community.error.badEmail"));
        assert!(shared.run("status", &json!({})).unwrap()["email"].is_null());
        let params = StorageSetParams { key: EMAIL_KEY.into(), value: json!("ada@example.com") };
        shared.host().unwrap().call_as::<Value>(method::STORAGE_SET, params).unwrap();
        assert_eq!(shared.run("status", &json!({})).unwrap()["email"], "ada@example.com");
        // A code is six digits.
        for code in ["12345", "1234567", "12345a", ""] {
            assert!(shared.run("signInWithCode", &json!({ "email": "ada@example.com", "code": code })).is_err());
        }
        assert!(valid_email("a.b+c@mail.example.org"));
        assert!(!valid_email("a b@example.com") && !valid_email("@example.com") && !valid_email("ada@local"));
    }

    #[test]
    fn the_community_is_a_setting() {
        let shared = plugin();
        assert_eq!(shared.run("status", &json!({})).unwrap()["community"], "duolo");
        let changed = shared.run("setCommunity", &json!({ "community": " AI_Products " })).unwrap();
        assert_eq!(changed["community"], "ai_products");
        assert!(changed["user"].is_null());
        assert!(shared.run("setCommunity", &json!({ "community": "../x" })).is_err());
        assert_eq!(shared.run("status", &json!({})).unwrap()["community"], "ai_products");
    }

    /// Against readmex.ai as a guest: `cargo test -p duolo-community -- --ignored`.
    #[test]
    #[ignore = "reaches readmex.ai"]
    fn reads_a_community_on_readmex() {
        let shared = plugin();
        shared.run("setCommunity", &json!({ "community": "ai_products" })).unwrap();
        let room = shared.run("room", &json!({})).unwrap();
        assert_eq!(room["community"]["joined"], false);
        let id = room["room"]["id"].as_str().unwrap().to_string();
        let page = shared.run("messages", &json!({ "room": id })).unwrap();
        assert_eq!(page["canPost"], false);
        let cursor = page["cursor"].as_u64().unwrap();
        let newer = shared.run("messages", &json!({ "room": id, "after": cursor })).unwrap();
        assert_eq!(newer["messages"], json!([]));
        let news = shared.run("headlines", &json!({})).unwrap();
        assert!(!news["headlines"].as_array().unwrap().is_empty());
        let send = shared
            .run("send", &json!({ "room": id, "body": "hi", "clientId": "6a2277c9-5d28-46bd-b114-f5c71f0667d8" }));
        assert!(send.is_err(), "a guest can't write");
        shared.run("setCommunity", &json!({ "community": "no_such_community_xyz" })).unwrap();
        let missing = shared.run("room", &json!({})).unwrap_err();
        assert_eq!(missing.message, duolo_core::t("community.error.noCommunity"));
        // An unknown email gets a code like any other (none is sent), and no code signs it in.
        shared.run("sendCode", &json!({ "email": "nobody@example.invalid" })).unwrap();
        let wrong = shared.run("signInWithCode", &json!({ "email": "nobody@example.invalid", "code": "000000" }));
        assert_eq!(wrong.unwrap_err().message, duolo_core::t("community.error.wrongCode"));
    }

    #[test]
    fn an_old_answer_leaves_a_new_session_alone() {
        let shared = plugin();
        let session = |cookie: &str| Jar::parse(cookie);
        let first = shared.store(None, session("s=alice")).unwrap();
        let (seen, _) = shared.jar().unwrap();
        assert_eq!(seen, first);
        // Alice signs out and Bob in while a request of Alice's is out.
        shared.store(None, Jar::default()).unwrap();
        shared.store(None, session("s=bob")).unwrap();
        // Its answer refreshes Alice's cookie, or says her session ended: Bob's stays.
        shared.store(Some(seen), session("s=alice2")).unwrap();
        shared.store(Some(seen), Jar::default()).unwrap();
        assert_eq!(shared.jar().unwrap().1.header(), "s=bob");
        let saved: SecretValue =
            shared.host().unwrap().call_as(method::SECRETS_GET, StorageKey { key: SESSION_KEY.into() }).unwrap();
        assert_eq!(saved.value.as_deref(), Some("s=bob"));
        // An answer to Bob's own request still refreshes his.
        let now = shared.jar().unwrap().0;
        shared.store(Some(now), session("s=bob2")).unwrap();
        assert_eq!(shared.jar().unwrap().1.header(), "s=bob2");
        // ReadmeX ends Bob's session: that is a new generation too, so a refresh of his that comes after it, or
        // his picture, doesn't bring it back.
        let id = "6a2277c9-5d28-46bd-b114-f5c71f0667d8";
        *shared.picture.lock().unwrap() = Some((now, id.into(), Arc::new(("image/png".into(), b"Bob's".to_vec()))));
        shared.store(Some(now), Jar::default()).unwrap();
        shared.store(Some(now), session("s=bob3")).unwrap();
        assert!(shared.jar().unwrap().1.is_empty());
        assert!(shared.picture.lock().unwrap().is_none());
    }

    #[test]
    fn a_page_too_big_for_one_answer_is_cut_short() {
        let long = "\u{1b}".repeat(12_000);
        let page = |n: u64| {
            let list: Vec<Value> =
                (1..=n).map(|i| json!({ "id": i.to_string(), "seq": i, "pos": i + 1000, "body": long })).collect();
            json!({ "messages": list, "hasMore": false, "syncCursor": n + 1000, "canPost": true, "ai": false })
        };
        // New ones: the oldest are kept, the cursor is after the last kept, and the rest come next.
        let newer = messages(&page(100), Some(500));
        let kept = newer["messages"].as_array().unwrap();
        assert!(newer.to_string().len() < MAX_MESSAGE_BYTES * 9 / 10, "{}", newer.to_string().len());
        assert!(!kept.is_empty() && kept.len() < 100);
        assert_eq!(kept[0]["seq"], 1);
        assert_eq!(newer["cursor"], kept.len() as u64 + 1000);
        assert_eq!(newer["hasMore"], true);
        // The latest: the newest are kept, the older ones are history.
        let latest = messages(&page(50), None);
        let kept = latest["messages"].as_array().unwrap();
        assert!(latest.to_string().len() < MAX_MESSAGE_BYTES * 9 / 10);
        assert_eq!(kept.last().unwrap()["seq"], 50);
        assert_eq!((latest["cursor"].clone(), latest["hasMore"].clone()), (json!(1050), json!(true)));
        // A page that fits is as ReadmeX sent it.
        assert_eq!(messages(&page(3), Some(0))["messages"].as_array().unwrap().len(), 3);
        assert_eq!(messages(&page(3), Some(0))["hasMore"], false);
    }

    #[test]
    fn a_picture_goes_in_parts_that_fit_a_message() {
        let shared = plugin();
        let id = "6a2277c9-5d28-46bd-b114-f5c71f0667d8";
        let bytes: Vec<u8> = (0..PICTURE_PART * 2 + 5).map(|i| i as u8).collect();
        let generation = shared.jar().unwrap().0;
        *shared.picture.lock().unwrap() = Some((generation, id.into(), Arc::new(("image/png".into(), bytes.clone()))));
        let mut data = String::new();
        for part in 0..3 {
            let answer = shared.run("attachment", &json!({ "id": id, "part": part })).unwrap();
            assert_eq!(answer["parts"], 3);
            assert_eq!(answer["mime"], "image/png");
            // The whole answer as the host gets it, with room to spare.
            let line = json!({ "jsonrpc": "2.0", "id": 1, "result": answer }).to_string();
            assert!(line.len() < MAX_MESSAGE_BYTES * 9 / 10, "{}", line.len());
            data.push_str(answer["data"].as_str().unwrap());
        }
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(data).unwrap(), bytes);
        assert!(shared.run("attachment", &json!({ "id": id, "part": 3 })).is_err());
        // Signing out drops it.
        shared.store(None, Jar::default()).unwrap();
        assert!(shared.picture.lock().unwrap().is_none());
    }

    #[test]
    fn names_and_ids_are_checked() {
        assert!(valid_slug("duolo") && valid_slug("ai_products") && valid_slug("open-source"));
        assert!(!valid_slug("a") && !valid_slug("Duolo") && !valid_slug("../x") && !valid_slug("a b"));
        assert_eq!(uuid("6A2277C9-5d28-46bd-b114-f5c71f0667d8").unwrap(), "6a2277c9-5d28-46bd-b114-f5c71f0667d8");
        assert!(uuid("6a2277c9-5d28-46bd-b114-f5c71f0667d").is_err());
        assert!(uuid("6a2277c9/5d28-46bd-b114-f5c71f0667d8").is_err());
        assert!(uuid("").is_err());
    }

    #[test]
    fn pages_and_headlines_keep_what_the_window_uses() {
        let page = json!({ "messages": [{ "id": "a", "seq": 9, "body": "hi", "aiRequest": { "prompt": "..." },
            "authorBadges": [{ "id": "b" }], "attachments": [{ "id": "c", "name": "x.png", "kind": "image",
            "extraction": "none", "url": "/api/chat/attachments/c" }] }],
            "hasMore": true, "syncCursor": 9, "head": 9, "canPost": false, "ai": true, "aiRequests": [] });
        assert_eq!(
            messages(&page, None),
            json!({ "messages": [{ "id": "a", "seq": 9, "body": "hi",
                "attachments": [{ "id": "c", "name": "x.png", "kind": "image" }] }],
                "hasMore": true, "cursor": 9, "canPost": false, "ai": true })
        );
        let feed = json!({ "hasMore": true, "page": 1, "stories": [
            { "id": "1", "slug": "a-story-1", "title": "A", "heat": 9, "summary": "...", "source_name": "TechRadar" },
            { "id": "2", "slug": "../bad", "title": "B", "heat": 8, "source_name": null },
        ]});
        assert_eq!(
            headlines(&feed),
            json!({ "headlines": [{ "id": "1", "title": "A", "source": "TechRadar",
                "url": "https://readmex.ai/story/a-story-1" }] })
        );
        assert_eq!(headlines(&json!({})), json!({ "headlines": [] }));
        // A longer page is cut at the top twenty.
        let many: Vec<Value> =
            (0..30).map(|i| json!({ "id": i.to_string(), "slug": format!("s-{i}"), "title": "T" })).collect();
        assert_eq!(headlines(&json!({ "stories": many }))["headlines"].as_array().unwrap().len(), HEADLINES);
    }
}
