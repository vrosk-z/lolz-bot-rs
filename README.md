# lolz-bot-rs

Self-hosted Telegram bot for the Lolzteam forum written in Rust. It bumps your threads when the API allows it, watches threads for replies and bumps, tracks forum listings for bump analytics and new threads, polls private messages, and stores runtime settings in SQLite. Single owner, single process, one SQLite file.

## Features

- **Auto-bump**: `/bump add <url|id>` reads `bump.next_available_time` from `GET /threads/{id}` and calls `POST /threads/{id}/bump` only when `bump.can == true`. There are no hardcoded cooldown timers.
- **Thread subscriptions**: `/watch <url|id> [all|replies|bumps]` starts from the current thread state, so old replies and bumps are not replayed.
- **Forum tracker and analytics**: `/forums add <id>` polls listing pages, logs `bump_events`, and tracks positions (`/top`, `/bumps`). The first listing per forum is a silent baseline.
- **Competitor bump alerts**: `/forums alert <id> off|above|all`. `above` fires when a competitor lands at or above your best thread in the forum, or in the top 10 when you have no thread there.
- **New-thread alerts**: `/forums new <id> on|off` notifies about newly created open threads after the initial baseline. Only threads created within the last 24 hours are reported; the first-post text is capped at 3000 characters and deduplicated by `new_thread:{thread_id}`.
- **Forum private messages**: `/pm` lists conversations, `/pm show <id>` renders recent messages, `/pm reply <id> <text>` sends a reply, `/pm read <id>` marks a conversation read, and `/pm start <user|@username> <text>` opens a conversation. The first successful PM poll stores cursors without notifying about old messages. Later polls notify only about unread non-system messages above the stored cursor, deduplicated by `pm:{conversation_id}:{message_id}`. The bot never marks conversations read on its own.
- **Transactional outbox**: state changes and the events they produce are committed in one SQLite `BEGIN IMMEDIATE` transaction with deterministic dedup keys. Delivery supports quiet hours (MSK), global pause, HTTP 429 retry delays, and retry caps.
- **Inline control panel**: only `ADMIN_ID` in a private chat is accepted.

The Lolzteam API token needs the `read`, `post`, and `conversate` scopes. Without `conversate`, the conversation endpoints return HTTP 403 and the error is shown in `/status` and in replies to `/pm` commands.

## Architecture

```text
Telegram (long polling)        Lolzteam API
        |                               ^
        v                               |
  bot/router.rs  -----------------------+
        |                               |
        v                               |
  +-------------------------------------+----+
  |  jobs/                                   |
  |    tracker.rs   listings -> events       |
  |    poller.rs    subscriptions -> events  |
  |    bumper.rs    bump.next_available_time |
  |    pm.rs        unread conversations     |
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
| `domain/` | Pure types and rules with no I/O: thread refs, bump rules, watch events, quiet hours, settings validation, event payloads and dedup keys, callbacks. |
| `lolz/` | Typed Lolzteam API client (`reqwest`), wire models, sanitized errors. |
| `telegram/` | Thin Bot API client (`frankenstein`) with sanitized errors and inline keyboard helpers. |
| `storage/` | SQLite setup and repositories: settings, job state, forums, subscriptions, bump threads, thread cache, bump events, analytics, PM cursors, outbox. |
| `jobs/` | Five background loops sharing `AppContext`: tracker, poller, bumper, PM poller, notifier. |
| `presentation/` | Pure HTML renderers and MSK time formatting. |
| `bot/` | Slash command parser and update router. |
| `app.rs` | Composition root, task supervision, graceful shutdown, `check` command. |

Observed endpoints, scopes, and quirks are documented in [docs/API.md](docs/API.md).

### Design notes

- `bump.next_available_time` is the cooldown source of truth; the bot caches it and skips threads whose next bump is in the future.
- Tracker ingest, poller cursors with events, bump success with its outbox event, and PM cursors with notifications are each committed atomically.
- One SQLite connection serializes short writes (`WAL`, `synchronous = FULL`, `foreign_keys = ON`, `busy_timeout = 10s`). No transaction spans network I/O.
- Background jobs are supervised: an unexpected exit or panic cancels the bot and fails the process instead of degrading silently.
- HTTP transports are thin wrappers with explicit error mapping; tests mock HTTP rather than modules.

## Configuration

Copy `.env.example` to `.env` (mode `0600`):

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `ADMIN_ID` | yes | - | Owner Telegram user id (private chat only). |
| `TG_BOT_TOKEN` | yes | - | Telegram bot token from BotFather. |
| `LOLZ_API_TOKEN` | yes | - | Lolzteam API token with `read`, `post`, and `conversate` scopes. |
| `DB_PATH` | no | `data/lolz-bot.db` | SQLite database path (parent directory is created automatically). |
| `LOLZ_API_BASE_URL` | no | `https://prod-api.lolz.live` | Override for tests or a proxy. |
| `TG_API_BASE_URL` | no | `https://api.telegram.org` | Override for tests or a local Bot API server. |
| `LOG_LEVEL` | no | `info` | `tracing` filter. |

Standard `HTTP_PROXY` and `HTTPS_PROXY` variables are honored by `reqwest` (`system-proxy`). A present but malformed `.env` is a startup error; a missing `.env` is ignored.

### Runtime settings (SQLite)

| Key | Default | Range / values |
| --- | --- | --- |
| `sub_poll_interval_sec` | `180` | `60..3600` |
| `track_interval_sec` | `300` | `60..3600` |
| `track_pages` | `3` | `1..5` pages of 20 threads |
| `bump_poll_interval_sec` | `60` | `30..3600` |
| `pm_poll_interval_sec` | `60` | `30..3600` |
| `pm_alerts` | `on` | `on` or `off` |
| `quiet_hours` | `off` | `off` or `HH:MM-HH:MM` (MSK, midnight wrap supported) |
| `paused` | `0` | Managed via `/pause` and `/resume` |

## Bot commands

| Command | Action |
| --- | --- |
| `/menu` | Main inline panel with positions, dialogs, settings, and status buttons. |
| `/thread <url\|id>` | Thread card with watch/bump actions. |
| `/watch <url\|id> [all\|replies\|bumps]` | Subscribe from the current state. |
| `/unwatch <url\|id>` | Remove a subscription. |
| `/subs` | List subscriptions. |
| `/forums` | List tracked forums, bump alert modes, and new-thread toggles. |
| `/forums add <id>` / `remove <id>` | Add or remove a tracked forum. |
| `/forums alert <id> off\|above\|all` | Set competitor bump alert mode. |
| `/forums new <id> on\|off` | Toggle new-thread alerts for a tracked forum. |
| `/bump` | List auto-bump threads and cooldowns. |
| `/bump add <url\|id>` / `remove <url\|id>` | Manage auto-bump threads. |
| `/bump now <url\|id>` | Manual bump with confirmation button. |
| `/top [forum_id]` | Top bumpers over 7 days. |
| `/bumps [forum_id]` | Recent detected bumps. |
| `/pm` | List recent conversations with open buttons. |
| `/pm show <id>` | Show recent messages of a conversation. |
| `/pm reply <id> <text>` | Send a reply to a conversation. |
| `/pm read <id>` | Mark a conversation read on the forum. |
| `/pm start <id\|@username> <text>` | Start or reopen a conversation and send a message. |
| `/settings` / `/settings set <key> <value>` | Show or update runtime settings. |
| `/status` | Counters, timestamps, last errors for all jobs, Telegram offset. |
| `/pause`, `/resume` | Pause or resume notifications. |

Thread references accept numeric ids or `lolz.team`, `lolz.live`, `lolz.guru` thread URLs (including `slug.<id>`).

## Build and run

```sh
cp .env.example .env   # fill ADMIN_ID, TG_BOT_TOKEN, LOLZ_API_TOKEN
cargo build --release
./target/release/lolz-bot check   # validates config, Telegram token, and Lolz API token
./target/release/lolz-bot serve
```

Pass `--env-file PATH` to override `.env` discovery.

### Podman and systemd

`deploy/lolz-bot.service` runs the container built from `Dockerfile` with `--network=host` (no listening ports, works with host-loopback proxies), `--read-only`, `--cap-drop=ALL`, `--security-opt=no-new-privileges`, UID `10001`, and memory/CPU/PID limits:

```sh
podman build --build-arg CARGO_BUILD_JOBS=1 -t localhost/lolz-bot:local .
install -d -m 0700 -o 10001 -g 10001 /var/lib/lolz-bot
install -d -m 0700 /etc/lolz-bot
# populate /etc/lolz-bot/lolz-bot.env (mode 0600)
podman run --rm --network=host --env-file /etc/lolz-bot/lolz-bot.env \
  -v /var/lib/lolz-bot:/data:Z localhost/lolz-bot:local check
install -m 0644 deploy/lolz-bot.service /etc/systemd/system/lolz-bot.service
systemctl daemon-reload && systemctl enable --now lolz-bot.service
```

Migrations are embedded in the binary and applied automatically on startup. Rebuild the container after pulling changes.

## Checks

```sh
./scripts/verify-local.sh          # fmt, clippy -D warnings, tests, deny, shellcheck, systemd unit
./scripts/verify-local.sh --release
```

The test suite runs offline and covers:

- `proptest` invariants for thread references, callbacks, bump rules, and settings.
- SQLite repositories and migrations on temporary files.
- `mockito` contract tests for the Lolzteam and Telegram clients.
- Job-level tests for tracker baselines, bump deduplication, poller cursors, bumper backoff, PM cursors, notifier pause/quiet hours, and rate limits.
- End-to-end tests in `tests/e2e.rs`: the compiled `lolz-bot` binary runs against local scripted Telegram and Lolzteam HTTP servers, covering commands, callbacks, private messages, background event delivery, graceful shutdown, and the `check` command.

## Limitations

- Single owner only (`ADMIN_ID` in a private chat).
- Forum private messages poll the first 50 conversations returned by `GET /conversations`; notifications cover unread non-system messages, while edits, deletions, and searching history are not handled.
- New-thread and PM alerts rely on polling, so items created and deleted between polls are missed.
- The bot reads conversations but never marks them read automatically.

## License

[MIT](LICENSE)
