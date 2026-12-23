# Lolzteam API notes

Base URL: `https://prod-api.lolz.live`. Authentication: `Authorization: Bearer <token>`.
The API returns `{"errors": ["..."]}` on failure. Rate limit headers are
`x-ratelimit-limit`, `x-ratelimit-remaining`, `x-ratelimit-reset`; the documented
base limits are 300 GET per 60 seconds and 30 non-GET per 60 seconds. HTTP 429 may
include `Retry-After`. Tokens are created at `https://lolz.live/account/api`.
Schemas and field lists below come from the official OpenAPI document
`AS7RIDENIED/LOLZTEAM` (`Official Documentation/forum.json`), mirrored by the
community schema `liwidale/lolzteam-api-ts/codegen/schemas/forum.json`.

## Endpoints used by the bot

The bot needs `read` for GET endpoints and `post` for `POST /threads/{id}/bump`.

| Method | Path | Scope | Purpose and fields used |
| --- | --- | --- | --- |
| `GET` | `/threads?forum_id=&page=&limit=` | `read` | Forum listing in display order (pinned first, then `last_bump_date`). Returns `thread_id`, `node_id`, `title`, `user_id`, `username`, `view_url`, `sticky`, `discussion_open`, `discussion_state`, `post_date`, `last_bump_date`, `last_post_id`, `last_post_date`, `reply_count`, `view_count`, `first_post`, `bump`. |
| `GET` | `/threads/{id}` | `read` | Single thread. `bump` contains `can`, `available_count`, `error`, `next_available_time` for the token owner. `next_available_time` is the authoritative cooldown. |
| `GET` | `/posts?thread_id=&order=post_date&direction=desc&limit=` | `read` | Newest posts of a thread. Returns `post_id`, `thread_id`, `user_id`, `username`, `post_date`, `message_plain_text`, `is_first_post`. |
| `GET` | `/forums/{id}` | `read` | Forum metadata: `node_id`, `title`. |
| `POST` | `/threads/{id}/bump` | `post` | Bump a thread. Response: `{"status": "...", "message": "..."}`. Cooldown violations return HTTP 400 with `errors`. |

## Quirks

- `bump.can` is `false` for threads owned by other users and during cooldown;
  `bump.error` contains the API explanation. The bot treats a future
  `next_available_time` as a normal cooldown, not an error.
- `last_bump_date` in listings changes when a thread is bumped; listings with
  `last_bump_date == 0` are compared by position instead.
- The bump response has no position field. After a successful bump the bumper
  reloads the forum listing (up to the first five pages) to resolve the thread's
  new position and cache it; if the lookup fails or the thread is absent, the
  notification reports the position as unknown and the cached position is cleared.
- `message_plain_text` may contain literal `[IMG]` placeholders; snippets drop them.
- All Lolz API requests share one client-side rate limiter: GET slots are spaced
  200 ms and non-GET slots 2 s. A response with `x-ratelimit-remaining: 0` pushes
  the corresponding queue to `x-ratelimit-reset`, and requests already sleeping
  re-check the slot before sending.
- On HTTP 429 the bumper stores `Retry-After` as its next check or retry delay
  (clamped to 1..3600 s), the poller defers the remaining due subscriptions, and
  the tracker stops the current forum cycle and waits for the next interval. The
  notifier honors Telegram's full `retry_after` delay and applies it as a global
  delivery backoff.
