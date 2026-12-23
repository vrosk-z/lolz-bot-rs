# lolz-bot-rs

Self-hosted Telegram bot for the Lolzteam forum written in Rust. Single owner, single process, one SQLite file. Uses Telegram Bot API 10.5 Rich Messages (tables, collapsible quotes, colored buttons) with RU/EN switching.

![lolz-bot-rs overview](docs/media/overview-en-dark.png)

More screenshots live in `docs/media/`: every view sheet in RU and EN, dark and light modes, and the three preview color themes (blue default, orange, green).

## Features

- **Auto-bump**: reads `bump.next_available_time` from `GET /threads/{id}` and calls `POST /threads/{id}/bump` only when `bump.can == true`. After a bump it resolves the new listing position, so notifications show `#current ← #previous` (or `#current`).
- **Thread subscriptions**: `/watch <url|id> [all|replies|bumps]` starts from the current thread state without replaying history.
- **Forum tracker and analytics**: `/forums add <id>` logs bumps and tracks positions (`/top`, `/bumps`). First poll per forum is a silent baseline, including empty forums. Widening `track_pages` baselines newly included pages silently while new threads on already-tracked pages still alert.
- **Competitor and new-thread alerts**: `/forums alert <id> off|above|all` for bumps; `/forums new <id> on|off` for new open threads created within 24h.
- **Transactional outbox**: state updates and events commit together in `BEGIN IMMEDIATE` transactions with dedup keys, quiet hours and timestamps in the configured UTC offset, global pause, HTTP 429 retry delays, and daily pruning (30d outbox/cache, 90d bump history).
- **UI and i18n**: tables for panels and analytics, `<blockquote expandable>` for long posts and `<details>` for reply digests, colored buttons (`primary`, `success`, `danger`), first-run RU/EN picker on `/start` followed by a short token memo, button-driven navigation with confirmations for destructive actions, UTC timezone and quiet-hours controls plus the token rotation guide in Settings (token stays in `.env` only), localized Telegram command menus, and a `Команды` / `Commands` reference tab.

Access is restricted to `ADMIN_ID` in a private chat. The Lolzteam token requires `read` and `post` scopes ([account/api](https://lolz.live/account/api)).

## Layout

| Path | Responsibility |
| --- | --- |
| `src/domain/` | Pure rules: thread refs, bump policy, callbacks, i18n (`Lang`), settings, event payloads and dedup keys. |
| `src/lolz/` | Typed Lolzteam API client (`reqwest`), wire models, sanitized errors. |
| `src/telegram/` | Bot API 10.5 client (`frankenstein`), Rich Messages, styled inline keyboard helpers, sanitized errors. |
| `src/storage/` | SQLite (`WAL`, `synchronous = FULL`, `foreign_keys = ON`, single connection), migrations, outbox, pruning. |
| `src/jobs/` | Background loops: tracker, poller, bumper, notifier. |
| `src/presentation/` | Pure Rich HTML view renderers (RU/EN) and configured-offset time formatting. |
| `src/bot/` | Slash command parser and update router. |
| `src/app.rs` | Composition root, task supervision, graceful shutdown, `check` command. |

API endpoints and quirks are documented in [docs/API.md](docs/API.md).

## Configuration

Copy `.env.example` to `.env` (mode `0600`). A present but malformed `.env` fails startup.

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `ADMIN_ID` | yes | - | Owner Telegram user id (private chat only). |
| `TG_BOT_TOKEN` | yes | - | Telegram bot token from BotFather. |
| `LOLZ_API_TOKEN` | yes | - | Lolzteam API bearer token (`read`, `post`). |
| `DB_PATH` | no | `data/lolz-bot.db` | SQLite database path. |
| `LOLZ_API_BASE_URL` | no | `https://prod-api.lolz.live` | Override for tests or a proxy. |
| `TG_API_BASE_URL` | no | `https://api.telegram.org` | Override for tests or a local Bot API server. |
| `LOG_LEVEL` | no | `info` | `tracing` filter. |

Standard `HTTP_PROXY` and `HTTPS_PROXY` variables are honored.

### Runtime settings (SQLite)

| Key | Default | Values |
| --- | --- | --- |
| `sub_poll_interval_sec` | `180` | `60..3600` |
| `track_interval_sec` | `300` | `60..3600` |
| `track_pages` | `3` | `1..5` (20 threads/page) |
| `bump_poll_interval_sec` | `60` | `30..3600` |
| `quiet_hours` | `off` | `off` or `HH:MM-HH:MM` in the configured UTC offset |
| `utc_offset_min` | `180` | UTC offset in minutes, `-720..840` (managed in Settings) |
| `paused` | `0` | Managed via `/pause` and `/resume` |
| `lang` | `ru` | `ru` or `en` |

## Commands

| Command | Action |
| --- | --- |
| `/menu` | Main panel with section buttons, pause/resume, status, and refresh. |
| `/thread <url\|id>` | Thread card with watch and bump actions. |
| `/watch <url\|id> [all\|replies\|bumps]` | Subscribe from current state. |
| `/unwatch <url\|id>` | Remove a subscription. |
| `/subs` | List subscriptions. |
| `/forums [add\|remove <id>\|alert <id> off\|above\|all\|new <id> on\|off]` | Manage tracked forums and alerts. |
| `/bump [add\|remove\|now <url\|id>]` | Manage auto-bump threads or trigger a confirmed bump. |
| `/top [forum_id]`, `/bumps [forum_id]` | 7-day bumper ranking and recent bumps. |
| `/settings [set <key> <value>]` | Show or update runtime settings. |
| `/lang [ru\|en]` | Switch or toggle interface language. |
| `/status` | Job timestamps, counters, queue size, last errors, and delivery status. |
| `/pause`, `/resume` | Pause or resume notifications. |

Thread references accept numeric IDs or `lolz.team`, `lolz.live`, and `lolz.guru` thread URLs.

## Run

Prebuilt Linux binary from [GitHub Releases](https://github.com/vrosk-z/lolz-bot-rs/releases) (`ubuntu-22.04`, glibc 2.35):

```sh
VER=vX.Y.Z   # replace with the latest release tag
BASE="https://github.com/vrosk-z/lolz-bot-rs/releases/download/${VER}"
curl -fsSLO "${BASE}/lolz-bot-${VER}-x86_64-unknown-linux-gnu.tar.gz"
curl -fsSLO "${BASE}/SHA256SUMS"
sha256sum -c SHA256SUMS
tar -xzf "lolz-bot-${VER}-x86_64-unknown-linux-gnu.tar.gz"
cd "lolz-bot-${VER}-x86_64-unknown-linux-gnu"
cp .env.example .env && chmod 600 .env
# set ADMIN_ID, TG_BOT_TOKEN, LOLZ_API_TOKEN in .env
./lolz-bot check
./lolz-bot serve
```

From source (requires Rust `1.100+`, see `rust-toolchain.toml`):

```sh
git clone https://github.com/vrosk-z/lolz-bot-rs.git
cd lolz-bot-rs
cp .env.example .env && chmod 600 .env
# set ADMIN_ID, TG_BOT_TOKEN, LOLZ_API_TOKEN in .env
cargo build --release --locked
./target/release/lolz-bot check
./target/release/lolz-bot serve
```

Pass `--env-file PATH` to override `.env` discovery.

### Podman and systemd

```sh
git clone https://github.com/vrosk-z/lolz-bot-rs.git
cd lolz-bot-rs
podman build --build-arg CARGO_BUILD_JOBS=1 -t localhost/lolz-bot:local .
install -d -m 0700 -o 10001 -g 10001 /var/lib/lolz-bot
install -d -m 0700 /etc/lolz-bot
cp .env.example /etc/lolz-bot/lolz-bot.env && chmod 600 /etc/lolz-bot/lolz-bot.env
# set ADMIN_ID, TG_BOT_TOKEN, LOLZ_API_TOKEN in /etc/lolz-bot/lolz-bot.env
podman run --rm --network=host --env-file /etc/lolz-bot/lolz-bot.env \
  -e DB_PATH=/data/lolz-bot.db \
  -v /var/lib/lolz-bot:/data:Z localhost/lolz-bot:local check
install -m 0644 deploy/lolz-bot.service /etc/systemd/system/lolz-bot.service
systemctl daemon-reload && systemctl enable --now lolz-bot.service
```

The unit runs read-only with `--cap-drop=ALL`, `--security-opt=no-new-privileges`, UID `10001`, and memory/CPU/PID limits.

## Verify

```sh
./scripts/verify-local.sh
```

Requires `cargo-machete`, `cargo-deny`, `shellcheck`, and `systemd-analyze`. Runs `cargo fmt --check`, `clippy -D warnings`, offline unit/property/`mockito`/SQLite/doc tests, binary end-to-end tests (`tests/e2e.rs`), `cargo-machete`, `cargo-deny`, `shellcheck`, and `systemd-analyze verify`; a missing required tool fails the gate.

## Limitations

- Single owner only (`ADMIN_ID` in a private chat).
- Polling-based: threads created and deleted between polls are missed.
- Rich Messages and styled inline buttons require a Telegram client supporting Bot API 10.5.

## License

[MIT](LICENSE)
