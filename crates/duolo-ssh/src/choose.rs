//! Which hosts need the system's `ssh`: the built-in client only takes one whose config it understands whole. What it
//! doesn't do is listed here, so a setting is never quietly left out.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use russh::keys::ssh_key::Algorithm;

use crate::config::Resolved;
use crate::known_hosts;

/// Settings the built-in client doesn't follow, with the values that ask for nothing.
const NOT_BUILT_IN: &[(&str, &[&str])] = &[
    ("proxycommand", &[]),
    ("proxyjump", &[]),
    ("proxyusefdpass", &["no"]),
    ("forwardagent", &["no"]),
    ("bindaddress", &[]),
    ("bindinterface", &[]),
    ("pkcs11provider", &[]),
    ("certificatefile", &[]),
    ("knownhostscommand", &[]),
    ("revokedhostkeys", &[]),
    ("verifyhostkeydns", &["no", "false"]),
    ("hostbasedauthentication", &["no"]),
    // The user's own order of ways to sign in.
    ("preferredauthentications", &[]),
    // Passphrases kept in the macOS Keychain, which Apple's `ssh` reads.
    ("usekeychain", &["no"]),
];

/// Why the host needs the system's `ssh`, if it does.
pub fn needs_system(resolved: &Resolved) -> Option<String> {
    for (option, nothing) in NOT_BUILT_IN {
        if let Some(value) = resolved.get(option).filter(|v| !nothing.contains(v)) {
            return Some(format!("{option} {value}"));
        }
    }
    let identities = match resolved.identities() {
        Ok(identities) => identities,
        Err(path) => return Some(format!("identityfile {path}")),
    };
    if let Some(key) = identities.iter().find(|path| is_security_key(path)) {
        return Some(format!("{} is on a security key", key.display()));
    }
    let name = listed_as(resolved);
    if known_hosts::has_authority(&resolved.known_hosts(), &name) {
        return Some(format!("{name} is known by its certificate authority"));
    }
    // Distributions turn Kerberos on for everyone: it only counts for whoever has a ticket.
    if resolved.on("gssapiauthentication") && has_kerberos_ticket() {
        return Some("gssapiauthentication".into());
    }
    // A connection the user keeps open for others to share.
    if resolved.get("controlpath").is_some_and(|path| Path::new(path).exists()) {
        return Some("controlpath".into());
    }
    None
}

/// The name the host's key is known under.
pub(crate) fn listed_as(resolved: &Resolved) -> String {
    match resolved.get("hostkeyalias") {
        Some(alias) => alias.to_ascii_lowercase(),
        None => known_hosts::listed_as(&resolved.host, resolved.port),
    }
}

/// A key file that only stands for a key on a FIDO device.
fn is_security_key(path: &Path) -> bool {
    let algorithm = crate::builtin::public_key(path).map(|key| key.algorithm());
    matches!(algorithm, Some(Algorithm::SkEd25519 | Algorithm::SkEcdsaSha2NistP256))
}

fn has_kerberos_ticket() -> bool {
    let mut cmd = duolo_core::process::command("klist");
    cmd.arg("-s").stdin(Stdio::null());
    duolo_core::process::output_tree_within(&mut cmd, Duration::from_secs(3)).is_ok_and(|o| o.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Target;

    fn reason(printed: &str) -> Option<String> {
        // No key files of whoever runs the tests.
        let printed = format!("identityfile /no/such/key\nuserknownhostsfile /no/such/file\n{printed}");
        needs_system(&Resolved::read(&Target::parse("box").unwrap(), &printed))
    }

    #[test]
    fn a_plain_host_is_built_in() {
        assert_eq!(reason(""), None);
        // What `ssh -G` prints for options that are off.
        let off = "proxycommand none\nproxyusefdpass no\nforwardagent no\nverifyhostkeydns false\ncontrolpath none\n\
                   hostbasedauthentication no\nrevokedhostkeys none\ncertificatefile none\ncontrolpath /no/such/socket\n";
        assert_eq!(reason(off), None);
    }

    #[test]
    fn what_the_built_in_client_lacks_goes_to_ssh() {
        for option in ["proxyjump bastion", "proxycommand nc %h %p", "forwardagent yes", "usekeychain yes"] {
            assert_eq!(reason(option).as_deref(), Some(option));
        }
        assert_eq!(reason("identityfile ~/.ssh/%C").as_deref(), Some("identityfile ~/.ssh/%C"));
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known_hosts");
        let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
        std::fs::write(&known, format!("@cert-authority box {key}\n")).unwrap();
        let resolved = Resolved::read(
            &Target::parse("box").unwrap(),
            &format!("identityfile /no/such/key\nuserknownhostsfile {}\n", known.display()),
        );
        assert!(needs_system(&resolved).unwrap().contains("authority"));
    }
}
