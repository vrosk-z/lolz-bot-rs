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

Scopes are per endpoint. Conversation reads require `read` + `conversate`;
sending requires `post` + `conversate`; starting and marking conversations read
require `conversate`.

| Method | Path | Scope | Purpose and fields used |
| --- | --- | --- | --- |
| `GET` | `/threads?forum_id=&page=&limit=` | `read` | Forum listing in display order (pinned first, then `last_bump_date`). Returns `thread_id`, `node_id`, `title`, `user_id`, `username`, `view_url`, `sticky`, `discussion_open`, `discussion_state`, `post_date`, `last_bump_date`, `last_post_id`, `last_post_date`, `reply_count`, `view_count`, `first_post`, `bump`. |
| `GET` | `/threads/{id}` | `read` | Single thread. `bump` contains `can`, `available_count`, `error`, `next_available_time` for the token owner. `next_available_time` is the authoritative cooldown. |
| `GET` | `/posts?thread_id=&order=post_date&direction=desc&limit=` | `read` | Newest posts of a thread. Returns `post_id`, `thread_id`, `user_id`, `username`, `post_date`, `message_plain_text`, `is_first_post`. |
| `GET` | `/forums/{id}` | `read` | Forum metadata: `node_id`, `title`. |
| `POST` | `/threads/{id}/bump` | `post` | Bump a thread. Response: `{"status": "...", "message": "..."}`. Cooldown violations return HTTP 400 with `errors`. |
| `GET` | `/conversations?page=&limit=&folder=` | `read` + `conversate` | Conversation list. Returns `conversations`, `can_start`, `folders`, `links`. The bot reads page 1 with limit 50. |
| `GET` | `/conversations/{id}` | `read` + `conversate` | Single conversation. |
| `GET` | `/conversations/{id}/messages?page=&limit=&order=&before=&after=` | `read` + `conversate` | Conversation messages. `order` is `natural` or `natural_reverse`. The bot reads `natural_reverse` (newest first) and tracks the highest `message_id`. |
| `POST` | `/conversations/{id}/messages` | `post` + `conversate` | Send `{"message_body": "...", "reply_message_id": optional}`. Returns `message`. |
| `POST` | `/conversations/start` | `conversate` | Start or reopen a conversation with `{"user_id": ...}`. Returns `conversation`. |
| `POST` | `/conversations/{id}/read` | `conversate` | Mark a conversation read. Returns `status`, `message`. |
| `GET` | `/users/find?username=` | `read` | Resolve a username to `users` with `user_id`, `username`. |
| `GET` | `/threads/followed` | `read` | Native followed threads. The bot keeps subscriptions locally instead. |
| `GET` | `/notifications` | `read` | Account notifications (`content_type`, `content_action`, `content_id`). |

### Conversation fields used by the bot

- Conversation: `conversation_id`, `conversation_title`, `conversation_update_date`,
  `is_unread` (integer marker), `is_group` (integer marker),
  `conversation_message_count`, `recipient` and `recipients`
  (`user_id`, `username`), `links.permalink`.
- Message: `message_id`, `conversation_id`, `creator_user_id`, `creator_username`,
  `message_create_date`, `message_is_unread` (integer marker), `message_is_system`,
  `message_body_plain_text`, `message_body`.
- The bot notifies only about messages with `message_is_unread != 0` and
  `message_is_system == false` whose `message_id` is above the stored cursor.
  The first successful poll stores cursors for existing conversations without
  sending notifications.

## Quirks

- `bump.can` is `false` for threads owned by other users and during cooldown;
  `bump.error` contains the API explanation. The bot treats a future
  `next_available_time` as a normal cooldown, not an error.
- `last_bump_date` in listings changes when a thread is bumped; listings with
  `last_bump_date == 0` are compared by position instead.
- `message_plain_text` may contain literal `[IMG]` placeholders; snippets drop them.
- In live probing, `GET /conversations` returned HTTP 403
  (`У Вас нет прав для просмотра этой страницы или для выполнения этого действия.`)
  for a token that carried the `conversate` scope, while `/users/me` and other read
  endpoints succeeded. The bot surfaces this server error and notes the required
  `read`, `post`, and `conversate` scopes when `/pm` is forbidden.
- The official Markdown guide still shows older flat paths
  (`GET /conversations/messages?conversation_id=`);
  this bot follows the nested paths from the current OpenAPI schema.
- Jobs space their own requests (250 ms between paginated or per-thread calls).
  On HTTP 429 the bumper stores `Retry-After` as its next check or retry delay, the
  poller defers the remaining due subscriptions, the PM poller returns the retry
  hint to its loop, and the tracker stops the current forum cycle and waits for the
  next interval. The notifier honors Telegram `retry_after` on delivery.
