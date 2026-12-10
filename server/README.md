# Duolo server

English · [简体中文](README.zh-CN.md)

One service shared by all users: accounts, device pairing, and relaying messages between desktops (macOS, Windows, Linux) and phones. Code and agents stay on the user's own computer. The server passes message bodies through without parsing them; clients are meant to encrypt them end to end, so the server never sees code or conversations.

- Node 22 + TypeScript, Fastify (HTTP) + `ws` (WebSocket)
- PostgreSQL
- Sign-in uses the open-source [better-auth](https://www.better-auth.com): one-time codes by email, and native clients send `Authorization: Bearer <token>`

## Status

In development, not ready for production:

- The mobile apps connect to it with end-to-end encryption (see [docs/mobile.md](../docs/mobile.md)). The desktop app does not connect yet; until it does, `true mobile-sandbox` runs the server with a simulated desktop.
- No email service is wired up. Sign-in codes are only printed to the log, in every environment. To send real email, implement the `Mailer` interface from `src/mailer.ts` and use it in `src/main.ts`.
- Push notifications: when a task needs you or finishes, the computer asks the server to notify paired phones that are not open. The content is encrypted by the computer; the server only hands it to APNs / FCM (`src/push.ts`). Without credentials, nothing is sent.

## Run locally

```sh
docker compose up -d      # PostgreSQL on port 54329
pnpm install
pnpm dev                  # http://localhost:8787, creates tables on startup
pnpm test                 # end-to-end tests, each run uses a temporary database
```

## Deploy

Production runs in Docker behind APISIX and the host Nginx. The deploy script and its configuration are in [deploy/](../deploy/README.md) (in Chinese); server addresses and keys stay in local files that are not committed.

## Environment variables

| Variable | Description | Default |
|---|---|---|
| `DATABASE_URL` | PostgreSQL connection string | `postgres://duolo:duolo@localhost:54329/duolo` |
| `BETTER_AUTH_SECRET` | Key that signs sessions. **Required in production** (`NODE_ENV=production`) | A fixed development value |
| `PUBLIC_URL` | Public address | `http://localhost:8787` |
| `PORT` / `HOST` | Address to listen on | `8787` / `0.0.0.0` |
| `MAILBOX_TTL_DAYS` | How many days undelivered messages are kept | `7` |
| `MAX_MESSAGE_BYTES` | Maximum size of one message | `262144` |
| `BLOB_MAX_MB` | Maximum size of one sealed image | `10` |
| `BLOB_QUOTA_MB` | How much of a user's sealed images may wait to be taken | `200` |
| `RELAY_HEARTBEAT_SECONDS` | How often to ping each connected device; a device that misses a ping is disconnected and reported offline | `30` |
| `RELAY_PRESENCE_SECONDS` | With several instances: how often each names its connected devices to the others; a device of an instance silent for three times as long (it crashed) is reported offline | `30` |
| `TRUST_PROXY` | Take the client address from the leftmost `X-Forwarded-For` entry (for rate limits). Only turn it on behind a proxy that overwrites this header, like the Nginx in `deploy/` | `true` in production, otherwise `false` |
| `DOUBAO_ASR_API_KEY` | Doubao speech API key for voice input. Empty turns voice input off. Keep keys in the environment, never in the repository | empty |
| `DOUBAO_ASR_RESOURCE_ID` / `DOUBAO_ASR_URL` | Doubao streaming recognition resource and address | `volc.seedasr.sauc.duration` / `wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async` |
| `VOICE_DAILY_MINUTES` / `VOICE_ANONYMOUS_DAILY_MINUTES` | Minutes of voice input per user per day, for signed-in and anonymous users | `120` / `30` |
| `VOICE_ORGANIZE_BASE_URL` / `VOICE_ORGANIZE_API_KEY` / `VOICE_ORGANIZE_MODEL` | The model that turns what was said into a clean instruction (an OpenAI-compatible API; the address ends at `/v1`). If any is empty, nothing is cleaned up | empty |
| `VOICE_ORGANIZE_TIMEOUT_MS` | How long to wait for the clean-up before using what was said | `4000` |
| `APNS_KEY_P8` / `APNS_KEY_ID` / `APNS_TEAM_ID` / `APNS_TOPIC` | iPhone push notifications: the APNs key (.p8 contents; newlines may be written as `\n`), its key ID, your Apple team ID, and the app's bundle ID (`io.duolo.app`). If any is empty, nothing is sent to iPhones | empty |
| `FCM_SERVICE_ACCOUNT_JSON` | Android push notifications: the Firebase service account key (the whole JSON on one line). Empty sends nothing to Android | empty |
| `FEEDBACK_GITHUB_TOKEN` | Feedback from users without a signed-in GitHub CLI: a fine-grained GitHub token with read and write access to the issues of `FEEDBACK_REPO` only. The issues are filed as its account. Empty turns it off (the desktop then asks for `gh`) | empty |
| `FEEDBACK_REPO` | Where feedback issues go | `OtterMind/duolo` |
| `FEEDBACK_DAILY_PER_SENDER` / `FEEDBACK_DAILY_TOTAL` | Issues one address or one installation may file a day, and the service in all | `10` / `300` |

## API

| Endpoint | Description |
|---|---|
| `POST /v1/auth/email-otp/send-verification-otp` | Send a sign-in code: `{ email, type: "sign-in" }`. The email language follows `Accept-Language` |
| `POST /v1/auth/sign-in/email-otp` | Sign in with the code: `{ email, otp }` → `{ token, user }`. The first sign-in creates the account |
| `POST /v1/auth/sign-in/anonymous` | Get an anonymous session without signing up → `{ token, user }`. Desktops use it for voice input; signing in with email later merges it into a real account |
| `POST /v1/devices` | Register the current device: `{ name, platform: "mac" \| "windows" \| "linux" \| "ios" \| "android", publicKey }` |
| `GET /v1/devices` | My devices, their public keys, and whether they are online |
| `DELETE /v1/devices/:id` | Remove a device: its session is revoked and its connection closed |
| `PUT /v1/devices/me/push` | Report a push token: `{ kind: "apns" \| "fcm", token, sandbox?, locale? }`. `sandbox` is for development iPhone builds; `locale` picks the language of the fallback text. `DELETE` stops notifications |
| `POST /v1/push` | Computers only: notify a paired phone, `{ to, id, body, collapse? }` → `{ sent }`. `body` is encrypted like a relayed message (at most 2 KB). `collapse` (optional, at most 64 of `A-Z a-z 0-9 _ -`) goes to APNs as `apns-collapse-id`, so a phone shows only the newest push of a task; the computer derives it from a key the server doesn't have. Phones that are online are skipped, dead tokens are forgotten, and each computer may ask 30 times per 10 minutes (`rateLimited`) |
| `POST /v1/pairings` | Desktop creates a one-time pairing code (valid for 10 minutes) to show as a QR code. Phones get `desktopOnly` |
| `POST /v1/pairings/claim` | A phone signs in to the same account with the pairing code: `{ code, device }` → `{ token, device, desktop }` (includes the desktop's public key) |
| `PUT /v1/blobs/:id` | Keep an image sealed by the sending device (the body, `application/octet-stream`) for the device in the `Duolo-To` header, one of the user's. The key to open it goes only inside an end-to-end encrypted command (see `docs/design/attachments.md`). `id` is 16 to 64 of `A-Z a-z 0-9 _ -`; sending the same image again is fine, another one with a taken id gets `exists`. At most `BLOB_MAX_MB` each, `BLOB_QUOTA_MB` of a user's waiting (`blobQuotaExceeded`), 60 a minute per device. Kept as long as messages (`MAILBOX_TTL_DAYS`) |
| `GET /v1/blobs/:id`, `DELETE /v1/blobs/:id` | The recipient (or the sender) takes a sealed image, and deletes it once it has it |
| `GET /v1/connect` | WebSocket relay. The protocol is described in `src/relay.ts` |
| `GET /v1/voice` | WebSocket voice recognition, anonymous sessions allowed. Audio goes to Doubao with the task's hot words and recent conversation. The protocol is described in `src/voice.ts` |
| `POST /v1/feedback` | File a feature request or bug as the bot, no sign-in: `{ title, body, kind?: "bug" \| "feature", install }` → `{ number, url }`. `install` is the desktop's random id; the kind becomes the `bug` or `enhancement` label. Limited per address and per installation a day (`rateLimited`); without `FEEDBACK_GITHUB_TOKEN`, `feedbackUnavailable`. See `docs/feedback.md` |
| `POST /v1/feedback/:number/plus-one` | "Me too" on an issue: `{ install }` → `{ count }`. Each installation counts once; the count is in one comment the bot keeps up to date. 30 a day per address |
| `GET /v1/feedback/search?q=` | Similar issues: `{ issues: [{ number, title, url, state }] }`, reused for five minutes |
| `GET /v1/feedback/states?numbers=1,2` | Where issues stand (at most 50): `{ states: { "1": "open" \| "done" \| "declined" \| "duplicate" } }`; ones that can't be seen are left out |
| `GET /`, `/privacy`, `/terms`, `/support` | The website at `PUBLIC_URL` (`src/site.ts`). The home and support pages use `site.*` in `locales/`; the privacy policy and terms are legal texts in `site/`, in English and Simplified Chinese only |
| `GET /install.sh`, `/install.ps1` | The one-line installers (`curl -fsSL $PUBLIC_URL/install.sh \| sh`, `irm $env:PUBLIC_URL/install.ps1 \| iex`), served from `site/`. Their messages come from `install.*` in `locales/`, copied in by `scripts/install-messages.mjs`; tests in `test/install.test.ts` |

Errors are returned as codes, for example `{ "error": "invalidPairingCode" }`, and clients show them in their own language.

## How delivery is guaranteed

Every message is first stored in an offline mailbox (the `mailbox` table). If the recipient is online it is pushed right away, and it is deleted only after the recipient sends an `ack`. When a recipient comes online, unacknowledged messages are sent again. Sending the same message ID twice stores it once. Messages older than 7 days (`MAILBOX_TTL_DAYS`) are removed automatically. Messages sent with `transient: true` (the phone opening a page from the computer's localhost) skip the mailbox: they are pushed if the recipient is online, otherwise the sender gets an `offline` error. A sender may give each message a lifetime, `ttl` (milliseconds, at most 7 days): an expired message is not sent again and is removed with the rest; `ttl: 0` is the same as `transient`. A message with `collapse` takes the place of the sender's unacknowledged messages to the same device with the same `collapse`. When a recipient reads slowly (more than 256 KB sent to it and not yet read), new messages for it only wait in its mailbox and go, in order, once it is down to 64 KB; the sender is never held up (its pings are still answered), and a full mailbox tells it with `mailboxFull`. A connection more than 8 MB behind is closed, to reconnect and get the mailbox. A `ping` is answered as soon as it arrives, not after the messages before it.

A device's mailbox holds about 10,000 messages at most (counted once every 100 while it has room; expired ones don't count); beyond that the server answers with a `mailboxFull` error. When a device comes back online, what waits goes as fast as it reads: a batch up to 256 KB, the next once it is down to 64 KB; 500 messages are looked at a time, and when all of them went and aren't acknowledged yet, the next 500 once most of those are.

With several servers (for example while the primary fails over to the backup), devices may be connected to different instances: messages still go into the shared mailbox, and PostgreSQL `LISTEN/NOTIFY` tells the instance the recipient is connected to that it should deliver them. Presence and unlinking are passed along the same way. When a `transient` message is for a device on another instance, it is put in the `relay_transient` table and that instance is told to take and push it (taken rows are deleted; rows nobody takes are removed after five minutes). A newly started instance asks the others to announce the devices connected to them again.
