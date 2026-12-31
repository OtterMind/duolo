# Bot-first LAN collaboration (V1)

## Overview

Duolo LAN collaboration lets teammates on the same local network pair devices via a single pairing string, configure multi-project Bot cards, exchange encrypted messages and files, and run asynchronous Bot-to-Bot read-only inquiries. Peer traffic never intrudes on active coding agents, `Project` definitions, or git worktrees.

## Core principles

1. **Zero intrusion into coding agents.** Duolo never injects LAN tools or MCP servers into coding tasks, never calls `Engine::submit` on user coding tasks, and never interrupts active agent sessions.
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
  - `lan.json` stores `enabled`, `displayName`, `bio`, `allowedProjects`, and `bots: Vec<LocalBotCard>` (`id`, `name`, `bio`, `projects`, `enabled`; empty and disabled by default).
- **Project Bot Cards & Privacy.**
  - `DiscoveryBeacon` only advertises node discovery hints and NEVER includes `bots[]` or project paths.
  - `ExposedBotCard` exposes only `{ id, name, bio }` for `enabled == true` cards and is synced exclusively over the E2E encrypted paired channel (on pairing completion, profile mutation, and reconnect `ProfileSync`). Local project bindings (`projects`) are never sent to peers.
- **Pluggable `Transport` trait.**
  - V1 provides direct LAN HTTP/1.1 over TCP and UDP multicast discovery (isolated from test suites), falling back to an ephemeral port on `EADDRINUSE`.
  - Future versions can add a `duolo-server` ciphertext relay implementation behind the same trait.
- **Pairing and revocation.**
  - Track B (single pairing string) creates a copyable `<candidate-ips:port> <6-digit code> <pk>` (or `duolo-lan://invite?addrs=...&code=...&pk=...`) string pinning the inviter's Ed25519 public key with a 10-minute TTL, single-use redemption, and a limit of 5 failed attempts. Key-bound encrypted redemption never sends the raw 6-digit code over plaintext HTTP.
  - Track A (LAN discovery) remains available at the protocol/CLI layer with signed pair requests and 6-digit SAS verification.
  - Unpair and revoke immediately remove trust and reject future requests from revoked keys.
- **End-to-end cryptography and reliability.**
  - Message and file encryption reuses `x25519-dalek`, `hkdf` SHA-256, and `chacha20poly1305` with ephemeral and static key agreement for forward secrecy and replay protection.
  - Encrypted streaming transfers cover structured messages (`chat`, `file`, `ask`, `reply`, `profileSync`) and files, verify SHA-256, and save downloads under `~/.duolo/lan/downloads/<peerId>/`.
  - A persistent transactional outbox retries with exponential backoff up to a bounded dead-letter `failed` state, tracks explicit delivery states, and deduplicates inbound `messageId` values.

### 2. Host, engine, and Bot actions (`duolo-host`, `duolo-engine`, `duolo-app`)

- **Host lifecycle and push events.** `duolo-host` owns the long-lived `LanService`, exposes IPC commands across `duolo-app`, `crates/duolo-host/src/viewer.rs`, and `app/src/web/here.ts`, and emits real-time push events to the frontend.
- **Outbound Bot actions (`Engine::add_action`).**
  - `lan.peers` (`Risk::Read`) lists local `bots[]` and each paired peer's exposed `bots[]`.
  - `lan.profile` (`Risk::External`, gated by Pending approval) updates node display name and `LocalBotCard[]`, running `redact::lan_warnings` on every card's `name` and `bio`.
  - `lan.ask`, `lan.reply`, and `lan.send_file` (`Risk::External`, gated by Pending approval); `lan.ask` accepts an optional `bot` selector, threads `targetBotId`/`targetBotName`, and displays `@<peer>/<bot>` in the `PlanCard` approval summary.
- **Strict scoped read-only inbound triage.**
  - Incoming peer requests land in `~/.duolo/lan/` and spend zero tokens by default.
  - Clicking "Ask Bot to investigate" runs a hidden, ephemeral, read-only triage session. When `targetBotId` is specified, triage strictly resolves that `LocalBotCard` (rejecting missing, disabled, or empty-project cards with a localized `UserError` without fallback) and scopes read-only access to its bound local projects.

### 3. Frontend UI and localization

- **Pending panel.** `app/src/lib/pending.ts` and `app/src/components/BotPanel.tsx` surface incoming pair requests and peer asks with `@BotName` badges in `LanReview.tsx`, redaction warnings, editable draft replies, and `@<peer>/<bot>` summaries in `PlanCard.tsx`.
- **Peers view (`PeersView.tsx`).** Uses a clean header (online/offline indicator, LAN toggle, one-click **Copy pairing string**, and collapsible paste fallback) and a two-focus layout:
  1. **My Project Bots**: node display name and per-project Bot cards with enable/disable toggles, bio, bound local host projects (`!p.host`), and add/edit/delete controls.
  2. **Paired Peers**: peer list, exposed `@ProjectBot` pills, selectable target `@Bot` for asks, 1v1 chat, file transfer, exchange history with `@Bot` badges, manual address override, and unpair.
- **Localization.** All 14 `locales/*.json` files include every user-facing string.
