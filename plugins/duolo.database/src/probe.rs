//! After a connection failed: how far this computer gets on the way to the server, for the log. Drivers only tell
//! that it didn't work, or that time ran out. It signs in nowhere and names no address, only what kind it is.

use std::io::Read;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::model::{Protocol, Server};

/// For each address, to connect and then to hear from the server.
const WAIT: Duration = Duration::from_secs(3);
const ADDRESSES: usize = 3;
/// PostgreSQL's, given by its folder.
const LOCAL_SOCKET: &str = "local socket";

/// What kind of host a connection names, without naming it.
pub(crate) fn host_kind(host: &str) -> &'static str {
    let host = host.trim().trim_matches(['[', ']']);
    if host.starts_with('/') {
        return LOCAL_SOCKET;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return "this computer";
    }
    host.parse().map_or("named host", address_kind)
}

fn address_kind(ip: IpAddr) -> &'static str {
    match ip {
        ip if ip.is_loopback() => "this computer",
        IpAddr::V4(ip) => match ip.octets() {
            // What proxies with a virtual network card (Clash, Surge) answer for every name.
            [198, 18 | 19, ..] => "address made up by a proxy (198.18.0.0/15)",
            [100, 64..=127, ..] => "shared address (100.64.0.0/10)",
            _ if ip.is_private() => "private address",
            _ if ip.is_link_local() => "link-local address",
            _ => "public address",
        },
        IpAddr::V6(ip) if ip.is_unique_local() => "private IPv6 address",
        IpAddr::V6(_) => "IPv6 address",
    }
}

/// Looks the host up, connects to its addresses, and for MySQL's protocol reads what the server says first: its version
/// and what it claims to support. MySQL counts a client that leaves then (`max_connect_errors`), so this runs once per
/// failed try of the user's, never by itself.
pub(crate) fn probe(s: &Server) -> String {
    let begun = Instant::now();
    let host = s.host.trim().trim_matches(['[', ']']);
    if host_kind(host) == LOCAL_SOCKET {
        return "a local socket, not tried".into();
    }
    let found: Vec<SocketAddr> = match (host, s.port).to_socket_addrs() {
        Ok(found) => found.collect(),
        Err(e) => return format!("looking up the host failed after {} ms: {}", ms(begun), io(&e)),
    };
    let speaks_first = matches!(s.driver.protocol, Protocol::Mysql | Protocol::MysqlText);
    let tried: Vec<String> = found
        .iter()
        .take(ADDRESSES)
        .map(|address| format!("{}: {}", address_kind(address.ip()), reach(address, speaks_first)))
        .collect();
    let looked_up = if host.parse::<IpAddr>().is_ok() { String::new() } else { format!("{} found; ", found.len()) };
    format!("{looked_up}{}", tried.join("; "))
}

fn reach(address: &SocketAddr, speaks_first: bool) -> String {
    let begun = Instant::now();
    let mut tcp = match TcpStream::connect_timeout(address, WAIT) {
        Ok(tcp) => tcp,
        Err(e) => return format!("no connection after {} ms, {}", ms(begun), io(&e)),
    };
    let connected = format!("connected in {} ms", ms(begun));
    if !speaks_first {
        return connected;
    }
    let begun = Instant::now();
    let said = match first_packet(&mut tcp) {
        Ok(packet) => greeting(&packet).unwrap_or_else(|| "something that isn't MySQL's protocol".into()),
        Err(e) => return format!("{connected}, but the server said nothing in {} ms, {}", ms(begun), io(&e)),
    };
    format!("{connected}, greeted after {} ms by {said}", ms(begun))
}

fn first_packet(tcp: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    tcp.set_read_timeout(Some(WAIT))?;
    let mut header = [0; 4];
    tcp.read_exact(&mut header)?;
    let length = u32::from_le_bytes([header[0], header[1], header[2], 0]) as usize;
    let mut packet = vec![0; length.min(1024)];
    tcp.read_exact(&mut packet)?;
    Ok(packet)
}

/// MySQL's `HandshakeV10`, or the error it sends instead (too many connections, a host it blocks).
fn greeting(packet: &[u8]) -> Option<String> {
    let (first, rest) = packet.split_first()?;
    if *first == 0xff {
        return Some(format!("error {}", u16::from_le_bytes([*rest.first()?, *rest.get(1)?])));
    }
    if *first != 10 {
        return None;
    }
    let end = rest.iter().position(|b| *b == 0)?;
    let version: String = String::from_utf8_lossy(&rest[..end]).chars().filter(|c| !c.is_control()).take(80).collect();
    // The connection's number, 8 bytes of the challenge and a zero.
    let rest = rest.get(end + 1 + 4 + 8 + 1..)?;
    let word = |at: usize| Some(u32::from(u16::from_le_bytes([*rest.get(at)?, *rest.get(at + 1)?])));
    let capabilities = word(0)? | word(5).unwrap_or(0) << 16;
    // The rest of the challenge is at least 13 bytes, after 10 that are reserved.
    let challenge = usize::from(rest.get(7).copied().unwrap_or(0)).saturating_sub(8).max(13);
    let plugin = rest.get(18 + challenge..).unwrap_or_default().split(|b| *b == 0).next().unwrap_or_default();
    let plugin: String = String::from_utf8_lossy(plugin).chars().filter(|c| !c.is_control()).take(40).collect();
    let has = |bit: u32| if capabilities & (1 << bit) != 0 { "yes" } else { "no" };
    Some(format!(
        "version {version}, capabilities {capabilities:#010x} (TLS {}, DEPRECATE_EOF {}), sign-in {}",
        has(11),
        has(24),
        if plugin.is_empty() { "not named" } else { &plugin },
    ))
}

fn ms(begun: Instant) -> u128 {
    begun.elapsed().as_millis()
}

/// The kind and the system's number: its words may name the address.
fn io(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => format!("{:?} (os error {code})", e.kind()),
        None => format!("{:?}", e.kind()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;

    use super::*;
    use crate::model::DRIVERS;

    fn server(host: &str, port: u16) -> Server {
        let driver = DRIVERS.iter().find(|d| d.kind == "mysql").unwrap();
        Server { driver, host: host.into(), port, database: "d".into(), user: "u".into(), tls: false, ssh: None }
    }

    /// As Aliyun's MySQL 5.6 greets.
    fn hello() -> Vec<u8> {
        let mut packet = b"\x0a5.6.16-log\0\x01\0\0\0abcdefgh\0\xff\xf7\x21\x02\0\xff\x81\x15".to_vec();
        packet.extend([0; 10]);
        packet.extend(b"abcdefghijkl\0mysql_native_password\0");
        packet
    }

    #[test]
    fn reads_what_a_server_says_first() {
        assert_eq!(
            greeting(&hello()).unwrap(),
            "version 5.6.16-log, capabilities 0x81fff7ff (TLS no, DEPRECATE_EOF yes), sign-in mysql_native_password"
        );
        assert_eq!(greeting(b"\xff\x69\x04Host blocked").unwrap(), "error 1129");
        // Whatever is cut short or of another protocol.
        for end in 0..hello().len() {
            let _ = greeting(&hello()[..end]);
        }
        assert_eq!(greeting(b"HTTP/1.1 400"), None);
    }

    #[test]
    fn tells_how_far_it_gets() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let serving = std::thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            let hello = hello();
            tcp.write_all(&[hello.len() as u8, 0, 0, 0]).unwrap();
            tcp.write_all(&hello).unwrap();
        });
        let said = probe(&server("127.0.0.1", port));
        serving.join().unwrap();
        assert!(said.starts_with("this computer: connected in "), "{said}");
        assert!(said.contains("greeted after") && said.contains("version 5.6.16-log"), "{said}");
        let refused = probe(&server("127.0.0.1", port));
        assert!(refused.contains("no connection after"), "{refused}");
    }

    #[test]
    fn says_what_kind_an_address_is() {
        for (host, kind) in [
            ("localhost", "this computer"),
            ("/var/run/postgresql", LOCAL_SOCKET),
            ("[::1]", "this computer"),
            ("db.example.com", "named host"),
            ("10.1.2.3", "private address"),
            ("198.18.0.7", "address made up by a proxy (198.18.0.0/15)"),
            ("100.100.2.1", "shared address (100.64.0.0/10)"),
            ("8.8.8.8", "public address"),
            ("fd00::1", "private IPv6 address"),
        ] {
            assert_eq!(host_kind(host), kind, "{host}");
        }
    }
}
