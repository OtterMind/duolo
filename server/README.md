# Duolo server

English · [简体中文](README.zh-CN.md)

One service shared by all users: accounts, device pairing, and relaying messages between desktops (macOS, Windows, Linux) and phones. Code and agents stay on the user's own computer. The server passes message bodies through without parsing them; clients are meant to encrypt them end to end, so the server never sees code or conversations.

- Node 22 + TypeScript, Fastify (HTTP) + `ws` (WebSocket)
- PostgreSQL
- Sign-in uses the open-source [better-auth](https://www.better-auth.com): one-time codes by email, Google, GitHub and Apple; native clients send `Authorization: Bearer <token>`. Phones must sign in before they pair (see [docs/design/mobile-sign-in.md](../docs/design/mobile-sign-in.md)); computers stay anonymous until a signed-in phone pairs with them

## Status

In development, not ready for production:

- The mobile apps connect to it with end-to-end encryption (see [docs/mobile.md](../docs/mobile.md)). The desktop app does not connect yet; until it does, `true mobile-sandbox` runs the server with a simulated desktop.
- Sign-in codes are mailed over SMTP when `SMTP_URL` is set; without it they are only printed to the log.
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
| `DATABASE_TLS_CA_FILE` | Path to the database CA. Enables TLS with certificate and hostname verification for both pool and relay, overriding the URL SSL mode. Enable TLS on the database first. | empty |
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
| `REPORTS_ADMIN_TOKEN` | Opens the developers' endpoints for error reports and logs (`GET /v1/reports/groups`, `GET /v1/diagnostics/:id`). Empty: they answer 404 | empty |
| `REPORTS_WEBHOOK_URL` | Told when an error is seen for the first time or is suddenly common: a Feishu custom bot, or anything that takes `{ "text": "…" }`, such as Slack. Empty: nobody is told | empty |
| `REPORTS_WEBHOOK_SECRET` | The secret of the Feishu bot's signature check, if it is on | empty |
| `VOICE_ORGANIZE_BASE_URL` / `VOICE_ORGANIZE_API_KEY` / `VOICE_ORGANIZE_MODEL` | The model that turns what was said into a clean instruction (an OpenAI-compatible API; the address ends at `/v1`). If any is empty, nothing is cleaned up | empty |
| `VOICE_ORGANIZE_TIMEOUT_MS` | How long to wait for the clean-up before using what was said | `4000` |
| `APNS_KEY_P8` / `APNS_KEY_ID` / `APNS_TEAM_ID` / `APNS_TOPIC` | iPhone push notifications: the APNs key (.p8 contents; newlines may be written as `\n`), its key ID, your Apple team ID, and the app's bundle ID (`io.duolo.app`). If any is empty, nothing is sent to iPhones | empty |
| `FCM_SERVICE_ACCOUNT_JSON` | Android push notifications: the Firebase service account key (the whole JSON on one line). Empty sends nothing to Android | empty |
| `AUTH_REQUIRED` | Phones must sign in (not anonymously) to pair. `false` lets them pair without, as before accounts | `true` |
| `SMTP_URL` / `MAIL_FROM` | Where sign-in codes are mailed (`smtps://user:pass@host:465`) and who they are from. Empty `SMTP_URL` prints codes to the log | empty |
| `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` | Sign in with Google: an OAuth client with the redirect URI `$PUBLIC_URL/v1/auth/callback/google`. The server must be able to reach Google (see `OUTBOUND_PROXY`). Empty: not offered | empty |
| `GITHUB_CLIENT_ID` / `GITHUB_CLIENT_SECRET` | Sign in with GitHub: an OAuth app with the callback URL `$PUBLIC_URL/v1/auth/callback/github`. Empty: not offered | empty |
| `OUTBOUND_PROXY` | An HTTP proxy (`http://host:port`) for the outside services the server can't reach directly, such as Google from mainland China. Only `OUTBOUND_PROXY_DOMAINS` and their subdomains go through it | empty |
| `OUTBOUND_PROXY_DOMAINS` | Comma-separated domains sent through `OUTBOUND_PROXY` | `google.com,googleapis.com,github.com` |
| `APK_DIR` | A writable folder where the server keeps the Android `.apk` of the latest release and serves `/download/apk` from, for phones that can't reach GitHub (mainland China). It downloads each new one once (through `OUTBOUND_PROXY` when GitHub is listed there), checks it against the SHA-256 the release records, and keeps the previous one. Every instance keeps its own copy. Empty: `/download/apk` sends phones to GitHub | empty |
| `APPLE_APP_BUNDLE_ID` | Sign in with Apple from the iPhone app (`io.duolo.app`): the audience of Apple's id tokens. Empty: not offered | empty |
| `ADMIN_EMAILS` | Who may read the usage statistics at `/admin/stats`: addresses separated by commas. They sign in with a mailed code, for 12 hours. Taking one off the list and restarting ends its access. `REVIEW_EMAIL` is never let in. In production it needs `SMTP_URL`, or the server doesn't start. Empty: there is no such page | empty |
| `REVIEW_EMAIL` / `REVIEW_CODE` | An account for app review: this address signs in with this 6-digit code, and no mail is sent | empty |

## API

| Endpoint | Description |
|---|---|
| `POST /v1/auth/email-otp/send-verification-otp` | Send a sign-in code: `{ email, type: "sign-in" }`. The email language follows `Accept-Language`. An address gets at most 5 codes an hour (`tooManyCodes`) |
| `POST /v1/auth/sign-in/email-otp` | Sign in with the code: `{ email, otp }` → `{ token, user }`. The first sign-in creates the account |
| `POST /v1/auth/sign-in/anonymous` | Get an anonymous session without signing up → `{ token, user }`. Desktops use it for voice input and pairing; a signed-in phone that pairs takes it into its account |
| `POST /v1/auth/sign-in/social` | Sign in with Apple's id token from the iPhone: `{ provider: "apple", idToken: { token, nonce } }` → `{ token, user }` |
| `GET /v1/account/options` | `{ required, methods }`: whether phones must sign in to pair, and the ways they can (`apple`, `google`, `github`, `email`) |
| `GET /v1/account/native/start?provider&challenge` | The phone's browser starts signing in with Google or GitHub; `challenge` is the base64url SHA-256 of a verifier the phone keeps. Comes back to `duolo://signed-in?flow=…` (or `&error=signInFailed`) |
| `POST /v1/account/native/exchange` | The phone takes the session the browser left: `{ flow, verifier }` → `{ token }`, once |
| `GET /v1/account`, `DELETE /v1/account` | Who is signed in; deleting the account removes its devices (computers sign in anew, anonymously), sessions and data |
| `POST /v1/account/adopt` | Takes a computer the phone paired before signing in into the account: `{ token }`, the phone's token for that computer. `pairingOtherAccount` when it is in another one |
| `POST /v1/account/sign-out` | Ends the account session (not a device's) |
| `POST /v1/devices` | Register the current device: `{ name, platform: "mac" \| "windows" \| "linux" \| "ios" \| "android", publicKey }` |
| `GET /v1/devices` | My devices, their public keys, and whether they are online |
| `DELETE /v1/devices/:id` | Remove a device: its session is revoked and its connection closed |
| `PUT /v1/devices/me/push` | Report a push token: `{ kind: "apns" \| "fcm", token, sandbox?, locale? }`. `sandbox` is for development iPhone builds; `locale` picks the language of the fallback text. `DELETE` stops notifications |
| `POST /v1/push` | Computers only: notify a paired phone, `{ to, id, body, collapse? }` → `{ sent }`. `body` is encrypted like a relayed message (at most 2 KB). `collapse` (optional, at most 64 of `A-Z a-z 0-9 _ -`) goes to APNs as `apns-collapse-id`, so a phone shows only the newest push of a task; the computer derives it from a key the server doesn't have. The server skips phones online on any instance and forgets invalid tokens. Each computer and phone pair gets 60 delivery attempts per 10 minutes. HTTP 429 includes `Retry-After`. A provider failure returns HTTP 424 with `sent: false` |
| `POST /v1/reports` | Error reports from Duolo's apps, without an account: `{ reports: [{ day, count, record }] }`, at most 20 (samples in `mobile/contract/reports.json`). Any unknown field refuses the whole request. Kept 30 days. Neither this request nor the ones below for diagnostics are logged, and addresses are not stored |
| `POST /v1/diagnostics` | Logs a user chose to send: `{ body }` → `{ id, key }`. Kept 14 days |
| `DELETE /v1/diagnostics/:id` | Deletes them, with the `key` in the `Duolo-Key` header |
| `GET /v1/reports/groups`, `GET /v1/reports/groups/:id`, `GET /v1/diagnostics/:id` | For the developers, with `Authorization: Bearer <REPORTS_ADMIN_TOKEN>`: errors by how often they are reported, one error's latest reports, and the logs of a number |
| `POST /v1/pairings` | Desktop creates a one-time pairing code (valid for 10 minutes) to show as a QR code. Phones get `desktopOnly` |
| `POST /v1/pairings/claim` | A phone pairs with the pairing code: `{ code, device }` → `{ token, device, desktop }` (includes the desktop's public key; `token` is the phone's own for this computer). Signed in (`Authorization`), the computer joins the phone's account; `signInRequired` without, where `AUTH_REQUIRED`; `pairingOtherAccount` when the computer is in another account |
| `PUT /v1/blobs/:id` | Keep an image sealed by the sending device (the body, `application/octet-stream`) for the device in the `Duolo-To` header, one of the user's. The key to open it goes only inside an end-to-end encrypted command (see `docs/design/attachments.md`). `id` is 16 to 64 of `A-Z a-z 0-9 _ -`; sending the same image again is fine, another one with a taken id gets `exists`. At most `BLOB_MAX_MB` each, `BLOB_QUOTA_MB` of a user's waiting (`blobQuotaExceeded`), 60 a minute per device. Kept as long as messages (`MAILBOX_TTL_DAYS`) |
| `GET /v1/blobs/:id`, `DELETE /v1/blobs/:id` | The recipient (or the sender) takes a sealed image, and deletes it once it has it |
| `GET /v1/connect` | WebSocket relay. The protocol is described in `src/relay.ts` |
| `GET /v1/voice` | WebSocket voice recognition, anonymous sessions allowed. Only audio goes to Doubao for recognition. Legacy task hints are discarded. The protocol is described in `src/voice.ts` |
| `POST /v1/stats` | Usage statistics from desktops whose users didn't turn them off, no sign-in: `{ install, version, platform, days: [{ day, opened, active, tokens: [{ agent, input, cacheRead, cacheWrite, output }] }] }`. Each day comes as totals and the biggest is kept, so sending again is harmless. See [Usage statistics](#usage-statistics) |
| `GET /`, `/privacy`, `/terms`, `/support` | The website at `PUBLIC_URL` (`src/site.ts`). The home and support pages use `site.*` in `locales/`; the privacy policy and terms are legal texts in `site/`, in English and Simplified Chinese only |
| `GET /app` | The phone app QR code on the website and in the desktop app: an iPhone goes to the App Store; Android gets a page with Google Play and the `.apk` (the `.apk` first in Chinese or with `APK_DIR`); a chat app's built-in browser (WeChat, QQ, DingTalk, Weibo) is asked to open the page in the browser; anything else goes to `/download#phone` |
| `GET /v1/app/latest` | The newest phone apps, which the apps ask once a day to offer an update: `{ ios: { version, url } \| null, android: { version, url, sha256? } \| null }`. `ios` is the App Store version (looked up hourly); `android` is the `.apk` at `/download/apk` (the one in `APK_DIR`, else the latest release's). An Android app installed by Google Play ignores it |
| `GET /install.sh`, `/install.ps1` | The one-line installers (`curl -fsSL $PUBLIC_URL/install.sh \| sh`, `irm $env:PUBLIC_URL/install.ps1 \| iex`), served from `site/`. Their messages come from `install.*` in `locales/`, copied in by `scripts/install-messages.mjs`; tests in `test/install.test.ts` |

Errors are returned as codes, for example `{ "error": "invalidPairingCode" }`, and clients show them in their own language.

## Usage statistics

Desktops report the days they were used and the tokens used in Duolo's tasks (`src/stats.ts`, `crates/duolo-host/src/stats.rs`), unless the user turned it off. Kept for 400 days.

Admins (`ADMIN_EMAILS`) read them at `/admin/stats` (`src/admin.ts`, `site/admin/`): daily, 7-day and 30-day active installations, new ones, tokens by day and agent, systems and versions, with a CSV export. It shows totals only, never installation ids, and is in Chinese only. Or with SQL:

```sql
-- Daily active installations (`active`: the user did something; `opened`: the window was in front) and tokens
select * from stats_daily limit 30;
-- Tokens by day and agent
select * from stats_daily_tokens order by day desc, total desc;
```

- An installation is a computer, not a person. Users who turned it off aren't counted, and anyone can post to the endpoint: take the numbers as estimates. What one address can add is limited (`src/stats.ts`), an installation counts for at most 20 billion tokens a day, and agents missing from `site/agents/names.json` count as `other`.
- Days are the user's local ones; "today" on the page is Beijing's. A day's tokens are complete once each desktop has reported on a later day; one that was offline reports up to 30 days late.
- Each deployment has its own database: add the numbers of all of them up.

## How delivery is guaranteed

When a phone is offline, the desktop keeps its conversation history locally. The phone fetches updates from the computer when both reconnect. Task events and overviews use transient delivery. The computer can still request a separate encrypted notification through APNs or FCM, valid for up to 24 hours.

When the computer is offline, a connected phone can queue encrypted instructions, including typed messages, for up to seven days. The desktop gives command results a two-minute lifetime. The relay stores reliable messages as ciphertext in `mailbox`, forwards them immediately if the device is online, and deletes the corresponding rows on `ack`. Expired rows and old encrypted attachments are removed by an hourly cleanup job. This does not purge independent backups.

When a recipient comes online, unacknowledged messages are sent again. Sending the same message ID twice stores it once. Messages older than 7 days (`MAILBOX_TTL_DAYS`) are removed automatically. Messages sent with `transient: true` (the phone opening a page from the computer's localhost) skip the mailbox: they are pushed if the recipient is online, otherwise the sender gets an `offline` error. A sender may give each message a lifetime, `ttl` (milliseconds, at most 7 days): an expired message is not sent again and is removed with the rest; `ttl: 0` is the same as `transient`. A message with `collapse` takes the place of the sender's unacknowledged messages to the same device with the same `collapse`. When a recipient reads slowly (more than 256 KB sent to it and not yet read), new messages for it only wait in its mailbox and go, in order, once it is down to 64 KB; the sender is never held up (its pings are still answered), and a full mailbox tells it with `mailboxFull`. A connection more than 8 MB behind is closed, to reconnect and get the mailbox. A `ping` is answered as soon as it arrives, not after the messages before it.

A device's mailbox holds about 10,000 messages at most (counted once every 100 while it has room; expired ones don't count); beyond that the server answers with a `mailboxFull` error. When a device comes back online, what waits goes as fast as it reads: a batch up to 256 KB, the next once it is down to 64 KB; 500 messages are looked at a time, and when all of them went and aren't acknowledged yet, the next 500 once most of those are.

With several servers (for example while the primary fails over to the backup), devices may be connected to different instances: messages still go into the shared mailbox, and PostgreSQL `LISTEN/NOTIFY` tells the instance the recipient is connected to that it should deliver them. Presence and unlinking are passed along the same way. When a `transient` message is for a device on another instance, it is put in the `relay_transient` table and that instance is told to take and push it (taken rows are deleted; the hourly cleanup removes unclaimed rows older than five minutes). A newly started instance asks the others to announce the devices connected to them again.
