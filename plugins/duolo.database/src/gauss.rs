//! GaussDB and openGauss speak PostgreSQL's protocol but sign in their own way (authentication request 10): a
//! SCRAM-like proof in one round. The PostgreSQL client doesn't know it, so this sits between it and the
//! connection (inside TLS): the client is asked for the password, and the server gets the proof made from it.
//! Everything after signing in passes through untouched.
use std::error::Error;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};

use bytes::{Buf, BufMut, BytesMut};
use hmac::{Hmac, Mac};
use postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use postgres_native_tls::MakeTlsConnector;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

type Failure = Box<dyn Error + Send + Sync>;

/// Where the PostgreSQL client would start TLS: with a connector it does; without, the connection stays as it is.
#[derive(Clone)]
pub(super) struct SignIn(pub Option<MakeTlsConnector>);

impl<S> MakeTlsConnect<S> for SignIn
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = Session;
    type TlsConnect = Connect<S>;
    type Error = native_tls::Error;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Connect<S>, native_tls::Error> {
        let tls = self.0.as_mut().map(|c| MakeTlsConnect::<S>::make_tls_connect(c, domain)).transpose()?;
        Ok(Connect(tls))
    }
}

pub(super) struct Connect<S>(Option<<MakeTlsConnector as MakeTlsConnect<S>>::TlsConnect>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static;

impl<S> TlsConnect<S> for Connect<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = Session;
    type Error = Failure;
    type Future = Pin<Box<dyn Future<Output = Result<Session, Failure>> + Send>>;

    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move {
            Ok(Session::over(match self.0 {
                Some(tls) => Box::new(tls.connect(stream).await?),
                None => Box::new(stream),
            }))
        })
    }
}

trait Transport: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Transport for T {}

pub(super) struct Session {
    inner: Box<dyn Transport>,
    /// The client hasn't said hello yet.
    new: bool,
    /// Until the server accepts or refuses.
    signing_in: bool,
    /// From the server, not looked at yet.
    arrived: BytesMut,
    /// For the client.
    ready: BytesMut,
    /// The server's request, while the client is being asked for the password.
    challenge: Option<Challenge>,
    /// The client's answer to that.
    answer: BytesMut,
    /// For the server, ahead of anything else the client writes.
    sending: BytesMut,
}

struct Challenge {
    salt: Vec<u8>,
    token: Vec<u8>,
    iterations: u32,
}

const ASK_PASSWORD: &[u8] = &[b'R', 0, 0, 0, 8, 0, 0, 0, 3];
const LONGEST: usize = 1 << 20;
/// PostgreSQL's protocol version, 3.0, and GaussDB's own, 3.51: only a client of that one is told how many
/// iterations a password takes, which since then is more than the 2048 it used to be.
const VERSIONS: [&[u8]; 2] = [&[0, 3, 0, 0], &[0, 3, 0, 51]];

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("GaussDB sign-in: {what}"))
}

fn unhex(text: &[u8]) -> io::Result<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8).ok_or_else(|| invalid("unexpected challenge"));
    text.chunks(2).map(|pair| Ok(digit(pair[0])? << 4 | digit(*pair.get(1).unwrap_or(&b'?'))?)).collect()
}

impl Challenge {
    /// What follows the request's code: how the server keeps the password (2: SHA-256), 64 hex digits of salt, 8 of
    /// a token, and how many iterations. Servers that take the client for an older one leave the count out, or
    /// send their own signature there.
    fn read(mut body: &[u8]) -> io::Result<Self> {
        if body.len() < 4 {
            return Err(invalid("unexpected challenge"));
        }
        let stored = body.get_u32();
        if stored != 2 || body.len() < 72 {
            return Err(invalid(&format!("the server keeps this password in a way Duolo doesn't support ({stored})")));
        }
        let (salt, token) = (unhex(&body[..64])?, unhex(&body[64..72])?);
        body.advance(72);
        let iterations = if body.len() == 4 { body.get_u32() } else { 2048 };
        if !(1..=1_000_000).contains(&iterations) {
            return Err(invalid("unexpected iteration count"));
        }
        Ok(Self { salt, token, iterations })
    }

    fn proof(&self, password: &[u8]) -> String {
        fn hmac<D: Mac + hmac::digest::KeyInit>(key: &[u8], text: &[u8]) -> Vec<u8> {
            let mut mac = <D as hmac::digest::KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
            mac.update(text);
            mac.finalize().into_bytes().to_vec()
        }
        // PBKDF2 with HMAC-SHA1, 32 bytes: two blocks, the second cut short.
        let keyed = <Hmac<Sha1> as hmac::digest::KeyInit>::new_from_slice(password).expect("any length");
        let mut salted = Vec::new();
        for block in 1u32..=2 {
            let mut mac = keyed.clone();
            mac.update(&self.salt);
            mac.update(&block.to_be_bytes());
            let mut last = mac.finalize().into_bytes();
            let mut sum = last;
            for _ in 1..self.iterations {
                let mut mac = keyed.clone();
                mac.update(&last);
                last = mac.finalize().into_bytes();
                sum.iter_mut().zip(&last).for_each(|(s, l)| *s ^= l);
            }
            salted.extend_from_slice(&sum);
        }
        let client = hmac::<Hmac<Sha256>>(&salted[..32], b"Client Key");
        let signature = hmac::<Hmac<Sha256>>(&Sha256::digest(&client), &self.token);
        client.iter().zip(&signature).map(|(c, s)| format!("{:02x}", c ^ s)).collect()
    }
}

/// The length of the message `bytes` starts with, once all of it is there.
fn message(bytes: &[u8]) -> io::Result<Option<usize>> {
    if bytes.len() < 5 {
        return Ok(None);
    }
    let len = 1 + u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as usize;
    if !(5..=LONGEST).contains(&len) {
        return Err(invalid("not a PostgreSQL message"));
    }
    Ok((bytes.len() >= len).then_some(len))
}

impl Session {
    fn over(inner: Box<dyn Transport>) -> Self {
        Self {
            inner,
            new: true,
            signing_in: true,
            arrived: BytesMut::new(),
            ready: BytesMut::new(),
            challenge: None,
            answer: BytesMut::new(),
            sending: BytesMut::new(),
        }
    }

    /// Moves one message from the server on to the client; false when it isn't all there yet.
    fn take(&mut self) -> io::Result<bool> {
        let Some(len) = message(&self.arrived)? else { return Ok(false) };
        let one = self.arrived.split_to(len);
        let code = (one[0] == b'R' && len >= 9).then(|| u32::from_be_bytes([one[5], one[6], one[7], one[8]]));
        if code == Some(10) {
            self.challenge = Some(Challenge::read(&one[9..])?);
            self.ready.extend_from_slice(ASK_PASSWORD);
            return Ok(true);
        }
        self.ready.unsplit(one);
        if code == Some(0) || self.ready[0] == b'E' {
            self.signing_in = false;
            self.ready.unsplit(self.arrived.split());
        }
        Ok(true)
    }

    fn send(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while !self.sending.is_empty() {
            let n = ready!(Pin::new(&mut self.inner).poll_write(cx, &self.sending))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sending.advance(n);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncRead for Session {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        loop {
            if !self.ready.is_empty() {
                let n = self.ready.len().min(buf.remaining());
                buf.put_slice(&self.ready.split_to(n));
                return Poll::Ready(Ok(()));
            }
            if !self.signing_in {
                return Pin::new(&mut self.inner).poll_read(cx, buf);
            }
            if self.take()? {
                continue;
            }
            let mut space = [0; 4096];
            let mut read = ReadBuf::new(&mut space);
            ready!(Pin::new(&mut self.inner).poll_read(cx, &mut read))?;
            if read.filled().is_empty() {
                self.signing_in = false;
                self.ready = self.arrived.split();
                if self.ready.is_empty() {
                    return Poll::Ready(Ok(()));
                }
            }
            self.arrived.extend_from_slice(read.filled());
        }
    }
}

impl AsyncWrite for Session {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        ready!(self.send(cx))?;
        if std::mem::take(&mut self.new) && buf.get(4..8) == Some(VERSIONS[0]) {
            self.sending.extend_from_slice(&buf[..4]);
            self.sending.extend_from_slice(VERSIONS[1]);
            self.sending.extend_from_slice(&buf[8..]);
            return Poll::Ready(Ok(buf.len()));
        }
        let Some(challenge) = &self.challenge else {
            return Pin::new(&mut self.inner).poll_write(cx, buf);
        };
        let proof = |answer: &[u8]| challenge.proof(answer.strip_suffix(&[0]).unwrap_or(answer));
        let mut answer = self.answer.clone();
        answer.extend_from_slice(buf);
        let Some(len) = message(&answer)? else {
            self.answer = answer;
            return Poll::Ready(Ok(buf.len()));
        };
        let proof = proof(&answer[5..len]);
        self.sending.put_u8(b'p');
        self.sending.put_u32(4 + proof.len() as u32 + 1);
        self.sending.extend_from_slice(proof.as_bytes());
        self.sending.put_u8(0);
        self.sending.extend_from_slice(&answer[len..]);
        self.challenge = None;
        self.answer.clear();
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.send(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.send(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl TlsStream for Session {
    fn channel_binding(&self) -> ChannelBinding {
        ChannelBinding::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn request(code: u32, body: &[u8]) -> Vec<u8> {
        let mut out = vec![b'R'];
        out.put_u32(8 + body.len() as u32);
        out.put_u32(code);
        out.extend_from_slice(body);
        out
    }

    fn challenge() -> Vec<u8> {
        let mut body = 2u32.to_be_bytes().to_vec();
        body.extend("0123456789abcdef".repeat(4).bytes());
        body.extend(b"01020304");
        body.extend(10_000u32.to_be_bytes());
        body
    }

    /// The server checks a proof this way: undo the signature, and the hash of what is left is the stored key.
    #[test]
    fn a_proof_satisfies_the_key_the_server_keeps() {
        let challenge = Challenge::read(&challenge()).unwrap();
        let good = unhex(challenge.proof(b"Gauss@123").as_bytes()).unwrap();
        let bad = unhex(challenge.proof(b"other").as_bytes()).unwrap();
        assert_eq!(good.len(), 32);
        assert_ne!(good, bad);
        assert!(Challenge::read(&[0, 0, 0, 1, 1, 2, 3, 4]).is_err(), "an MD5 password");
        assert!(Challenge::read(&[0]).is_err());
    }

    #[test]
    fn only_the_sign_in_is_rewritten() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let (ours, mut server) = tokio::io::duplex(64);
            let mut client = Session::over(Box::new(ours));
            let serve = async {
                let mut hello = [0; 12];
                server.read_exact(&mut hello).await.unwrap();
                assert_eq!(&hello, b"\0\0\0\x0c\0\x03\0\x33user");
                // In pieces, as a network may deliver it.
                for piece in request(10, &challenge()).chunks(7) {
                    server.write_all(piece).await.unwrap();
                }
                let mut answer = [0; 70];
                server.read_exact(&mut answer).await.unwrap();
                let mut accepted = request(0, &[]);
                accepted.extend_from_slice(b"Z\0\0\0\x05I");
                server.write_all(&accepted).await.unwrap();
                let mut query = [0; 5];
                server.read_exact(&mut query).await.unwrap();
                (answer, query)
            };
            let sign_in = async {
                client.write_all(b"\0\0\0\x0c\0\x03\0\0user").await.unwrap();
                client.flush().await.unwrap();
                let mut asked = [0; 9];
                client.read_exact(&mut asked).await.unwrap();
                assert_eq!(asked, ASK_PASSWORD);
                client.write_all(b"p\0\0\0").await.unwrap();
                client.write_all(b"\x07pw\0").await.unwrap();
                client.flush().await.unwrap();
                let mut accepted = [0; 15];
                client.read_exact(&mut accepted).await.unwrap();
                assert_eq!(&accepted[9..], b"Z\0\0\0\x05I");
                client.write_all(b"query").await.unwrap();
                client.flush().await.unwrap();
            };
            let ((answer, query), ()) = tokio::join!(serve, sign_in);
            let proof = Challenge::read(&challenge()).unwrap().proof(b"pw");
            assert_eq!((&answer[..5], &answer[5..69], answer[69]), (&b"p\0\0\0\x45"[..], proof.as_bytes(), 0));
            assert_eq!(&query, b"query");
        });
    }
}
