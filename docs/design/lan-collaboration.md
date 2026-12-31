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
  - `lan.json` stores `enabled`, `displayName`, `bio`, `allowedProjects`, and `bots: Vec<LocalBotCard>` (`id`, `name`, `bio`, `projects`, `enabled`, `autoTriage`; empty list by default, with `enabled` and `autoTriage` defaulting to `true`).
- **Project Bot cards and privacy.**
  - `DiscoveryBeacon` only advertises node discovery hints and NEVER includes `bots[]` or project paths.
  - `ExposedBotCard` exposes only `{ id, name, bio }` for `enabled == true` cards and is synced exclusively over the E2E encrypted paired channel (on pairing completion, profile mutation, and reconnect `ProfileSync`). Local project bindings (`projects`) and `autoTriage` are never sent to peers.
- **Pluggable `Transport` trait.**
  - V1 provides direct LAN HTTP/1.1 over TCP and UDP multicast discovery (isolated from test suites), falling back to an ephemeral port on `EADDRINUSE`.
  - Future versions can add a `duolo-server` ciphertext relay implementation behind the same trait.
- **Pairing and revocation.**
  - Track B (single pairing string) creates a copyable `<candidate-ips:port> <6-digit code> <pk>` (or `duolo-lan://invite?addrs=...&code=...&pk=...`) string pinning the inviter's Ed25519 public key with a 10-minute TTL, single-use redemption, and a limit of 5 failed attempts. Key-bound encrypted redemption never sends the raw 6-digit code over plaintext HTTP.
  - Track A (LAN discovery) remains available at the protocol and CLI layers with signed pair requests and 6-digit SAS verification.
  - Unpair and revoke immediately remove trust and reject future requests from revoked keys.
- **End-to-end cryptography and reliability.**
  - Message and file encryption reuses `x25519-dalek`, `hkdf` SHA-256, and `chacha20poly1305` with ephemeral and static key agreement for forward secrecy and replay protection.
  - Encrypted streaming transfers cover structured messages (`chat`, `file`, `ask`, `reply`, `profileSync`) and files, verify SHA-256, and save downloads under `~/.duolo/lan/downloads/<peerId>/`.
  - A persistent transactional outbox retries with exponential backoff up to a bounded dead-letter `failed` state, tracks explicit delivery states, and deduplicates inbound `messageId` values.

### 2. Host, engine, and Bot actions (`duolo-host`, `duolo-engine`, `duolo-app`)

- **Host lifecycle and push events.** `duolo-host` owns the long-lived `LanService`, exposes IPC commands across `duolo-app`, `crates/duolo-host/src/viewer.rs`, and `app/src/web/here.ts`, and emits real-time push events to the frontend.
- **Outbound Bot actions (`Engine::add_action`).**
  - `lan.peers` (`Risk::Read`) lists local `bots[]` (including `autoTriage`) and each paired peer's exposed `bots[]`.
  - `lan.profile` (`Risk::External`, gated by Pending approval) updates node display name and `LocalBotCard[]` (including `autoTriage`), running `redact::lan_warnings` on every card's `name` and `bio`.
  - `lan.ask`, `lan.reply`, and `lan.send_file` (`Risk::External`, gated by Pending approval); `lan.ask` accepts an optional `bot` selector, threads `targetBotId`/`targetBotName`, and displays `@<peer>/<bot>` in the `PlanCard` approval summary.
- **Guarded auto-triage and strict scoped read-only inbound investigation.**
  - Inbound paired `Ask` messages targeting an enabled local `LocalBotCard` with `autoTriage: true` and valid bound local projects automatically dispatch a hidden, ephemeral, read-only `lan_triage::investigate` session in the background. Non-ask messages and cards with `autoTriage: false` or no bound projects spend zero tokens unless manually triggered.
  - **Three zero-intrusions preserved.** Auto-triage never injects LAN tools or MCP servers into active coding agents, never calls `Engine::submit` or creates visible tasks or git worktrees, never auto-injects untrusted peer content into the main Duolo Bot conversation, and never auto-sends replies.
  - **Hard auto-dispatch guardrails:**
    - Global concurrency cap of 2 concurrent auto-triage runs (`MAX_CONCURRENT_AUTO_TRIAGES = 2` / `MAX_CONCURRENT_TRIAGES = 2`).
    - Per-peer sliding-window rate limit of 5 dispatches per 5 minutes (`AUTO_TRIAGE_RATE_LIMIT_MAX = 5`, 300-second window).
    - Bounded execution timeout (120 seconds in production, 10 seconds in tests) and strict read-only local project scoping. When `targetBotId` is set, triage resolves that `LocalBotCard` and restricts access to its valid non-host local projects (`!p.host`, excluding `bot_project`); manual triage rejects missing, disabled, or empty-project cards with a localized `UserError` without fallback.
    - **Mid-flight discard and fallback.** If the peer is unpaired or revoked, or if the exchange is rejected or superseded (`triage_generation` mismatch or status no longer `Running`) while triage is in flight, the late result is discarded. Skipped, failed, or timed-out auto-triage never leaves an exchange stuck in `running`; it stays in or reverts to manual `Pending` (`triageStatus: "none"`) with a `triageFallback` reason (`rateLimited`, `concurrencyCapped`, `disabled`, `noProjects`, `failed`, or `unknown`) and optional `triageErrorCode` or `triageError`.

### 3. Frontend UI and localization

- **Single-gate `Pending` workflow (`LanReview.tsx`, `BotPanel.tsx`, `ChatView.tsx`).** `app/src/lib/pending.ts` and `BotPanel.tsx` surface incoming pair requests and peer asks with `@BotName` badges, `@<peer>/<bot>` `PlanCard.tsx` summaries, and a single unified review gate per inbound ask:
  - **Investigating (`triageStatus: "running"`).** Non-blocking background status (`Investigating…`) with **Reject** to cancel or dismiss.
  - **Draft ready (`triageStatus: "ready"`).** Shows extracted relative file and line references, local secret and home-path redaction warnings, an editable draft reply, and three actions: **Send reply**, **Discuss with Bot** (user-initiated handoff that switches to chat mode if needed and prefills and focuses the Duolo Bot composer with `<untrusted_peer_message>` delimiters and a visual cue via `prefillBot`, never auto-sending even in terminal mode), and **Reject**.
  - **Manual fallback (`triageStatus: "none"` or `"failed"`).** Shows localized `triageFallback` or `triageErrorCode` guidance, **Ask Bot to investigate** for on-demand triage, editable reply draft, **Send reply**, and **Reject**.
- **Peers view (`PeersView.tsx`).** Uses a clean header (online or offline indicator, LAN toggle, one-click **Copy pairing string**, and collapsible paste fallback) and a two-focus layout:
  1. **My Project Bots**: node display name and per-project Bot cards with enable and disable toggles, per-card **Auto-investigate** (`autoTriage`, default `true`) toggles, bio, bound local host projects (`!p.host`), and add, edit, and delete controls.
  2. **Paired Peers**: peer list, exposed `@ProjectBot` pills, selectable target `@Bot` for asks, one-to-one chat, file transfer, exchange history with `@Bot` badges, manual address override, and unpair.
- **Localization.** All 14 `locales/*.json` files include every user-facing string.
