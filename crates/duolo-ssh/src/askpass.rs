//! How the system's `ssh` asks the user: it runs the program in `SSH_ASKPASS` with the question and reads the answer
//! from its output. That program is Duolo itself, which passes the question to the Duolo that started `ssh`, over a
//! loopback connection only that `ssh` was given the word for.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::ask::Asked;
use crate::{Answer, Cancel, Kind, Question};

const ADDRESS: &str = "DUOLO_ASKPASS";
const WORD: &str = "DUOLO_ASKPASS_WORD";
/// Set by `ssh` to what kind of question it is: `none` is a notice it takes back by ending this program.
const PROMPT: &str = "SSH_ASKPASS_PROMPT";
/// The most a question may be.
const QUESTION_MAX: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
struct Asking {
    word: String,
    text: String,
    #[serde(default)]
    notice: bool,
}

#[derive(Serialize, Deserialize)]
struct Answering {
    answer: Option<String>,
}

/// In the program `ssh` runs to ask: asks, prints the answer and gives the exit code to end with. `None` in any other
/// run of the program. To be called first thing.
pub fn run_if_asked() -> Option<i32> {
    let address = std::env::var(ADDRESS).ok()?;
    let word = std::env::var(WORD).ok()?;
    let text = std::env::args().nth(1).unwrap_or_default();
    let notice = std::env::var(PROMPT).is_ok_and(|kind| kind == "none");
    let answer = || -> std::io::Result<Option<String>> {
        let mut stream = TcpStream::connect(address)?;
        let mut line = serde_json::to_vec(&Asking { word, text, notice })?;
        line.push(b'\n');
        stream.write_all(&line)?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        Ok(serde_json::from_str::<Answering>(&answer)?.answer)
    };
    Some(match answer() {
        Ok(Some(answer)) => {
            println!("{answer}");
            0
        }
        _ => 1,
    })
}

/// Answers the questions of one `ssh`, until dropped.
#[derive(Debug)]
pub(crate) struct Server {
    port: u16,
    word: String,
    ended: Arc<AtomicBool>,
}

impl Server {
    pub fn start(asked: Asked) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut word = [0; 32];
        OsRng.fill_bytes(&mut word);
        let word = base64::engine::general_purpose::STANDARD.encode(word);
        let ended = Arc::new(AtomicBool::new(false));
        let server = Self { port: listener.local_addr()?.port(), word: word.clone(), ended: ended.clone() };
        thread::spawn(move || {
            let mut last = None;
            for stream in listener.incoming() {
                if ended.load(Ordering::SeqCst) {
                    return;
                }
                // One at a time, as `ssh` asks.
                if let Ok(stream) = stream {
                    let _ = answer(stream, &word, &asked, &mut last);
                }
            }
        });
        Ok(server)
    }

    /// Makes `ssh` ask through `program`.
    pub fn set(&self, cmd: &mut Command, program: &Path) {
        cmd.env("SSH_ASKPASS", program).env("SSH_ASKPASS_REQUIRE", "force");
        cmd.env(ADDRESS, format!("127.0.0.1:{}", self.port)).env(WORD, &self.word);
        // Before OpenSSH 8.4 there is no `SSH_ASKPASS_REQUIRE`: it asks this way when it has no terminal and a display.
        if std::env::var_os("DISPLAY").is_none() {
            cmd.env("DISPLAY", ":0");
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_secs(1));
    }
}

fn answer(mut stream: TcpStream, word: &str, asked: &Asked, last: &mut Option<String>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new((&stream).take(QUESTION_MAX)).read_line(&mut line)?;
    let asking: Asking = serde_json::from_str(&line)?;
    if asking.word != word {
        return Ok(());
    }
    let again = last.as_ref() == Some(&asking.text);
    let question = match asking.notice {
        true => Question { kind: Kind::Notice, detail: asking.text.trim().into(), visible: true, again: false },
        false => question(&asking.text, again),
    };
    let trust = question.kind == Kind::HostKey;
    *last = Some(asking.text);
    // `ssh` ends the program that asks once it needs no answer, and that ends this.
    let withdrawn = Cancel::default();
    let (mut gone, withdraw) = (stream.try_clone()?, withdrawn.clone());
    gone.set_read_timeout(None)?;
    thread::spawn(move || {
        let _ = gone.read(&mut [0]);
        withdraw.cancel();
    });
    let answer = match asked.ask(question, &withdrawn) {
        Answer::Text(_) if trust => Some("yes".to_string()),
        Answer::Text(text) => Some(text),
        Answer::Cancelled | Answer::Nobody => None,
    };
    stream.write_all(&serde_json::to_vec(&Answering { answer })?)?;
    // The other side reads to the end, which the copy above holds back.
    stream.shutdown(Shutdown::Write)
}

/// What `ssh` asks, by its wording (always English): only for how the dialog looks. What isn't recognized is shown
/// as `ssh` said it.
fn question(text: &str, again: bool) -> Question {
    let text = text.trim();
    let of = |kind, detail: &str| Question { kind, detail: detail.to_string(), visible: false, again };
    if text.contains("(yes/no") {
        let fingerprint = text.split_whitespace().find(|w| w.starts_with("SHA256:") || w.starts_with("MD5:"));
        return of(Kind::HostKey, fingerprint.map_or(text, |f| f.trim_end_matches('.')));
    }
    if let Some(rest) = text.strip_prefix("Enter passphrase for key '") {
        return of(Kind::Passphrase, rest.trim_end_matches([':', '\'']));
    }
    match text.strip_suffix("'s password:") {
        Some(account) if !account.contains(char::is_whitespace) => of(Kind::Password, account),
        _ => of(Kind::Code, text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows a question until it is withdrawn, or for as long as a user would look at it.
    struct Reader(std::sync::mpsc::Sender<Question>);

    impl crate::Ask for Reader {
        fn ask(&self, question: Question, withdrawn: &Cancel) -> Answer {
            let notice = question.kind == Kind::Notice;
            let _ = self.0.send(question);
            let mut looks = 0;
            while notice && !withdrawn.is_cancelled() && looks < 1000 {
                thread::sleep(Duration::from_millis(10));
                looks += 1;
            }
            match notice {
                true => Answer::Cancelled,
                false => Answer::Text("1234".into()),
            }
        }
    }

    /// "Touch your key" is a notice, gone when `ssh` ends the program showing it, and the next question gets through.
    #[test]
    fn a_notice_goes_when_ssh_takes_it_back() {
        let (tx, shown) = std::sync::mpsc::channel();
        let asked = Asked::new(Arc::new(Reader(tx)));
        let server = Server::start(asked.clone()).unwrap();
        let say = |text: &str, notice: bool| {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, server.port)).unwrap();
            let asking = Asking { word: server.word.clone(), text: text.into(), notice };
            stream.write_all(format!("{}\n", serde_json::to_string(&asking).unwrap()).as_bytes()).unwrap();
            stream
        };
        let wait = Duration::from_secs(5);
        let touch = say("Confirm user presence for key ED25519-SK SHA256:abc", true);
        assert_eq!(shown.recv_timeout(wait).unwrap().kind, Kind::Notice);
        assert!(asked.is_open());
        drop(touch);
        let mut pin = say("Enter PIN for ED25519-SK key /k/sk: ", false);
        assert_eq!(shown.recv_timeout(wait).unwrap().kind, Kind::Code);
        let mut answer = String::new();
        pin.set_read_timeout(Some(wait)).unwrap();
        pin.read_to_string(&mut answer).unwrap();
        assert_eq!(serde_json::from_str::<Answering>(&answer).unwrap().answer.as_deref(), Some("1234"));
        assert!(!Asked::was(&asked.cancelled), "the user gave nothing up");
    }

    #[test]
    fn tells_what_ssh_asks() {
        let kind = |text: &str| {
            let q = question(text, false);
            (q.kind, q.detail)
        };
        let first = "The authenticity of host 'box (10.0.0.5)' can't be established.\nED25519 key fingerprint is \
                     SHA256:abc123.\nThis key is not known by any other names.\nAre you sure you want to continue \
                     connecting (yes/no/[fingerprint])? ";
        assert_eq!(kind(first), (Kind::HostKey, "SHA256:abc123".into()));
        assert_eq!(kind("me@box's password: "), (Kind::Password, "me@box".into()));
        assert_eq!(kind("Enter passphrase for key '/k/my key': "), (Kind::Passphrase, "/k/my key".into()));
        assert_eq!(kind("(me@box) Verification code: "), (Kind::Code, "(me@box) Verification code:".into()));
    }
}
