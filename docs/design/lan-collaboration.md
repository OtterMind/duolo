# Bot-first LAN collaboration (V1)

## Overview

Duolo LAN collaboration lets teammates on the same local network discover peers, pair devices, exchange encrypted messages and files, and run asynchronous Bot-to-Bot read-only inquiries. Peer traffic never intrudes on active coding agents, `Project` definitions, or git worktrees.

## Core principles

1. **Zero intrusion into coding agents.** Duolo never injects LAN tools or MCP servers into coding tasks, never calls `Engine::submit` on user coding tasks, and never interrupts active Claude Code, Codex, or Gemini sessions.
2. **Zero intrusion into projects and worktrees.** Duolo stores no LAN exposure metadata on `Project` structs, and incoming peer requests never create visible tasks or git worktrees.
3. **Zero pollution of the main Duolo Bot conversation.** Duolo stores all LAN state under `~/.duolo/lan/` and never injects untrusted peer messages into `tell_bot_later`.

## Deliberate omissions (V1)

- No remote shell or generic `Engine` write commands. This feature is separate from `duolo serve --web` and `duolo-link`.
- No unattended auto-replies. A human must review and click Send on every outbound reply.
- No real-time CRDT state synchronization.
- No cloud account requirement for offline LAN operation.

## Architecture

### 1. Core LAN crate (`crates/duolo-lan`, hosted by `duolo-host`)

- **Lazy opt-in lifecycle.** `duolo-host` opens zero sockets or listeners until LAN is enabled or paired peers exist.
- **Identity and config (`~/.duolo/lan/`).**
  - `identity.json` (mode `0600` on Unix) stores the Ed25519 signing keypair, X25519 key agreement keypair, and deterministic `peerId`.
  - `lan.json` stores `enabled`, `display_name`, `bio`, and `allowed_projects: Vec<ProjectId>` (empty by default).
- **Bot Card.** Advertises `peerId`, `displayName`, `bio`, `online`, and deterministically ordered physical LAN candidate IPs. Interface filtering excludes loopback, link-local, Docker, Tailscale, Clash, and `utun` virtual adapters where possible.
- **Pluggable `Transport` trait.**
  - V1 provides direct LAN HTTP/1.1 over TCP and UDP multicast discovery, falling back to an ephemeral port on `EADDRINUSE`.
  - Future versions can add a `duolo-server` ciphertext relay implementation behind the same trait.
- **Dual-track pairing and revocation.**
  - Track A (LAN discovery) uses UDP multicast discovery beacons as discovery hints only, a signed pair request, and a deterministic 6-digit SAS code confirmation. Unsigned beacons never overwrite paired peer public keys or routes.
  - Track B (invite and QR) uses a copyable `<candidate-ips:port> <6-digit code> <pk>` (or `duolo-lan://invite?addrs=...&code=...&pk=...`) payload pinning the inviter's Ed25519 public key with a 10-minute TTL, single-use redemption, and a limit of 5 failed attempts. Key-bound encrypted redemption never sends the raw 6-digit code over plaintext HTTP.
  - Unpair and revoke immediately remove trust and reject future requests from revoked keys.
- **End-to-end cryptography and reliability.**
  - Message and file encryption reuses `x25519-dalek`, `hkdf` SHA-256, and `chacha20poly1305` with ephemeral and static key agreement for forward secrecy and replay protection.
  - Encrypted streaming transfers cover structured messages (`chat`, `file`, `ask`, `reply`) and files, verify SHA-256, and save downloads under `~/.duolo/lan/downloads/<peerId>/`.
  - A persistent transactional outbox retries with exponential backoff up to a bounded dead-letter `failed` state, tracks explicit delivery states, and deduplicates inbound `messageId` values.

### 2. Host, engine, and Bot actions (`duolo-host`, `duolo-engine`, `duolo-app`)

- **Host lifecycle and push events.** `duolo-host` owns the long-lived `LanService`, exposes IPC commands across `duolo-app`, `crates/duolo-host/src/viewer.rs`, and `app/src/web/here.ts`, and emits real-time push events to the frontend.
- **Outbound Bot actions (`Engine::add_action`).**
  - `lan.peers` (`Risk::Read`)
  - `lan.ask`, `lan.reply`, and `lan.send_file` (`Risk::External`, gated by Pending approval)
- **Isolated read-only inbound triage.**
  - Incoming peer requests land in `~/.duolo/lan/` and spend zero tokens by default.
  - Clicking "Ask Bot to investigate" runs a hidden, ephemeral, read-only triage session scoped to `allowed_projects`, wrapped in untrusted-input tags, and bounded by global concurrency. Each run produces an editable `draftReply` and local secret or path redaction warnings.

### 3. Frontend UI and localization

- **Pending panel.** `app/src/lib/pending.ts` and `app/src/components/BotPanel.tsx` add actionable peer items while keeping `mobile/contract/behavior.json` compatible. Users can accept or reject incoming pair requests with SAS verification, or review incoming peer asks with inline reply, "Ask Bot to investigate", redaction warning banners, and Send.
- **Peers view.** A dedicated sidebar and dock view manages the LAN toggle, Bot Card display name and bio, `allowed_projects` selector, nearby discovered peers, invite and QR generation, code redemption, manual peer IP updates, unpair and revocation, 1v1 encrypted chat, encrypted file transfer, and a live exchange timeline.
- **Localization.** All 14 `locales/*.json` files include every user-facing string.
