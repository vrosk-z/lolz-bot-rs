# Lolzteam API notes

Base URL: `https://prod-api.lolz.live`. Authentication: `Authorization: Bearer <token>`.
The API returns `{"errors": ["..."]}` on failure and rate-limit headers
`x-ratelimit-limit`, `x-ratelimit-remaining`, `x-ratelimit-reset` (observed 300 GET per
window). Tokens are created at `https://lolz.live/account/api`.

## Endpoints used by the bot

All endpoints below were probed with `GET` using a token with read access. `POST /threads/{id}/bump`
requires the `post` scope; it was not called during the read-only probe.

| Method | Path | Scope | Purpose and observed fields |
| --- | --- | --- | --- |
| `GET` | `/threads?forum_id=&page=&limit=` | `read` | Forum listing in display order (pinned first, then `last_bump_date`). Returns `thread_id`, `node_id`, `title`, `user_id`, `username`, `view_url`, `sticky`, `discussion_open`, `discussion_state`, `last_bump_date`, `last_post_id`, `last_post_date`, `reply_count`, `view_count`, `bump`. |
| `GET` | `/threads/{id}` | `read` | Single thread. `bump` contains `can`, `available_count`, `error`, `next_available_time` for the token owner. `next_available_time` is the authoritative cooldown. |
| `GET` | `/posts?thread_id=&order=post_date&direction=desc&limit=` | `read` | Newest posts of a thread. Returns `post_id`, `thread_id`, `user_id`, `username`, `post_date`, `message_plain_text`, `is_first_post`. |
| `GET` | `/forums/{id}` | `read` | Forum metadata: `node_id`, `title`. |
| `POST` | `/threads/{id}/bump` | `post` | Bump a thread. Response: `{"status": "...", "message": "..."}`. Cooldown violations return HTTP 400 with `errors`. |
| `GET` | `/threads/followed` | `read` | Native followed threads. The bot keeps subscriptions locally instead. |
| `GET` | `/notifications` | `read` | Account notifications (`content_type`, `content_action`, `content_id`). |
| `GET` | `/conversations` | `read` + `conversate` | Forum PM list. Returned HTTP 403 for a token without `conversate`. |

## Planned for forum PM (not implemented yet)

The request/response shapes below come from the community OpenAPI schema
`liwidale/lolzteam-api-ts/codegen/schemas/forum.json`, not from live calls.

| Method | Path | Scope | Purpose |
| --- | --- | --- | --- |
| `GET` | `/conversations` | `read` + `conversate` | List conversations. |
| `GET` | `/conversations/{id}/messages` | `read` + `conversate` | Read messages (`page`, `limit`, `order`, `before`, `after`). |
| `POST` | `/conversations/start` | `conversate` | Start a conversation with `{"user_id": ...}`. |
| `POST` | `/conversations/{id}/messages` | `post` + `conversate` | Send `{"message_body": "...", "reply_message_id": ...}`. |
| `GET` | `/users/find?username=` | `read` | Resolve a username to user ids. |

## Quirks

- `bump.can` is `false` for threads owned by other users and during cooldown; `bump.error`
  contains the API explanation. The bot treats a future `next_available_time` as a normal
  cooldown, not an error.
- `last_bump_date` in listings changes when a thread is bumped; listings with `last_bump_date == 0`
  are compared by position instead.
- `message_plain_text` may contain literal `[IMG]` placeholders; notification snippets drop them.
- Rate limit headers are returned on successful responses; the client spaces paginated and
  per-thread requests and backs off on HTTP 429 `Retry-After`.
