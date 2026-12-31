//! Safe local interface enumeration, candidate IP filtering, and address parsing (zero `unsafe`).

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

use duolo_core::process::command;

use crate::crypto::decode_key32_url_or_hex;
use crate::error::LanError;

const VIRTUAL_IFACE_PREFIXES: &[&str] = &[
    "docker",
    "veth",
    "br-",
    "tailscale",
    "utun",
    "tun",
    "tap",
    "clash",
    "wg",
    "vmnet",
    "vboxnet",
    "vethernet",
    "virbr",
    "podman",
    "zt",
    "lo",
];

/// Returns filtered, deterministically ordered candidate LAN IPs for advertising in `BotCard`.
pub fn candidate_ips() -> Vec<String> {
    let mut ips = enumerate_os_interfaces();
    let primary_v4 = probe_primary_ip(false);
    let primary_v6 = probe_primary_ip(true);

    if ips.is_empty() {
        if let Some(ip) = primary_v4 {
            ips.push(ip);
        }
        if let Some(ip) = primary_v6 {
            ips.push(ip);
        }
    }

    sort_and_dedup_ips(ips, primary_v4)
}

/// Returns candidate LAN IPs matching the socket address family of `bind_ip`.
pub fn candidate_ips_for_bind(bind_ip: IpAddr) -> Vec<String> {
    let want_v4 = bind_ip.is_ipv4();
    let mut ips: Vec<IpAddr> = enumerate_os_interfaces().into_iter().filter(|ip| ip.is_ipv4() == want_v4).collect();
    let primary = probe_primary_ip(!want_v4).filter(|ip| ip.is_ipv4() == want_v4);
    if ips.is_empty() {
        if let Some(ip) = primary {
            ips.push(ip);
        }
    }
    sort_and_dedup_ips(ips, if want_v4 { primary } else { None })
}

pub fn is_virtual_or_loopback_iface(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "lo" || lower.starts_with("lo0") || VIRTUAL_IFACE_PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
}

pub fn is_usable_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_usable_v4(v4),
        IpAddr::V6(v6) => is_usable_v6(v6),
    }
}

fn is_usable_v4(ip: Ipv4Addr) -> bool {
    !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast()
}

fn is_usable_v6(ip: Ipv6Addr) -> bool {
    let seg0 = ip.segments()[0];
    let is_link_local = (seg0 & 0xffc0) == 0xfe80; // fe80::/10
    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() && !is_link_local
}

fn sort_and_dedup_ips(ips: Vec<IpAddr>, primary_v4: Option<IpAddr>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for ip in ips {
        if is_usable_lan_ip(ip) {
            set.insert(ip);
        }
    }
    let mut list: Vec<IpAddr> = set.into_iter().collect();
    list.sort_by_key(|ip| ip_rank(*ip, primary_v4));
    list.into_iter().map(|ip| ip.to_string()).collect()
}

fn ip_rank(ip: IpAddr, primary_v4: Option<IpAddr>) -> (u8, String) {
    if Some(ip) == primary_v4 {
        return (0, ip.to_string());
    }
    match ip {
        IpAddr::V4(v4) if v4.is_private() => (1, v4.to_string()),
        IpAddr::V4(v4) => (2, v4.to_string()),
        IpAddr::V6(v6) => (3, v6.to_string()),
    }
}

fn probe_primary_ip(ipv6: bool) -> Option<IpAddr> {
    let (bind, target) = if ipv6 { ("[::]:0", "[2001:db8::1]:80") } else { ("0.0.0.0:0", "192.0.2.1:80") };
    let sock = UdpSocket::bind(bind).ok()?;
    sock.connect(target).ok()?;
    let ip = sock.local_addr().ok()?.ip();
    is_usable_lan_ip(ip).then_some(ip)
}

fn enumerate_os_interfaces() -> Vec<IpAddr> {
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    {
        if let Ok(out) = command("ifconfig").output() {
            if out.status.success() {
                return parse_ifconfig(&String::from_utf8_lossy(&out.stdout));
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = command("ip").args(["-o", "addr", "show"]).output() {
            if out.status.success() {
                return parse_ip_addr_oneline(&String::from_utf8_lossy(&out.stdout));
            }
        }
        if let Ok(out) = command("ifconfig").output() {
            if out.status.success() {
                return parse_ifconfig(&String::from_utf8_lossy(&out.stdout));
            }
        }
    }
    #[cfg(windows)]
    {
        if let Ok(out) = command("netsh").args(["interface", "ip", "show", "addresses"]).output() {
            if out.status.success() {
                return parse_netsh_addresses(&String::from_utf8_lossy(&out.stdout));
            }
        }
    }
    Vec::new()
}

/// Parses BSD/macOS/Linux `ifconfig` output, filtering virtual/loopback interfaces and unusable IPs.
pub fn parse_ifconfig(output: &str) -> Vec<IpAddr> {
    let mut result = Vec::new();
    let mut current_iface = String::new();

    for line in output.lines() {
        if !line.starts_with([' ', '\t']) {
            if let Some(iface) = line.split([':', ' ']).next() {
                current_iface = iface.trim().to_string();
            }
            continue;
        }
        if current_iface.is_empty() || is_virtual_or_loopback_iface(&current_iface) {
            continue;
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            let ip_token = rest.strip_prefix("addr:").unwrap_or(rest).split_whitespace().next().unwrap_or("");
            if let Ok(ip) = ip_token.parse::<Ipv4Addr>() {
                if is_usable_v4(ip) {
                    result.push(IpAddr::V4(ip));
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("inet6 ") {
            let ip_token = rest
                .strip_prefix("addr:")
                .unwrap_or(rest)
                .split_whitespace()
                .next()
                .unwrap_or("")
                .split(['%', '/'])
                .next()
                .unwrap_or("");
            if let Ok(ip) = ip_token.parse::<Ipv6Addr>() {
                if is_usable_v6(ip) {
                    result.push(IpAddr::V6(ip));
                }
            }
        }
    }
    result
}

/// Parses Linux `ip -o addr show` output, filtering virtual/loopback interfaces and unusable IPs.
pub fn parse_ip_addr_oneline(output: &str) -> Vec<IpAddr> {
    let mut result = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let Some(_idx) = parts.next() else { continue };
        let Some(iface_raw) = parts.next() else { continue };
        let iface = iface_raw.split('@').next().unwrap_or(iface_raw);
        if is_virtual_or_loopback_iface(iface) {
            continue;
        }
        let Some(family) = parts.next() else { continue };
        let Some(addr_cidr) = parts.next() else { continue };
        let addr_raw = addr_cidr.split(['/', '%']).next().unwrap_or("");
        match family {
            "inet" => {
                if let Ok(ip) = addr_raw.parse::<Ipv4Addr>() {
                    if is_usable_v4(ip) {
                        result.push(IpAddr::V4(ip));
                    }
                }
            }
            "inet6" => {
                if let Ok(ip) = addr_raw.parse::<Ipv6Addr>() {
                    if is_usable_v6(ip) {
                        result.push(IpAddr::V6(ip));
                    }
                }
            }
            _ => {}
        }
    }
    result
}

#[cfg(any(windows, test))]
pub fn parse_netsh_addresses(output: &str) -> Vec<IpAddr> {
    let mut result = Vec::new();
    let mut skip_iface = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Configuration for interface ") {
            let iface = rest.trim().trim_matches('"');
            skip_iface = is_virtual_or_loopback_iface(iface);
            continue;
        }
        if skip_iface {
            continue;
        }
        if trimmed.starts_with("IP Address:") {
            if let Some(ip_str) = trimmed.split(':').nth(1) {
                if let Ok(ip) = ip_str.trim().parse::<IpAddr>() {
                    if is_usable_lan_ip(ip) {
                        result.push(ip);
                    }
                }
            }
        }
    }
    result
}

/// Parses one or more comma-separated `ip:port` / `[ipv6]:port` addresses.
pub fn parse_target_addrs(raw: &str) -> Result<Vec<String>, LanError> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let addr: SocketAddr = trimmed.parse().map_err(|_| LanError::InvalidAddress(trimmed.to_string()))?;
        let normalized = addr.to_string();
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    if out.is_empty() {
        return Err(LanError::InvalidAddress(raw.to_string()));
    }
    Ok(out)
}

pub fn format_candidate_addrs(ips: &[String], port: u16) -> Vec<String> {
    ips.iter().filter_map(|raw| raw.parse::<IpAddr>().ok()).map(|ip| SocketAddr::new(ip, port).to_string()).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedInvite {
    pub addrs: Vec<String>,
    pub code: String,
    pub inviter_ed_pk: [u8; 32],
}

/// Parses `"<addrs> <6-digit code> <pk>"` or `"duolo-lan://invite?addrs=...&code=...&pk=..."`
/// (with optional code override). Requires the pinned inviter Ed25519 public key `pk`.
pub fn parse_invite_input(payload: &str, code_override: Option<&str>) -> Result<ParsedInvite, LanError> {
    let trimmed = payload.trim();
    if let Some(query) = trimmed.strip_prefix("duolo-lan://invite?") {
        let mut addrs_raw = None;
        let mut code_raw = None;
        let mut pk_raw = None;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k {
                    "addrs" => addrs_raw = Some(v),
                    "code" => code_raw = Some(v),
                    "pk" => pk_raw = Some(v),
                    _ => {}
                }
            }
        }
        let addrs = parse_target_addrs(addrs_raw.ok_or_else(|| LanError::InvalidInvite("missing addrs".into()))?)?;
        let code = code_override
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .or(code_raw)
            .ok_or_else(|| LanError::InvalidInvite("missing 6-digit code".into()))?;
        validate_6digit_code(code)?;
        let pk_str = pk_raw.ok_or_else(|| LanError::InvalidInvite("missing inviter public key (pk)".into()))?;
        let inviter_ed_pk = decode_key32_url_or_hex(pk_str)
            .map_err(|_| LanError::InvalidInvite("invalid inviter public key".into()))?;
        return Ok(ParsedInvite { addrs, code: code.to_string(), inviter_ed_pk });
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let code_override = code_override.map(str::trim).filter(|c| !c.is_empty());
    match (tokens.as_slice(), code_override) {
        ([addrs_str, code_str, pk_str], None) => {
            let addrs = parse_target_addrs(addrs_str)?;
            validate_6digit_code(code_str)?;
            let inviter_ed_pk = decode_key32_url_or_hex(pk_str)
                .map_err(|_| LanError::InvalidInvite("invalid inviter public key".into()))?;
            Ok(ParsedInvite { addrs, code: code_str.to_string(), inviter_ed_pk })
        }
        ([addrs_str, _, pk_str], Some(code_str)) | ([addrs_str, pk_str], Some(code_str)) => {
            let addrs = parse_target_addrs(addrs_str)?;
            validate_6digit_code(code_str)?;
            let inviter_ed_pk = decode_key32_url_or_hex(pk_str)
                .map_err(|_| LanError::InvalidInvite("invalid inviter public key".into()))?;
            Ok(ParsedInvite { addrs, code: code_str.to_string(), inviter_ed_pk })
        }
        ([_, _], None) => Err(LanError::InvalidInvite("missing inviter public key (pk)".into())),
        _ => Err(LanError::InvalidInvite("expected '<ip:port> <6-digit code> <pk>'".into())),
    }
}

fn validate_6digit_code(code: &str) -> Result<(), LanError> {
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(LanError::InvalidInvite("pairing code must be 6 digits".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_virtual_loopback_and_link_local_from_ifconfig() {
        let sample = "\
lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet 127.0.0.1 netmask 0xff000000
\tinet6 ::1 prefixlen 128
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.1.42 netmask 0xffffff00 broadcast 192.168.1.255
\tinet6 fe80::1234:5678:9abc:def0%en0 prefixlen 64 scopeid 0x6
\tinet6 fd00::42 prefixlen 64
utun4: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet 100.64.0.5 --> 100.64.0.5 netmask 0xffffffff
docker0: flags=4163<UP,BROADCAST,RUNNING,MULTICAST> mtu 1500
\tinet 172.17.0.1 netmask 0xffff0000
veth98a12: flags=4163<UP,BROADCAST,RUNNING,MULTICAST> mtu 1500
\tinet 172.18.0.5 netmask 0xffff0000
br-deadbeef: flags=4163<UP,BROADCAST,RUNNING,MULTICAST> mtu 1500
\tinet 172.19.0.1 netmask 0xffff0000
tailscale0: flags=8051<UP,POINTOPOINT,RUNNING> mtu 1280
\tinet 100.100.1.2 netmask 0xffffffff
clash0: flags=8051<UP,POINTOPOINT,RUNNING> mtu 1500
\tinet 198.18.0.1 netmask 0xffff0000
wg0: flags=8051<UP,POINTOPOINT,RUNNING> mtu 1420
\tinet 10.99.0.2 netmask 0xffffff00
vmnet8: flags=8863<UP,BROADCAST,RUNNING> mtu 1500
\tinet 192.168.50.1 netmask 0xffffff00
vboxnet0: flags=8843<UP,BROADCAST,RUNNING> mtu 1500
\tinet 192.168.56.1 netmask 0xffffff00
en1: flags=8863<UP,BROADCAST,RUNNING> mtu 1500
\tinet 169.254.12.34 netmask 0xffff0000
";
        let ips = parse_ifconfig(sample);
        assert_eq!(ips, vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)), IpAddr::V6("fd00::42".parse().unwrap())]);
    }

    #[test]
    fn filters_linux_ip_addr_oneline() {
        let sample = "\
1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever preferred_lft forever
2: eth0    inet 10.0.2.15/24 brd 10.0.2.255 scope global dynamic eth0\\       valid_lft 86000sec preferred_lft 86000sec
2: eth0    inet6 fe80::a00:27ff:fe4e:66a1/64 scope link \\       valid_lft forever preferred_lft forever
3: docker0    inet 172.17.0.1/16 scope global docker0\\       valid_lft forever preferred_lft forever
4: vethabc@if5    inet 169.254.1.2/16 scope link vethabc\\       valid_lft forever preferred_lft forever
5: tun0    inet 10.8.0.6/24 scope global tun0\\       valid_lft forever preferred_lft forever
";
        let ips = parse_ip_addr_oneline(sample);
        assert_eq!(ips, vec![IpAddr::V4(Ipv4Addr::new(10, 0, 2, 15))]);
    }

    #[test]
    fn parses_copyable_and_qr_invite_payloads() {
        let pk = crate::crypto::encode_key32_url(&[7u8; 32]);
        let parsed = parse_invite_input(&format!("192.168.1.10:47421,10.0.0.4:47421 042918 {pk}"), None).unwrap();
        assert_eq!(parsed.addrs, vec!["192.168.1.10:47421", "10.0.0.4:47421"]);
        assert_eq!(parsed.code, "042918");
        assert_eq!(parsed.inviter_ed_pk, [7u8; 32]);

        let parsed =
            parse_invite_input(&format!("duolo-lan://invite?addrs=127.0.0.1:47421&code=654321&pk={pk}"), None).unwrap();
        assert_eq!(parsed.addrs, vec!["127.0.0.1:47421"]);
        assert_eq!(parsed.code, "654321");
        assert_eq!(parsed.inviter_ed_pk, [7u8; 32]);

        assert!(parse_invite_input("127.0.0.1:47421 654321", None).is_err());
        assert!(parse_invite_input("duolo-lan://invite?addrs=127.0.0.1:47421&code=654321", None).is_err());
    }

    #[test]
    fn filters_windows_virtual_ifaces_and_ipv4_bind_family() {
        let sample = "\
Configuration for interface \"vEthernet (WSL)\"
    IP Address:                           172.25.16.1
Configuration for interface \"Ethernet\"
    IP Address:                           192.168.1.50
";
        assert_eq!(parse_netsh_addresses(sample), vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))]);
        assert!(is_virtual_or_loopback_iface("vEthernet (Default Switch)"));
        assert!(is_virtual_or_loopback_iface("virbr0"));
        assert!(is_virtual_or_loopback_iface("podman0"));
        assert!(is_virtual_or_loopback_iface("ztmos42"));

        let v4_only = candidate_ips_for_bind(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert!(v4_only.iter().all(|s| s.parse::<IpAddr>().is_ok_and(|ip| ip.is_ipv4())));
    }
}
