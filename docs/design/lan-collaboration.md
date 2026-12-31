# Bot-First LAN Collaboration (V1)

## Overview

Duolo LAN Collaboration enables teammates on the same local network to discover, pair, exchange end-to-end encrypted messages and files, and run asynchronous Bot-to-Bot read-only inquiries without intruding on users' active Coding Agents, `Project` definitions, or git worktrees.

## Non-Negotiable Core Principles (Three Zero-Intrusions)

1. **Zero intrusion into Coding Agents**: Never inject LAN tools or MCP servers into coding tasks, never call `Engine::submit` on user coding tasks, and never interrupt active Claude Code / Codex / Gemini sessions.
2. **Zero intrusion into `Project` & Worktrees**: Do not add LAN exposure metadata to `Project` structs; incoming peer requests never create visible tasks or git worktrees.
3. **Zero pollution of main Duolo Bot conversation**: Store all LAN state under `~/.duolo/lan/` and never inject untrusted peer messages into the main Bot chat stream (`tell_bot_later`).

## Deliberate Omissions (V1)

- No remote shell or generic `Engine` write commands (strictly separate from `duolo serve --web` and `duolo-link`).
- No unattended auto-replies (a human must always review and click Send).
- No real-time CRDT state synchronization.
- No mandatory cloud account requirement for offline LAN operation.

## Architecture

### 1. Core LAN Crate (`crates/duolo-lan`, hosted by `duolo-host`)

- **Lazy opt-in lifecycle**: Zero sockets or listeners are opened until LAN is enabled or paired peers exist.
- **Identity & Config (`~/.duolo/lan/`)**:
  - `identity.json` (mode `0600` on Unix): Ed25519 signing keypair + X25519 key agreement keypair, deterministic `peerId`.
  - `lan.json`: `enabled`, `display_name`, `bio`, `allowed_projects: Vec<ProjectId>` (default empty).
- **Bot Card**: Exposes `peerId`, `displayName`, `bio`, `online`, and filtered physical LAN candidate IPs (excluding loopback, link-local, Docker/Tailscale/Clash/utun virtual interfaces where possible, with deterministic fallback ordering).
- **Pluggable `Transport` trait**:
  - V1 provides direct LAN HTTP/TCP + UDP multicast discovery, with dynamic port fallback on bind conflict (`EADDRINUSE`).
  - Clean seam for a future `duolo-server` ciphertext relay fallback.
- **Dual-Track Pairing & Revocation**:
  - **Track A (LAN Discovery)**: UDP multicast discovery beacon (discovery hint ONLY — unsigned beacons never overwrite paired peer public keys or hijack routes) + signed pair request + deterministic 6-digit SAS code confirmation.
  - **Track B (Invite / QR)**: Copyable invite / QR payload (`<candidate-ips:port> <6-digit code>`, 10-minute TTL, single-use, max 5 failed attempts) using key-bound encrypted redemption (never transmitting the raw 6-digit code over plaintext HTTP).
  - **Unpair / Revoke**: Immediately deletes trust and rejects subsequent requests from revoked keys.
- **E2E Crypto & Reliability**:
  - Reuses workspace primitives (`x25519-dalek` + `hkdf` SHA-256 + `chacha20poly1305`) with ephemeral/session key agreement for forward secrecy and replay protection.
  - Encrypts both structured messages (`chat`, `file`, `ask`, `reply`) and streaming file transfers end-to-end, verifying SHA-256 into `~/.duolo/lan/downloads/<peerId>/`.
  - Persistent transactional Outbox with exponential backoff, bounded retries to dead-letter `failed` state, explicit delivery states, and receiver `messageId` deduplication.

### 2. Host, Engine & Bot Actions (`duolo-host`, `duolo-engine`, `duolo-app`)

- **Host lifecycle & push events**: `duolo-host` owns the long-lived `LanService`, exposes IPC commands (also wired through `duolo-app`, `crates/duolo-host/src/viewer.rs`, and `app/src/web/here.ts`), and emits real-time push events to the frontend.
- **Outbound Bot Actions (`Engine::add_action`)**:
  - `lan.peers` (`Risk::Read`)
  - `lan.ask`, `lan.reply`, `lan.send_file` (`Risk::External` — code-gated in Pending approval)
- **Isolated Read-Only Inbound Triage**:
  - Incoming peer requests land in `~/.duolo/lan/` with zero tokens spent by default.
  - User-triggered "Ask Bot to investigate" runs a hidden, ephemeral, read-only triage session scoped strictly to `allowed_projects`, wrapped in untrusted-input tags, with bounded global concurrency, producing an editable `draftReply` and local secret/path redaction warnings.

### 3. Frontend UI (Plan A) & Localization

- **Pending (`Pending` panel)**: Extends `app/src/lib/pending.ts` and `app/src/components/BotPanel.tsx` for actionable peer items (incoming pair requests with SAS Accept/Reject; incoming peer Bot asks / draft reply review with inline Reply, "Ask Bot to investigate", redaction warning banner, and Send), preserving `mobile/contract/behavior.json` compatibility.
- **Dedicated Peers View**: Independent sidebar/dock view for LAN toggle, Bot Card display name + bio, `allowed_projects` selector, nearby discovered peers, invite/QR generation + code redemption + manual peer IP update + unpair/revoke, 1v1 E2E chat, E2E file send/receive, and structured Exchange timeline with live updates.
- **Localization**: All user-facing strings added to all 14 `locales/*.json` files.
