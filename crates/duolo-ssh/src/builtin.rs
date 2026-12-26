//! The SSH client built into Duolo, on `russh`.

use std::collections::HashSet;
use std::future::Future;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use duolo_core::{t, tf, UserError};
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::keys::ssh_key::{HashAlg, PrivateKey, PublicKey};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, MethodKind, MethodSet};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch, Notify};

use crate::ask::Asked;
use crate::choose::listed_as;
use crate::config::Resolved;
use crate::known_hosts::{self, Verdict};
use crate::{Answer, Cancel, Connection, Handle, Kind, Question, Request, Running, Said, Transport};
use crate::{ALIVE_EVERY, ALIVE_TRIES, CONNECT_TIMEOUT, PATIENCE};

/// How often a wrong password, passphrase or code is asked again, as `ssh` does.
const TRIES: usize = 3;
/// The most ways to sign in a server may ask for one after the other.
const STEPS: usize = 8;
/// Chunks of output waiting to be read before the server is held back.
const OUTPUT_AHEAD: usize = 64;

/// Why the built-in client didn't connect.
pub(crate) struct Failed {
    pub error: UserError,
    /// The system's `ssh` may do better: the reason lies in what this client knows, not with the host or the user.
    pub try_system: bool,
}

/// The threads all built-in connections share.
fn runtime() -> std::io::Result<&'static Runtime> {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let made = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("ssh").enable_all().build()?;
    Ok(RUNTIME.get_or_init(|| made))
}

/// What the protocol's callbacks learn, for whoever waits for the connection.
#[derive(Default)]
struct Learnt {
    /// Why the server's key wasn't taken.
    refused: Mutex<Option<UserError>>,
    /// Why the connection ended.
    ended: Mutex<Option<String>>,
    /// It broke, rather than the server ending it.
    broke: AtomicBool,
}

/// Why the connection broke, if it did; `None` while it stands or when the server ended it on purpose.
async fn broken(session: &client::Handle<Client>, learnt: &Learnt) -> Option<String> {
    // The reason comes a moment after the end.
    for _ in 0..50 {
        if !session.is_closed() || learnt.ended.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if !learnt.broke.load(Ordering::SeqCst) {
        return None;
    }
    Some(take(&learnt.ended).unwrap_or_else(|| t("ssh.detailEnded")))
}

/// The error in words the user can do something with: a connection cut off is "early eof" or "Disconnected" otherwise.
fn why(err: &russh::Error) -> String {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, TimedOut, UnexpectedEof};
    match err {
        russh::Error::Disconnect | russh::Error::HUP => t("ssh.detailEnded"),
        russh::Error::KeepaliveTimeout | russh::Error::ConnectionTimeout | russh::Error::InactivityTimeout => {
            t("ssh.detailTimedOut")
        }
        russh::Error::IO(io) => match io.kind() {
            UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => t("ssh.detailEnded"),
            TimedOut => t("ssh.detailTimedOut"),
            _ => err.to_string(),
        },
        _ => err.to_string(),
    }
}

fn set<T>(place: &Mutex<Option<T>>, value: T) {
    *place.lock().unwrap_or_else(|p| p.into_inner()) = Some(value);
}

fn take<T>(place: &Mutex<Option<T>>) -> Option<T> {
    place.lock().unwrap_or_else(|p| p.into_inner()).take()
}

struct Client {
    host: String,
    listed: String,
    files: Vec<PathBuf>,
    /// The name without its port, which OpenSSH also takes a known key under.
    bare: Option<String>,
    strict: Strict,
    hashed: bool,
    asked: Asked,
    learnt: Arc<Learnt>,
}

/// `StrictHostKeyChecking`: what to do about a host seen for the first time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strict {
    Refuse,
    Ask,
    Take,
}

impl Strict {
    fn of(resolved: &Resolved) -> Self {
        match resolved.get("stricthostkeychecking") {
            Some("yes" | "true") => Self::Refuse,
            Some("accept-new" | "no" | "off" | "false") => Self::Take,
            _ => Self::Ask,
        }
    }
}

impl Client {
    async fn trusts(&self, key: &PublicKey) -> Result<(), UserError> {
        let changed = |file: &Path, line: usize| UserError::SshHostKeyChanged {
            host: self.host.clone(),
            detail: format!("{}:{line}", file.display()),
            command: format!("ssh-keygen -R \"{}\"", self.listed),
        };
        match known_hosts::check(&self.files, &self.listed, key) {
            Verdict::Known => return Ok(()),
            Verdict::Changed { file, line } | Verdict::Revoked { file, line } => return Err(changed(&file, line)),
            Verdict::Unknown => {}
        }
        if self.bare.as_ref().is_some_and(|name| known_hosts::check(&self.files, name, key) == Verdict::Known) {
            return Ok(());
        }
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        match self.strict {
            Strict::Take => {}
            Strict::Refuse => {
                let detail = tf("ssh.detailKeyUnknown", &[("fingerprint", &fingerprint)]);
                return Err(UserError::SshFailed { host: self.host.clone(), detail });
            }
            Strict::Ask => {
                let detail = format!("{} {fingerprint}", key.algorithm().as_str());
                match ask(&self.asked, Kind::HostKey, detail, false, false).await {
                    Answer::Text(_) => {}
                    Answer::Cancelled => return Err(UserError::Cancelled),
                    Answer::Nobody => return Err(UserError::SshSignInNeeded { host: self.host.clone() }),
                }
            }
        }
        if let Some(file) = self.files.first() {
            if let Err(err) = known_hosts::add(file, &self.listed, key, self.hashed) {
                eprintln!("ssh: {} not added to {}: {err}", self.listed, file.display());
            }
        }
        Ok(())
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, presented: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // Certificates aren't asked for, so none comes.
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else { return Ok(false) };
        match self.trusts(key).await {
            Ok(()) => Ok(true),
            Err(error) => {
                set(&self.learnt.refused, error);
                Ok(false)
            }
        }
    }

    async fn disconnected(&mut self, reason: client::DisconnectReason<Self::Error>) -> Result<(), Self::Error> {
        match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => {
                set(&self.learnt.ended, info.message);
                Ok(())
            }
            client::DisconnectReason::Error(err) => {
                // Not when the server takes no more ways to sign in, which ends the connection too.
                let broke = matches!(
                    err,
                    russh::Error::Disconnect
                        | russh::Error::HUP
                        | russh::Error::IO(_)
                        | russh::Error::KeepaliveTimeout
                        | russh::Error::ConnectionTimeout
                        | russh::Error::InactivityTimeout
                );
                self.learnt.broke.store(broke, Ordering::SeqCst);
                set(&self.learnt.ended, why(&err));
                Err(err)
            }
        }
    }
}

/// Asks on a thread where waiting for the user holds nothing up.
async fn ask(asked: &Asked, kind: Kind, detail: String, visible: bool, again: bool) -> Answer {
    let asked = asked.clone();
    let question = Question { kind, detail, visible, again };
    tokio::task::spawn_blocking(move || asked.ask(question, &Cancel::default())).await.unwrap_or(Answer::Cancelled)
}

/// Waits for `work` as long as the server deserves, not counting the user's time to answer.
async fn patiently<T>(request: &Request, asked: &Asked, work: impl Future<Output = T>) -> Result<T, UserError> {
    let mut work = std::pin::pin!(work);
    let (mut waited, mut last) = (Duration::ZERO, Instant::now());
    loop {
        tokio::select! {
            done = &mut work => return Ok(done),
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        if !asked.is_open() {
            waited += last.elapsed();
        }
        last = Instant::now();
        if request.cancel.is_cancelled() {
            return Err(UserError::Cancelled);
        }
        if waited > PATIENCE {
            return Err(UserError::SshUnreachable { host: request.name.clone(), detail: t("ssh.detailTimedOut") });
        }
    }
}

pub(crate) fn connect(request: &Request, resolved: &Resolved) -> Result<Connection, Failed> {
    let runtime = runtime().map_err(|err| Failed {
        error: UserError::SshFailed { host: request.name.clone(), detail: err.to_string() },
        try_system: true,
    })?;
    let asked = Asked::new(request.ask.clone());
    let made = runtime.block_on(patiently(request, &asked, open(request, resolved, &asked)));
    made.unwrap_or_else(|error| Err(Failed { error, try_system: false }))
}

async fn open(request: &Request, resolved: &Resolved, asked: &Asked) -> Result<Connection, Failed> {
    let host = || request.name.clone();
    let final_ = |error| Failed { error, try_system: false };
    let socket = dial(resolved).await.map_err(|err| {
        final_(UserError::SshUnreachable {
            host: host(),
            detail: format!("{}:{}: {err}", resolved.host, resolved.port),
        })
    })?;

    let files = resolved.known_hosts();
    let listed = listed_as(resolved);
    let learnt = Arc::new(Learnt::default());
    let client = Client {
        host: host(),
        // Not under an alias: that is there to tell apart servers behind one address.
        bare: Some(resolved.host.to_ascii_lowercase())
            .filter(|name| resolved.get("hostkeyalias").is_none() && *name != listed),
        strict: Strict::of(resolved),
        hashed: resolved.on("hashknownhosts"),
        asked: asked.clone(),
        learnt: learnt.clone(),
        files: files.clone(),
        listed: listed.clone(),
    };
    let mut config = client::Config::default();
    config.keepalive_interval = Some(ALIVE_EVERY);
    config.keepalive_max = ALIVE_TRIES as usize;
    config.nodelay = true;
    config.preferred = preferred(&known_hosts::known_algorithms(&files, &listed));
    let mut session = client::connect_stream(Arc::new(config), socket, client).await.map_err(|err| {
        if let Some(refused) = take(&learnt.refused) {
            return final_(refused);
        }
        match err {
            // The two found nothing in common, or the server does something odd: the system's `ssh` knows more.
            russh::Error::NoCommonAlgo { .. } | russh::Error::Kex | russh::Error::KexInit | russh::Error::Version => {
                Failed { error: UserError::SshFailed { host: host(), detail: err.to_string() }, try_system: true }
            }
            err => final_(UserError::SshUnreachable { host: host(), detail: why(&err) }),
        }
    })?;

    let mut signing = Signing {
        session: &mut session,
        resolved,
        asked,
        remaining: MethodSet::empty(),
        partial: false,
        skipped: Vec::new(),
        in_agent: HashSet::new(),
    };
    let signed_in = signing.run().await;
    let detail = signing.detail();
    match signed_in {
        Ok(true) => {}
        Ok(false) => {
            if Asked::was(&asked.cancelled) {
                return Err(final_(UserError::Cancelled));
            }
            if Asked::was(&asked.nobody) {
                return Err(final_(UserError::SshSignInNeeded { host: host() }));
            }
            if let Some(detail) = broken(&session, &learnt).await {
                return Err(final_(UserError::SshUnreachable { host: host(), detail }));
            }
            let error = UserError::SshRefused { host: host(), detail };
            return Err(Failed { error, try_system: !Asked::was(&asked.answered) });
        }
        Err(err) => {
            if Asked::was(&asked.cancelled) {
                return Err(final_(UserError::Cancelled));
            }
            if let Some(detail) = broken(&session, &learnt).await {
                return Err(final_(UserError::SshUnreachable { host: host(), detail }));
            }
            let detail = take(&learnt.ended).unwrap_or_else(|| err.to_string());
            let error = UserError::SshRefused { host: host(), detail };
            return Err(Failed { error, try_system: !Asked::was(&asked.answered) });
        }
    }

    let opened = async {
        let channel = session.channel_open_session().await?;
        channel.exec(true, request.command.as_str()).await?;
        Ok::<_, russh::Error>(channel)
    };
    let channel = match opened.await {
        Ok(channel) => channel,
        Err(err) => {
            return Err(final_(match broken(&session, &learnt).await {
                Some(detail) => UserError::SshUnreachable { host: host(), detail },
                None => UserError::SshFailed { host: host(), detail: err.to_string() },
            }))
        }
    };
    let (mut reads, writes) = channel.split();
    let (chunks, output) = mpsc::channel(OUTPUT_AHEAD);
    let running = Arc::new(Channel {
        host: host(),
        said: Said::default(),
        learnt,
        exit: Mutex::default(),
        end: Notify::new(),
        ended: AtomicBool::new(false),
    });
    let (state, mut log) = (running.clone(), crate::open_log(&request.log));
    let (open, gone) = watch::channel(());
    tokio::spawn(async move {
        // Dropped with the channel, which ends a write still waiting.
        let _open = open;
        loop {
            let message = tokio::select! {
                message = reads.wait() => message,
                () = state.end.notified() => None,
            };
            match message {
                Some(ChannelMsg::Data { data }) => {
                    // The reader may stop for good, which mustn't keep this from ending.
                    tokio::select! {
                        sent = chunks.send(data.to_vec()) => if sent.is_err() { break },
                        () = state.end.notified() => break,
                    }
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => state.said.add(log.as_mut(), &data),
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    *state.exit.lock().unwrap_or_else(|p| p.into_inner()) = Some(exit_status);
                }
                Some(ChannelMsg::Failure) => {
                    state.said.add(log.as_mut(), format!("{}\n", t("ssh.detailNoCommands")).as_bytes());
                    break;
                }
                None | Some(ChannelMsg::Close) => break,
                Some(_) => {}
            }
        }
        drop(chunks);
        state.ended.store(true, Ordering::SeqCst);
        let _ = session.disconnect(russh::Disconnect::ByApplication, "", "").await;
    });
    Ok(Connection {
        input: Box::new(Input { channel: writes, gone }),
        output: Box::new(Output { chunks: output, rest: Vec::new(), at: 0 }),
        handle: Handle { transport: Transport::Builtin, running },
    })
}

/// Connects to the first of the host's addresses that answers.
async fn dial(resolved: &Resolved) -> std::io::Result<tokio::net::TcpStream> {
    let family = resolved.get("addressfamily");
    let within =
        resolved.get("connecttimeout").and_then(|s| s.parse().ok()).map_or(CONNECT_TIMEOUT, Duration::from_secs);
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, t("ssh.detailNoAddress"));
    for address in tokio::net::lookup_host((resolved.host.as_str(), resolved.port)).await? {
        if (family == Some("inet") && !address.is_ipv4()) || (family == Some("inet6") && !address.is_ipv6()) {
            continue;
        }
        match tokio::time::timeout(within, tokio::net::TcpStream::connect(address)).await {
            Ok(Ok(socket)) => {
                let _ = socket.set_nodelay(true);
                return Ok(socket);
            }
            Ok(Err(err)) => last = err,
            Err(_) => last = std::io::Error::new(std::io::ErrorKind::TimedOut, t("ssh.detailTimedOut")),
        }
    }
    Err(last)
}

/// The defaults, asking first for the kinds of host keys already known: a server with several would otherwise show
/// one never seen.
fn preferred(known: &[russh::keys::Algorithm]) -> russh::Preferred {
    let mut preferred = russh::Preferred::default();
    let is_known = |algorithm: &russh::keys::Algorithm| known.iter().any(|k| same_kind(k, algorithm));
    let mut keys = preferred.key.to_vec();
    keys.sort_by_key(|algorithm| !is_known(algorithm));
    preferred.key = keys.into();
    preferred.compression =
        vec![russh::compression::ZLIB_LEGACY, russh::compression::ZLIB, russh::compression::NONE].into();
    preferred
}

fn same_kind(a: &russh::keys::Algorithm, b: &russh::keys::Algorithm) -> bool {
    (a.clone().is_rsa() && b.clone().is_rsa()) || a == b
}

/// Signing in, with what `ssh` would try in its order: the agent's keys, the key files, then what the user types.
struct Signing<'a> {
    session: &'a mut client::Handle<Client>,
    resolved: &'a Resolved,
    asked: &'a Asked,
    /// What the server still takes.
    remaining: MethodSet,
    /// The server took the last answer, and wants another way to sign in on top of it.
    partial: bool,
    /// Key files that weren't tried, and why.
    skipped: Vec<String>,
    /// Keys the agent already offered.
    in_agent: HashSet<Vec<u8>>,
}

impl Signing<'_> {
    /// The user closed a dialog: nothing more is asked or tried.
    fn given_up(&self) -> bool {
        Asked::was(&self.asked.cancelled)
    }

    fn takes(&self, method: MethodKind) -> bool {
        self.remaining.contains(&method)
    }

    fn done(&mut self, result: AuthResult) -> bool {
        match result {
            AuthResult::Success => true,
            AuthResult::Failure { remaining_methods, partial_success } => {
                self.remaining = remaining_methods;
                self.partial |= partial_success;
                false
            }
        }
    }

    fn detail(&self) -> String {
        let methods: Vec<&str> = self.remaining.iter().map(<&str>::from).collect();
        let mut detail = methods.join(", ");
        for skipped in &self.skipped {
            detail.push_str(&format!("; {skipped}"));
        }
        detail
    }

    async fn run(&mut self) -> Result<bool, russh::Error> {
        let user = self.resolved.user.clone();
        // Tells what the server takes.
        let first = self.session.authenticate_none(user).await?;
        if self.done(first) {
            return Ok(true);
        }
        let mut keys_tried = false;
        // A server may want several, a password and then a code: what it takes is looked at again after each.
        for _ in 0..STEPS {
            self.partial = false;
            let keys = !keys_tried && self.takes(MethodKind::PublicKey) && !self.resolved.off("pubkeyauthentication");
            keys_tried |= keys;
            if (keys && self.keys().await?) || (!self.partial && !self.given_up() && self.typed().await?) {
                return Ok(true);
            }
            if !self.partial || self.given_up() {
                break;
            }
        }
        Ok(false)
    }

    /// What the user types.
    async fn typed(&mut self) -> Result<bool, russh::Error> {
        if self.takes(MethodKind::KeyboardInteractive)
            && !self.resolved.off("kbdinteractiveauthentication")
            && self.interactive().await?
        {
            return Ok(true);
        }
        if self.partial {
            return Ok(false);
        }
        if self.takes(MethodKind::Password) && !self.resolved.off("passwordauthentication") {
            return self.password().await;
        }
        Ok(false)
    }

    async fn rsa_hash(&self, key: &PublicKey) -> Result<Option<HashAlg>, russh::Error> {
        if !key.algorithm().is_rsa() {
            return Ok(None);
        }
        // A server that doesn't say takes SHA-256 since 2016; SHA-1 is only asked for by name.
        Ok(self.session.best_supported_rsa_hash().await?.unwrap_or(Some(HashAlg::Sha256)))
    }

    async fn keys(&mut self) -> Result<bool, russh::Error> {
        // One whose private half is only in the agent still tells which of the agent's keys to use.
        let files = self.resolved.identities().unwrap_or_default().into_iter();
        let files = files.filter(|path| path.is_file() || beside(path).is_file());
        let own: Vec<(PathBuf, Option<PublicKey>)> = files.map(|path| (path.clone(), public_key(&path))).collect();
        if let Some(mut agent) = agent(self.resolved).await {
            if self.agent_keys(&mut agent, &own).await? {
                return Ok(true);
            }
        }
        for (path, public) in own {
            if !self.takes(MethodKind::PublicKey) || self.given_up() {
                break;
            }
            if !path.is_file() || is_public(&path) {
                continue;
            }
            if public.as_ref().is_some_and(|key| self.in_agent.contains(&bytes(key))) {
                continue;
            }
            if self.key_file(&path, public).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The agent's keys: those of the configured files first, and only those with `IdentitiesOnly`.
    async fn agent_keys(
        &mut self,
        agent: &mut Agent,
        own: &[(PathBuf, Option<PublicKey>)],
    ) -> Result<bool, russh::Error> {
        let Ok(mut identities) = agent.request_identities().await else { return Ok(false) };
        let place = |key: &PublicKey| {
            own.iter().position(|(_, own)| own.as_ref().is_some_and(|own| own.key_data() == key.key_data()))
        };
        identities.retain(|identity| matches!(identity, AgentIdentity::PublicKey { .. }));
        if self.resolved.on("identitiesonly") {
            identities.retain(|identity| place(&identity.public_key()).is_some());
        }
        identities.sort_by_key(|identity| place(&identity.public_key()).unwrap_or(usize::MAX));
        for identity in identities {
            if !self.takes(MethodKind::PublicKey) {
                return Ok(false);
            }
            let key = identity.public_key().into_owned();
            let hash = self.rsa_hash(&key).await?;
            self.in_agent.insert(bytes(&key));
            match self.session.authenticate_publickey_with(&self.resolved.user, key, hash, agent).await {
                Ok(result) if self.done(result.clone()) => return Ok(true),
                Ok(_) => {}
                Err(_) if self.session.is_closed() => return Err(russh::Error::Disconnect),
                // The agent won't sign with it (it asked its user, perhaps): the next one.
                Err(err) => self.skipped.push(format!("ssh-agent: {err}")),
            }
        }
        Ok(false)
    }

    async fn key_file(&mut self, path: &Path, public: Option<PublicKey>) -> Result<bool, russh::Error> {
        let key = match russh::keys::load_secret_key(path, None) {
            Ok(key) => key,
            Err(_) if is_encrypted(path) => {
                // The passphrase is only asked for a key the server takes.
                if let Some(public) = public {
                    let hash = self.rsa_hash(&public).await?;
                    let mut looking = Looking { wanted: false };
                    let user = &self.resolved.user;
                    match self.session.authenticate_publickey_with(user, public, hash, &mut looking).await {
                        Ok(result) => return Ok(self.done(result)),
                        Err(_) if looking.wanted && !self.session.is_closed() => {}
                        Err(_) => return Err(russh::Error::Disconnect),
                    }
                }
                match self.unlock(path).await {
                    Some(key) => key,
                    None => return Ok(false),
                }
            }
            Err(err) => {
                self.skipped.push(format!("{}: {err}", path.display()));
                return Ok(false);
            }
        };
        let hash = self.rsa_hash(key.public_key()).await?;
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
        let result = self.session.authenticate_publickey(&self.resolved.user, key).await?;
        Ok(self.done(result))
    }

    async fn unlock(&mut self, path: &Path) -> Option<PrivateKey> {
        for attempt in 0..TRIES {
            let detail = path.display().to_string();
            let Answer::Text(passphrase) = ask(self.asked, Kind::Passphrase, detail, false, attempt > 0).await else {
                return None;
            };
            let path = path.to_path_buf();
            // Deriving the key takes a while on purpose.
            let opened =
                tokio::task::spawn_blocking(move || russh::keys::load_secret_key(path, Some(&passphrase))).await;
            if let Ok(Ok(key)) = opened {
                return Some(key);
            }
        }
        self.skipped.push(format!("{}: {}", path.display(), t("ssh.detailPassphrase")));
        None
    }

    /// What the server asks in its own words: one-time codes, and passwords on many servers.
    async fn interactive(&mut self) -> Result<bool, russh::Error> {
        for attempt in 0..TRIES {
            let mut answer = self.session.authenticate_keyboard_interactive_start(&self.resolved.user, None).await?;
            loop {
                match answer {
                    KeyboardInteractiveAuthResponse::Success => return Ok(true),
                    KeyboardInteractiveAuthResponse::Failure { remaining_methods, partial_success } => {
                        self.remaining = remaining_methods;
                        self.partial |= partial_success;
                        break;
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest { instructions, prompts, .. } => {
                        let mut answers = Vec::with_capacity(prompts.len());
                        for prompt in prompts {
                            let said = [instructions.trim(), prompt.prompt.trim()];
                            let detail = said.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
                            match ask(self.asked, Kind::Code, detail, prompt.echo, attempt > 0).await {
                                Answer::Text(text) => answers.push(text),
                                Answer::Cancelled | Answer::Nobody => return Ok(false),
                            }
                        }
                        answer = self.session.authenticate_keyboard_interactive_respond(answers).await?;
                    }
                }
            }
            if self.partial || !self.takes(MethodKind::KeyboardInteractive) {
                break;
            }
        }
        Ok(false)
    }

    async fn password(&mut self) -> Result<bool, russh::Error> {
        for attempt in 0..TRIES {
            if self.given_up() || !self.takes(MethodKind::Password) {
                break;
            }
            let account = format!("{}@{}", self.resolved.user, self.resolved.host);
            let Answer::Text(password) = ask(self.asked, Kind::Password, account, false, attempt > 0).await else {
                break;
            };
            let result = self.session.authenticate_password(&self.resolved.user, password).await?;
            if self.done(result) {
                return Ok(true);
            }
            if self.partial {
                break;
            }
        }
        Ok(false)
    }
}

/// Stands in for a key that is still locked: notes that the server wants its signature, and gives none.
struct Looking {
    wanted: bool,
}

impl russh::Signer for Looking {
    type Error = russh::AgentAuthError;

    async fn auth_sign(&mut self, _: &AgentIdentity, _: Option<HashAlg>, _: Vec<u8>) -> Result<Vec<u8>, Self::Error> {
        self.wanted = true;
        Err(russh::keys::Error::KeyIsEncrypted.into())
    }
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// The user's `ssh-agent`, if one runs.
async fn agent(resolved: &Resolved) -> Option<Agent> {
    if resolved.is_none("identityagent") {
        return None;
    }
    let named = resolved.get("identityagent").filter(|name| *name != "SSH_AUTH_SOCK");
    let named =
        match named.map(|name| name.strip_prefix('$').map(duolo_core::process::var_os).unwrap_or(Some(name.into()))) {
            Some(None) => return None,
            Some(Some(path)) => Some(resolved.expand(&path.to_string_lossy())?),
            None => None,
        };
    #[cfg(unix)]
    {
        let socket = named
            .or_else(|| duolo_core::process::var_os("SSH_AUTH_SOCK").filter(|s| !s.is_empty()).map(PathBuf::from))?;
        Some(AgentClient::connect_uds(socket).await.ok()?.dynamic())
    }
    #[cfg(windows)]
    {
        let pipe = named.unwrap_or_else(|| PathBuf::from(r"\\.\pipe\openssh-ssh-agent"));
        if let Ok(agent) = AgentClient::connect_named_pipe(&pipe).await {
            return Some(agent.dynamic());
        }
        Some(AgentClient::connect_pageant().await.ok()?.dynamic())
    }
}

fn bytes(key: &PublicKey) -> Vec<u8> {
    key.to_bytes().unwrap_or_default()
}

/// The public half of a key file, which can be read without its passphrase: from the file, which may be a public key
/// itself, or the `.pub` beside it, which may be all there is.
pub(crate) fn public_key(path: &Path) -> Option<PublicKey> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    if let Ok(key) = PrivateKey::from_openssh(&text) {
        return Some(key.public_key().clone());
    }
    PublicKey::from_openssh(text.trim()).or_else(|_| PublicKey::read_openssh_file(beside(path))).ok()
}

fn beside(path: &Path) -> PathBuf {
    let mut beside = path.as_os_str().to_os_string();
    beside.push(".pub");
    beside.into()
}

fn is_public(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| PublicKey::from_openssh(text.trim()).is_ok())
}

fn is_encrypted(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    match PrivateKey::from_openssh(&text) {
        Ok(key) => key.is_encrypted(),
        // The older PEM kinds say so in their header.
        Err(_) => text.contains("ENCRYPTED"),
    }
}

/// The command's channel.
struct Channel {
    host: String,
    said: Said,
    learnt: Arc<Learnt>,
    exit: Mutex<Option<u32>>,
    end: Notify,
    ended: AtomicBool,
}

impl Running for Channel {
    fn end(&self) {
        // Kept for a task that isn't waiting right now.
        self.end.notify_one();
    }

    fn failure(&self) -> UserError {
        let host = self.host.clone();
        let said = self.said.text();
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty()).map(String::from);
        if let Some(code) = self.exit_code() {
            return UserError::SshFailed {
                host,
                detail: last.unwrap_or_else(|| tf("ssh.detailExitCode", &[("code", &code)])),
            };
        }
        match take(&self.learnt.ended) {
            Some(detail) => UserError::SshUnreachable { host, detail },
            None => UserError::SshFailed { host, detail: last.unwrap_or_else(|| t("ssh.detailEnded")) },
        }
    }

    fn said(&self) -> String {
        self.said.text()
    }

    fn exit_code(&self) -> Option<u32> {
        // The exit code comes with the end of the channel, a moment after the output's.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.ended.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        *self.exit.lock().unwrap_or_else(|p| p.into_inner())
    }
}

struct Input {
    channel: russh::ChannelWriteHalf<client::Msg>,
    /// Closed once the channel is: `russh` leaves a write waiting for room when the connection breaks.
    gone: watch::Receiver<()>,
}

impl Input {
    /// Runs to the end, or the channel's, from a thread that isn't the runtime's.
    fn wait<T>(&self, work: impl Future<Output = Result<T, russh::Error>>) -> std::io::Result<T> {
        let mut gone = self.gone.clone();
        let broken = |why: String| std::io::Error::new(std::io::ErrorKind::BrokenPipe, why);
        runtime()?.block_on(async {
            tokio::select! {
                done = work => done.map_err(|err| broken(err.to_string())),
                _ = gone.changed() => Err(broken(t("ssh.detailEnded"))),
            }
        })
    }
}

impl Write for Input {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        // Waits while the server has no room for more.
        let bytes = &bytes[..bytes.len().min(256 * 1024)];
        self.wait(self.channel.data_bytes(bytes.to_vec()))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let _ = self.wait(self.channel.eof());
    }
}

struct Output {
    chunks: mpsc::Receiver<Vec<u8>>,
    rest: Vec<u8>,
    at: usize,
}

impl Read for Output {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.rest.len() {
            match self.chunks.blocking_recv() {
                Some(chunk) => (self.rest, self.at) = (chunk, 0),
                None => return Ok(0),
            }
        }
        let n = buffer.len().min(self.rest.len() - self.at);
        buffer[..n].copy_from_slice(&self.rest[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ask, Cancel, Mode, Target};
    use russh::server::{self, Auth};

    /// Wants a password and then a code; or goes away as soon as it is given a password, or once signed in.
    #[derive(Clone, Copy, PartialEq)]
    enum Wants {
        PasswordAndCode,
        GoneAtPassword,
        /// Goes away before anything is asked of the user.
        GoneAtOnce,
        GoneOnceIn,
        NoMore,
        /// Takes any key, once it is signed with, or a code.
        KeyOrCode,
        /// Lets anybody in, reads nothing they send and is gone after a moment.
        Deaf,
    }

    struct Door(Wants);

    fn next(method: MethodKind) -> Auth {
        let methods = Some(MethodSet::from(&[method][..]));
        Auth::Reject { proceed_with_methods: methods, partial_success: true }
    }

    impl server::Handler for Door {
        type Error = russh::Error;

        async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
            match self.0 {
                Wants::GoneAtOnce => Err(russh::Error::Disconnect),
                _ => Ok(Auth::reject()),
            }
        }

        async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, Self::Error> {
            match self.0 {
                Wants::GoneAtPassword | Wants::GoneAtOnce => Err(russh::Error::Disconnect),
                Wants::NoMore => {
                    Ok(Auth::Reject { proceed_with_methods: Some(MethodSet::empty()), partial_success: false })
                }
                Wants::GoneOnceIn | Wants::KeyOrCode | Wants::Deaf => Ok(Auth::Accept),
                Wants::PasswordAndCode if password == "hunter2" => Ok(next(MethodKind::KeyboardInteractive)),
                Wants::PasswordAndCode => Ok(Auth::reject()),
            }
        }

        async fn auth_keyboard_interactive<'a>(
            &'a mut self,
            _: &str,
            _: &str,
            response: Option<server::Response<'a>>,
        ) -> Result<Auth, Self::Error> {
            if self.0 == Wants::Deaf {
                return Ok(Auth::Accept);
            }
            match response.and_then(|mut r| r.next()) {
                None => Ok(Auth::Partial {
                    name: "".into(),
                    instructions: "".into(),
                    prompts: vec![("Code:".into(), true)].into(),
                }),
                Some(code) if &code[..] == b"123456" => Ok(Auth::Accept),
                Some(_) => Ok(Auth::reject()),
            }
        }

        async fn channel_open_session(
            &mut self,
            _: russh::Channel<server::Msg>,
            reply: server::ChannelOpenHandle,
            _: &mut server::Session,
        ) -> Result<(), Self::Error> {
            if self.0 == Wants::GoneOnceIn {
                return Err(russh::Error::Disconnect);
            }
            reply.accept().await;
            Ok(())
        }

        async fn data(&mut self, _: russh::ChannelId, _: &[u8], _: &mut server::Session) -> Result<(), Self::Error> {
            std::future::pending().await
        }
    }

    /// Serves one connection, and gives the host as its config would.
    fn serve(wants: Wants, more: &str) -> Resolved {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let key = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7; 32]);
        let mut config = server::Config::default();
        config.keys = vec![key.into()];
        config.methods = MethodSet::from(match wants {
            Wants::KeyOrCode => &[MethodKind::PublicKey, MethodKind::KeyboardInteractive][..],
            Wants::Deaf => &[MethodKind::KeyboardInteractive][..],
            _ => &[MethodKind::Password][..],
        });
        config.auth_rejection_time = Duration::ZERO;
        runtime().unwrap().spawn(async move {
            let (socket, _) = tokio::net::TcpListener::from_std(listener).unwrap().accept().await.unwrap();
            if let Ok((_handle, session)) = server::start_stream(Arc::new(config), socket, Door(wants)).await {
                let long = Duration::from_secs(if wants == Wants::Deaf { 2 } else { 60 });
                let _ = tokio::time::timeout(long, session).await;
            }
        });
        let printed = format!(
            "{more}hostname 127.0.0.1\nport {port}\nuser me\nidentityfile /no/such/key\nidentityagent none\n\
             stricthostkeychecking accept-new\nuserknownhostsfile none\nglobalknownhostsfile none\n"
        );
        Resolved::read(&Target::parse("box").unwrap(), &printed)
    }

    /// Answers everything, or closes every dialog; notes what was asked.
    struct User {
        closes: bool,
        asked: Mutex<Vec<Kind>>,
    }

    impl Ask for User {
        fn ask(&self, question: Question, _: &Cancel) -> Answer {
            self.asked.lock().unwrap().push(question.kind);
            if self.closes {
                return Answer::Cancelled;
            }
            Answer::Text(if question.kind == Kind::Code { "123456" } else { "hunter2" }.into())
        }
    }

    fn outcome(wants: Wants) -> Result<(), &'static str> {
        visit(wants, "", false).0.map(|_| ())
    }

    /// Connects with `more` in the config, as a user who answers or one who `closes` the dialogs: how it went, and
    /// what was asked.
    fn visit(wants: Wants, more: &str, closes: bool) -> (Result<Connection, &'static str>, Vec<Kind>) {
        let user = Arc::new(User { closes, asked: Mutex::default() });
        let request = Request {
            target: Target::parse("box").unwrap(),
            name: "Box".into(),
            mode: Mode::Builtin,
            config: None,
            command: "true".into(),
            ask: user.clone(),
            cancel: Cancel::default(),
            log: None,
            askpass: None,
        };
        let made = connect(&request, &serve(wants, more)).map_err(|failed| failed.error.code());
        let asked = user.asked.lock().unwrap().clone();
        (made, asked)
    }

    /// A connection that breaks while the server takes no more ends the write waiting for room, and closing the input.
    #[test]
    fn a_write_ends_with_the_connection() {
        let connection = visit(Wants::Deaf, "", false).0.unwrap();
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Connection { mut input, output: _output, handle: _handle } = connection;
            let written = input.write_all(&vec![0; 32 << 20]);
            drop(input);
            let _ = done.send(written.is_err());
        });
        assert_eq!(ended.recv_timeout(Duration::from_secs(20)), Ok(true), "the write never ended");
    }

    #[test]
    fn says_that_a_connection_ended_in_words() {
        let cut = russh::Error::IO(std::io::ErrorKind::UnexpectedEof.into());
        assert_eq!([why(&cut), why(&russh::Error::Disconnect)], [t("ssh.detailEnded"), t("ssh.detailEnded")]);
        assert_eq!(why(&russh::Error::KeepaliveTimeout), t("ssh.detailTimedOut"));
    }

    /// Closing one dialog gives the connection up: no next key, and no code either.
    #[test]
    fn closing_a_dialog_asks_nothing_more() {
        let dir = tempfile::tempdir().unwrap();
        let mut more = String::new();
        for name in ["one", "two"] {
            let path = dir.path().join(name);
            let mut keygen = std::process::Command::new("ssh-keygen");
            keygen.args(["-q", "-t", "ed25519", "-N", "open sesame", "-f"]).arg(&path);
            if !keygen.status().is_ok_and(|status| status.success()) {
                eprintln!("skipped: no ssh-keygen");
                return;
            }
            more.push_str(&format!("identityfile {}\n", path.display()));
        }
        let (made, asked) = visit(Wants::KeyOrCode, &more, true);
        assert_eq!((made.err(), asked), (Some("cancelled"), vec![Kind::Passphrase]));
    }

    /// Under an alias only the alias counts, as in OpenSSH; without one, a port of its own also takes the key known
    /// for the plain name.
    #[test]
    fn a_key_known_for_the_address_says_nothing_about_an_alias() {
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known_hosts");
        let key = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7; 32]);
        let key = PrivateKey::from(key).public_key().to_openssh().unwrap();
        std::fs::write(&known, format!("127.0.0.1 {key}\n")).unwrap();
        let config = format!("stricthostkeychecking ask\nuserknownhostsfile {}\n", known.display());
        let trusts = |more: &str| visit(Wants::PasswordAndCode, &format!("{config}{more}"), true).1;
        assert_eq!(trusts(""), [Kind::Password]);
        assert_eq!(trusts("hostkeyalias db1\n"), [Kind::HostKey]);
    }

    #[test]
    fn signs_in_with_a_password_and_then_a_code() {
        assert_eq!(outcome(Wants::PasswordAndCode), Ok(()));
    }

    /// A connection that breaks while signing in is tried again, unlike a sign-in that was refused.
    /// The system's `ssh` would only wait for the same network again (docs/design/ssh-host.md).
    #[test]
    fn a_connection_lost_while_signing_in_isnt_tried_the_other_way() {
        let tried = |wants| {
            let request = Request {
                target: Target::parse("box").unwrap(),
                name: "Box".into(),
                mode: Mode::Auto,
                config: None,
                command: "true".into(),
                ask: Arc::new(crate::Nobody),
                cancel: Cancel::default(),
                log: None,
                askpass: None,
            };
            connect(&request, &serve(wants, "")).map_err(|failed| (failed.error.code(), failed.try_system)).err()
        };
        assert_eq!(tried(Wants::GoneAtOnce), Some(("sshUnreachable", false)));
        assert_eq!(tried(Wants::NoMore), Some(("sshSignInNeeded", false)));
    }

    /// An app started from the Dock learns what the login shell sets later, which isn't in its own environment.
    #[cfg(unix)]
    #[test]
    fn finds_the_agent_the_login_shell_names() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("agent");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        duolo_core::process::set_shell_env(None, vec![("DUOLO_TEST_AGENT".into(), socket.into())], Vec::new());
        let resolved = Resolved::read(&Target::parse("box").unwrap(), "identityagent $DUOLO_TEST_AGENT\n");
        assert!(runtime().unwrap().block_on(agent(&resolved)).is_some());
    }

    #[test]
    fn tells_a_broken_connection_from_a_refusal() {
        assert_eq!(outcome(Wants::GoneAtPassword), Err("sshUnreachable"));
        assert_eq!(outcome(Wants::GoneOnceIn), Err("sshUnreachable"));
        assert_eq!(outcome(Wants::NoMore), Err("sshRefused"));
    }
}
