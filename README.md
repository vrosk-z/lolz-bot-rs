# lolz-bot-rs

Self-hosted Telegram bot for the Lolzteam forum: bumps your threads when the API says they are
due, watches any thread by id or URL for replies and bumps, tracks forum listings to build bump
analytics, and keeps every setting in SQLite. Single owner, single process, one SQLite file.

## Features

- **Auto-bump** — add your threads with `/bump add <url|id>`. The bumper reads
  `bump.next_available_time` from `GET /threads/{id}` and only sends `POST /threads/{id}/bump`
  when the API reports `bump.can == true`. No hardcoded 18h/36h cooldown.
- **Thread subscriptions** — `/watch <url|id> [all|replies|bumps]`. A subscription starts from
  the current thread state, so existing replies and the last bump are not replayed. New replies
  arrive as a single message or a digest, bumps as one event.
- **Forum tracker and analytics** — `/forums add <id>` polls listing pages and records bump
  events (`bump_events`) plus current positions. `/top` shows who bumps most with observed
  intervals, `/bumps` shows recent bumps. The first listing per forum is a silent baseline.
- **Optional competitor alerts** — `/forums alert <id> off|above|all`. `above` fires when a
  competitor lands at or above your best thread in the forum (or in the top 10 when you have no
  thread there).
- **Notification discipline** — every event goes through a transactional outbox with a
  deterministic dedup key. Restarts do not duplicate messages. Quiet hours (MSK), global pause,
  Telegram rate-limit backoff, and retry caps prevent spam and retry storms.
- **Telegram control panel** — inline menu for positions, subscriptions, forums, settings, and
  manual bump confirmation. Only `ADMIN_ID` in a private chat is accepted.
- **Runtime settings in the database** — `/settings set <key> <value>`. The `.env` file only
  carries credentials and the database path.

Forum private messages (read/send, reply-to-author) are planned as a separate feature; the token
for it needs the `conversate` scope. The v1 token needs `read` and `post`.

## Architecture

```
Telegram (long polling)        Lolzteam API (300 GET/min)
        |                               ^
        v                               |
  bot/router.rs  -----------------------+
        |                               |
        v                               |
  +-------------------------------------+----+
  |  jobs/                                   |
  |    tracker.rs   listings -> bump_events  |
  |    poller.rs    subscriptions -> events  |
  |    bumper.rs    bump.next_available_time |
  |    notifier.rs  outbox -> Telegram       |
  +------------------------------------------+
        |                 ^
        v                 |
  storage/ (SQLite, WAL, single connection, BEGIN IMMEDIATE)
        |
  domain/ (pure rules: bump policy, URL parser, settings, event keys, callbacks)
```

| Module | Responsibility |
| --- | --- |
| `domain/` | Pure types and rules with no I/O: thread references, bump due/backoff rules, watch events, quiet hours, setting validation, event payloads and dedup keys, callback encoding, text helpers. |
| `lolz/` | Typed Lolzteam API client, wire models, sanitized errors (`RateLimited`, `Forbidden`, `BadRequest`, ...). |
| `telegram/` | Thin Bot API client on `frankenstein` with sanitized error mapping and inline keyboard helpers. |
| `storage/` | SQLite connection setup and repositories for settings, job state, forums, subscriptions, bump threads, thread cache, bump events, analytics queries, and the outbox. |
| `jobs/` | Four background loops sharing `AppContext`: tracker, subscription poller, bumper, notifier. |
| `presentation/` | Pure HTML view renderers and MSK time formatting. All views are unit-tested. |
| `bot/` | Slash command parser and update router. |
| `app.rs` | Composition root, task supervision, graceful shutdown, `check` command. |

### Data flow

1. **Tracker** fetches listing pages for tracked forums, compares `last_bump_date` and position
   with cached rows, inserts a `bump_events` row inside `BEGIN IMMEDIATE`, and enqueues an outbox
   event if the thread is watched or the forum alert mode matches.
2. **Poller** checks due subscriptions: `GET /threads/{id}` for bump state, then
   `GET /posts?thread_id=...` only when `last_post_id` advanced. Cursors advance in the same
   transaction as the outbox insert.
3. **Bumper** skips threads whose cached `next_available_at` is in the future, re-reads due
   threads, and bumps only when `bump.can` allows it. After a successful bump it refreshes the
   thread to store the next availability and queues one `own_bump` event.
4. **Notifier** renders due outbox rows and sends them to the owner. Delivery failures back off
   exponentially; HTTP 429 honors `retry_after`; quiet hours defer rows to the end of the window.
5. **Bot** handles commands and callbacks. Read commands answer immediately; manual bumps and
   subscriptions validate against the API first.

### Why these choices

- **API cooldown as the source of truth.** `bump.next_available_time` already encodes the
  account's bump tier and paid bump items. Caching it locally avoids polling the API every cycle
  and eliminates the old hardcoded 1085-minute timer.
- **Outbox instead of direct sends.** Events are committed with the state change that produced
  them. A crash between commit and Telegram delivery replays from SQLite; `UNIQUE(dedup_key)`
  collapses duplicates from overlapping sources (poller, tracker, manual bump).
- **Local subscriptions instead of native thread follow.** Watching does not mutate the forum
  account and supports event filters per thread. Native `GET /threads/followed` remains available
  if syncing is needed later.
- **One SQLite connection.** Every write is short and serialized (`max_connections(1)`,
  `BEGIN IMMEDIATE`, WAL, `synchronous=FULL`). No transaction spans network I/O. The load is one
  owner with a handful of threads, so this is simpler and safer than a pool.
- **Thin transport layer.** The Lolz client is `reqwest` with explicit error mapping; the
  Telegram client wraps `frankenstein` and maps errors to a small enum. Tests mock HTTP with
  `mockito` instead of mocking modules.

## Configuration

Create `.env` from `.env.example` (mode `0600`):

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `ADMIN_ID` | yes | — | Telegram user id of the owner. Private chat id equals this id. |
| `TG_BOT_TOKEN` | yes | — | Telegram bot token from BotFather. |
| `LOLZ_API_TOKEN` | yes | — | Lolzteam API token (`read`, `post`; `conversate` later for PM). |
| `DB_PATH` | no | `data/lolz-bot.db` | SQLite database file. Parent directories are created. |
| `LOLZ_API_BASE_URL` | no | `https://prod-api.lolz.live` | Override for tests or a proxy. |
| `TG_API_BASE_URL` | no | `https://api.telegram.org` | Override for tests or a local Bot API server. |
| `LOG_LEVEL` | no | `info` | `tracing` filter. |

Standard `HTTPS_PROXY` / `HTTP_PROXY` variables are honored by `reqwest` (`system-proxy`
feature), so a proxy can be supplied by the systemd environment without extra configuration.

## Bot commands

| Command | Action |
| --- | --- |
| `/menu` | Main panel with inline buttons. |
| `/thread <url\|id>` | Thread card: title, author, counts, position, watch/bump actions. |
| `/watch <url\|id> [all\|replies\|bumps]` | Subscribe from the current thread state. |
| `/unwatch <url\|id>` | Remove a subscription. |
| `/subs` | List subscriptions with event filters. |
| `/forums` | List tracked forums and alert modes. |
| `/forums add <id>` / `remove <id>` / `alert <id> off\|above\|all` | Manage tracked forums. |
| `/bump` | List auto-bump threads and cooldowns. |
| `/bump add <url\|id>` / `remove <url\|id>` | Manage auto-bump threads. |
| `/bump now <url\|id>` | Manual bump with confirmation button. |
| `/top [forum_id]` | Top bumpers over 7 days. |
| `/bumps [forum_id]` | Recent detected bumps. |
| `/settings` / `/settings set <key> <value>` | Show or update runtime settings. |
| `/status` | Counters, timestamps, last errors, Telegram offset. |
| `/pause`, `/resume` | Pause or resume background notifications. |

Thread references accept a numeric id or `lolz.team`, `lolz.live`, `lolz.guru` thread URLs,
including `slug.<id>` links.

### Settings stored in SQLite

| Key | Default | Range / values |
| --- | --- | --- |
| `sub_poll_interval_sec` | `180` | `60..3600` |
| `track_interval_sec` | `300` | `60..3600` |
| `track_pages` | `3` | `1..5` pages of 20 threads |
| `bump_poll_interval_sec` | `60` | `30..3600` (re-check of unknown cooldowns) |
| `quiet_hours` | `off` | `off` or `HH:MM-HH:MM` in MSK, midnight wrap supported |
| `paused` | `0` | Set by `/pause` and `/resume` |

## Build and run

```sh
cp .env.example .env   # fill ADMIN_ID, TG_BOT_TOKEN, LOLZ_API_TOKEN
cargo build --release
./target/release/lolz-bot check   # validates config, Telegram token, and Lolz API token
./target/release/lolz-bot serve
```

`--env-file PATH` loads an explicit env file. Without it, `.env` in the working directory is
loaded when present, then process environment variables are used.

## Verification

```sh
./scripts/verify-local.sh          # fmt, clippy -D warnings, tests, deny, shellcheck, systemd unit
./scripts/verify-local.sh --release
```

The test suite runs offline: pure domain invariants with `proptest`, SQLite repositories on
temporary files, HTTP contract tests against `mockito` for the Lolz client, and job-level tests
for tracker baselines, bump dedup, poller cursors, bumper cooldowns, manual bumps, and notifier
pause/quiet-hours behavior.

## Deployment

`deploy/lolz-bot.service` runs the bot inside an isolated Podman container built from `Dockerfile`:

```sh
podman build --build-arg CARGO_BUILD_JOBS=1 -t localhost/lolz-bot:local .
install -d -m 0700 -o 10001 -g 10001 /var/lib/lolz-bot
install -d -m 0700 /etc/lolz-bot
# populate /etc/lolz-bot/lolz-bot.env (mode 0600) with ADMIN_ID, TG_BOT_TOKEN, LOLZ_API_TOKEN
# and HTTP_PROXY/HTTPS_PROXY if the host routes outbound traffic through a local proxy
podman run --rm --network=host --env-file /etc/lolz-bot/lolz-bot.env \
  -v /var/lib/lolz-bot:/data:Z localhost/lolz-bot:local check
install -m 0644 deploy/lolz-bot.service /etc/systemd/system/lolz-bot.service
systemctl daemon-reload && systemctl enable --now lolz-bot.service
```

The unit uses `--network=host` (no listening ports are opened) so host-loopback proxies work
directly, while keeping `--read-only`, `--cap-drop=ALL`, `--security-opt=no-new-privileges`,
non-root UID `10001`, and strict memory/CPU/PID limits. `DB_PATH` is set to `/data/lolz-bot.db`.

## API reference

Observed endpoints, scopes, response fields, and the planned forum PM endpoints are documented in
[`docs/API.md`](docs/API.md).

## License

MIT
