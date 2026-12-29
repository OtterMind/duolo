//! Connecting to a server whose name stands for several addresses, as with IPv6 beside IPv4. Trying them strictly in
//! turn spends all the time there is on a first one that never answers, and the one that works isn't reached.

use std::io::{Error, ErrorKind, Result};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use tokio::net::{lookup_host, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;

/// How long an address is tried alone before the next one is tried beside it.
const HEAD_START: Duration = Duration::from_millis(250);

/// The addresses of `host`, in the system's order.
pub(crate) async fn addresses(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let mut found: Vec<SocketAddr> = Vec::new();
    for address in lookup_host((host.trim().trim_matches(['[', ']']), port)).await? {
        if !found.contains(&address) {
            found.push(address);
        }
    }
    Ok(found)
}

/// A connection to the first of `addresses` that answers.
pub(crate) async fn first(addresses: Vec<SocketAddr>) -> Result<TcpStream> {
    let mut left = addresses.into_iter();
    let mut trying = JoinSet::new();
    let mut failed = Error::new(ErrorKind::NotFound, "the host has no address");
    loop {
        match left.next() {
            Some(address) => drop(trying.spawn(TcpStream::connect(address))),
            None if trying.is_empty() => return Err(failed),
            None => {}
        }
        let done = if left.len() == 0 {
            trying.join_next().await
        } else {
            match timeout(HEAD_START, trying.join_next()).await {
                Ok(done) => done,
                Err(_) => continue,
            }
        };
        match done {
            Some(Ok(Ok(tcp))) => return Ok(tcp),
            Some(Ok(Err(e))) => failed = e,
            Some(Err(_)) | None => {}
        }
    }
}

pub(crate) async fn dial(host: &str, port: u16) -> Result<TcpStream> {
    first(addresses(host, port).await?).await
}

/// The address of `host` to give a driver that would try them in turn: of several, the first that answers. `None` leaves
/// it to the driver.
pub(crate) async fn pick(host: &str, port: u16) -> Result<Option<IpAddr>> {
    let found = addresses(host, port).await?;
    // Nothing to choose then: MySQL counts connections that end before signing in.
    if found.iter().all(|a| a.ip().is_loopback()) {
        return Ok(None);
    }
    let answers = match found[..] {
        [only] => only,
        _ => first(found).await?.peer_addr()?,
    };
    // A link-local address is nothing without its network card, which drivers take no number of.
    Ok(Some(answers).filter(|a| !matches!(a, SocketAddr::V6(a) if a.scope_id() != 0)).map(|a| a.ip()))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[tokio::test]
    async fn an_address_that_never_answers_holds_nothing_up() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = server.local_addr().unwrap();
        // Kept for documentation (RFC 5737): nobody is there.
        let silent: SocketAddr = "192.0.2.1:3306".parse().unwrap();
        let begun = Instant::now();
        let tcp = first(vec![silent, good]).await.unwrap();
        assert_eq!(tcp.peer_addr().unwrap(), good);
        assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
    }

    #[tokio::test]
    async fn a_driver_is_given_an_address_unless_there_is_nothing_to_choose() {
        // One address isn't tried first: it needn't answer.
        assert_eq!(pick("192.0.2.1", 5432).await.unwrap(), Some("192.0.2.1".parse().unwrap()));
        assert_eq!(pick("localhost", 5432).await.unwrap(), None);
    }

    #[tokio::test]
    async fn tells_why_when_no_address_works() {
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
        assert_eq!(first(vec![closed, closed]).await.unwrap_err().kind(), ErrorKind::ConnectionRefused);
        assert_eq!(first(vec![]).await.unwrap_err().kind(), ErrorKind::NotFound);
    }
}
