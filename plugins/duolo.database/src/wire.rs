//! What goes between the PostgreSQL client and its connection (inside TLS): GaussDB's way of signing in, a limit to the
//! size of a row, and one to the time all of it takes. The client takes in a whole row before it hands out any of it,
//! however large, and once connected waits for a server that says nothing for ever.
use std::cell::Cell;
use std::error::Error;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};

use postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use postgres_native_tls::MakeTlsConnector;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::time::{sleep_until, timeout_at, Instant, Sleep};

use super::gauss::Session;
use super::{row_too_large, timed_out, Refusal, MAX_ROW, NO_TLS, TIMEOUT};

type Failure = Box<dyn Error + Send + Sync>;

/// Asks a PostgreSQL server for TLS.
const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];

fn late() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, Refusal(timed_out(TIMEOUT)))
}

/// Where the PostgreSQL client would start TLS: with a connector it does, having asked the server for it; without, the
/// connection stays as it is.
#[derive(Clone)]
pub(super) struct Connector {
    pub tls: Option<MakeTlsConnector>,
    /// Sign in as GaussDB wants it.
    pub gauss: bool,
    /// Nothing is waited for after this.
    pub until: std::time::Instant,
}

impl<S> MakeTlsConnect<S> for Connector
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = Rows;
    type TlsConnect = Connect<S>;
    type Error = native_tls::Error;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Connect<S>, native_tls::Error> {
        let tls = self.tls.as_mut().map(|c| MakeTlsConnect::<S>::make_tls_connect(c, domain)).transpose()?;
        Ok(Connect { tls, gauss: self.gauss, until: self.until.into() })
    }
}

pub(super) struct Connect<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    tls: Option<<MakeTlsConnector as MakeTlsConnect<S>>::TlsConnect>,
    gauss: bool,
    until: Instant,
}

impl<S> TlsConnect<S> for Connect<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = Rows;
    type Error = Failure;
    type Future = Pin<Box<dyn Future<Output = Result<Rows, Failure>> + Send>>;

    fn connect(self, mut stream: S) -> Self::Future {
        Box::pin(async move {
            let (inner, binding): (Box<dyn Transport>, _) = match self.tls {
                Some(tls) => {
                    let start = async {
                        stream.write_all(&SSL_REQUEST).await?;
                        if stream.read_u8().await? != b'S' {
                            return Err(NO_TLS.into());
                        }
                        Ok::<_, Failure>(tls.connect(stream).await?)
                    };
                    let stream = timeout_at(self.until, start).await.map_err(|_| late())??;
                    let binding = stream.channel_binding();
                    (Box::new(stream), binding)
                }
                None => (Box::new(stream), ChannelBinding::none()),
            };
            Ok(if self.gauss {
                Rows::over(Box::new(Session::over(inner)), ChannelBinding::none(), self.until)
            } else {
                Rows::over(inner, binding, self.until)
            })
        })
    }
}

pub(super) trait Transport: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Transport for T {}

/// Ends the connection when the server begins to send a row larger than [`MAX_ROW`], or when time is up.
pub(super) struct Rows {
    inner: Box<dyn Transport>,
    /// Asked for once, on signing in.
    binding: Cell<Option<ChannelBinding>>,
    /// The kind and length each message begins with, as far as they are here.
    head: Vec<u8>,
    /// What is still to come of the current message.
    left: usize,
    /// Nothing goes through any more. The client would read on otherwise, to undo the transaction.
    closed: bool,
    until: Pin<Box<Sleep>>,
}

impl Rows {
    fn over(inner: Box<dyn Transport>, binding: ChannelBinding, until: Instant) -> Self {
        Self {
            inner,
            binding: Cell::new(Some(binding)),
            head: Vec::with_capacity(5),
            left: 0,
            closed: false,
            until: Box::pin(sleep_until(until)),
        }
    }

    fn follow(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let part = if self.left > 0 { self.left } else { 5 - self.head.len() }.min(bytes.len());
            let (now, rest) = bytes.split_at(part);
            bytes = rest;
            if self.left > 0 {
                self.left -= part;
                continue;
            }
            self.head.extend_from_slice(now);
            if let [kind, a, b, c, d] = self.head[..] {
                // The length counts itself.
                self.left = (u32::from_be_bytes([a, b, c, d]) as usize).saturating_sub(4);
                self.head.clear();
                if kind == b'D' && self.left > MAX_ROW {
                    self.closed = true;
                    return Err(io::Error::other(row_too_large()));
                }
            }
        }
        Ok(())
    }
}

impl AsyncRead for Rows {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.closed {
            return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
        }
        let before = buf.filled().len();
        if Pin::new(&mut self.inner).poll_read(cx, buf)?.is_pending() {
            ready!(self.until.as_mut().poll(cx));
            self.closed = true;
            return Poll::Ready(Err(late()));
        }
        Poll::Ready(self.follow(&buf.filled()[before..]))
    }
}

impl AsyncWrite for Rows {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        if self.closed {
            return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
        }
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl TlsStream for Rows {
    fn channel_binding(&self) -> ChannelBinding {
        self.binding.take().unwrap_or_else(ChannelBinding::none)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_a_row_too_large_ends_the_connection() {
        let message = |kind: u8, len: usize| {
            let mut out = vec![kind];
            out.extend((len as u32 + 4).to_be_bytes());
            out
        };
        let mut sent = message(b'Z', 1);
        sent.push(b'I');
        sent.extend(message(b'D', 3));
        sent.extend(b"D\xff\xff");
        sent.extend(message(b'D', MAX_ROW + 1));
        // In pieces of every size, as a network may deliver it.
        for size in 1..sent.len() {
            let mut rows = Rows::over(Box::new(tokio::io::empty()), ChannelBinding::none(), Instant::now());
            let failed: Vec<_> = sent.chunks(size).map(|piece| rows.follow(piece).is_err()).collect();
            assert_eq!(failed.iter().position(|f| *f), Some(failed.len() - 1), "{size}");
        }
    }
}
