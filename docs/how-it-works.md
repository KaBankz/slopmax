# How it works

## Switching

slopmax recognizes sessions by Claude Code's session id, Codex's `session-id`, Grok Build's `x-grok-conv-group-id`, or another client's session header or `prompt_cache_key`. It remembers each session's last account for `session_ttl_mins` idle minutes so it can drop account-bound state on a move.

For every request, slopmax prefers accounts with [included quota](#usage-credits) for that model. Within that group it honors the account chosen with `slopmax account use`, then priority and the [strategy](#strategies). With the default `fill-first` strategy, even an ongoing conversation returns to an earlier account on the next request after it recovers.

With the other strategies, session affinity keeps a working account's prompt cache warm until the account can't serve or included quota becomes available elsewhere while it's using credits. Set `session_affinity = false` to place every request by strategy. Clients can override that setting with `x-slopmax-affinity: off` or `on`. Claude Code sends extra headers from `ANTHROPIC_CUSTOM_HEADERS`. slopmax removes its own `x-slopmax-*` headers before forwarding requests.

### Failover

When the provider refuses a request (a rejected 5-hour or weekly window, `usage_limit_reached`, an invalid token), slopmax sets that account aside, until its reset when its quota is spent, and retries on the next one. ChatGPT sometimes refuses inside a stream that has already started with a 200, so slopmax holds the first moments of a Codex stream back to catch that. A server error (500, 502, 503, 504, or Anthropic's 529) is retried once on the same account, which keeps the session's cache; if it persists, the request moves to the next account, and the agent sees the error only when every account answered so. Failover happens only before the agent has received anything; once a response starts streaming, it passes through untouched. When every account is spent, the agent gets its own native usage-limit error with the earliest reset time, and shows it as usual.

### WebSockets

Codex talks to ChatGPT over a WebSocket when it can. Each socket uses one account. slopmax reads ChatGPT's rate-limit events and closes the socket if that account runs out, so Codex can reconnect on another. When a preferred account recovers, slopmax waits for the next turn to trigger a reconnect, leaving the current answer alone. Models that need translation, and `websockets = false`, send Codex back to HTTP streaming.

### What changes in a request

Each request is adapted to the account serving it, and nothing more:

- **Claude.** The account's token replaces the slopmax key, and the OAuth beta flag that subscription tokens require is added. Nothing else changes: the body, including Claude Code's billing header and `metadata.user_id`, reaches Anthropic byte for byte as Claude Code sent it. slopmax does not imitate Claude Code or alter what it says about itself.
- **Codex.** The account's token and workspace id are set. Encrypted reasoning items and `previous_response_id` only work on the account that created them, so they are dropped when a session moves, along with Codex's sticky routing header.
- **Grok.** The account's token replaces the slopmax key; Grok Build's own headers and body go to xAI's CLI chat proxy as sent. Encrypted reasoning is dropped when a session moves, as for Codex. Grok accounts serve Grok Build alone (their sign-in grants `grok-cli:access`), and slopmax does not imitate Grok Build for other clients.
- **Keys and endpoints.** The key replaces the slopmax key.

## One account

slopmax aims to make several accounts of one provider feel like a single account to the agent. Beyond failing over before the agent sees an error:

- **Usage reads as the pool's.** Every response's quota headers describe the account that served it, and agents show them. Codex, for example, warns when less than a tenth of a window is left. slopmax replaces them with the pool's standing: each window's average usage across the working accounts, and the soonest reset that frees capacity. Codex's limit display and warnings then describe the pool, over HTTP and over WebSockets. For Claude it rewrites `anthropic-ratelimit-unified-*` the way Claude Code's gateway documentation asks gateways to, though Claude Code connected with a token does not show these today.
- **Conversations survive a move.** A session that moves mid-conversation, even mid tool call, carries its history to the new account. Claude accepts thinking signed by another of your accounts (checked with Haiku 4.5 and Opus 5.5, between a Max and a Team account). If it ever refuses one, Claude Code drops the old thinking and retries by itself. Claude's advisor results are another matter: Claude reads them only on the account that asked, so slopmax leaves another account's behind and keeps the new account's own. ChatGPT's account-bound state is dropped on a move, as described above.
- **The prompt cache does not move.** It belongs to an account, so the first request after a move can cost more and take longer.

## Strategies

By default slopmax uses accounts in a fixed order, moving to the next only when one is limited. `slopmax account order` shows that order and sets it: `slopmax account order 3 1` puts account 3 first and account 1 second, and the rest follow as they were. Unused quota is lost when its window resets, so `reset-first` instead spends the quota about to expire. All four place new sessions (or, without affinity, every request) within the highest priority tier:

| `strategy`    | Places a new session on                                   | Good for                                    |
| ------------- | --------------------------------------------------------- | ------------------------------------------- |
| `fill-first`  | the first in `slopmax account order`, until it is limited | plain failover, a fixed order (the default) |
| `reset-first` | the account whose started window resets soonest           | wasting no quota                            |
| `least-used`  | the account with the most room left                       | keeping accounts level                      |
| `round-robin` | the account handed a request longest ago                  | even load across accounts                   |

An agent's housekeeping, such as Claude Code listing models before a session, takes no turn from `round-robin`. A block lasts until the provider's stated reset, unless a fresh reading shows room sooner.

### Warming windows

ChatGPT starts a 5-hour window at an account's first request, so an account left idle after a reset gets its next reset late. With `warm_windows = true`, slopmax sends an idle ChatGPT account one tiny request as soon as its window resets, using the model Codex last used, so the next reset comes sooner when the account is needed. ChatGPT Pro has no 5-hour window, so its accounts need no warming. Claude accounts are never warmed: slopmax sends Claude only what Claude Code writes.

## Usage credits

When all eligible accounts for a model have spent their included quota, slopmax can keep serving from a subscription with paid usage enabled. It reads Claude's extra usage, ChatGPT's Codex credits, and SuperGrok's prepaid balance. Buy or enable credits with the provider. slopmax never buys them or changes your spending limits. The separate `paid_overflow` setting controls fallback to API keys.

For example, if a personal Claude account has spent its week and a work account has spent its five hours, a top-up on personal can cover requests. As soon as work has included quota again, the next request uses work. With personal first in `fill-first`, the session returns to personal when its week resets. Included quota takes precedence over pins, priority, and session affinity.

An account can show 100% used and still serve on credits. Some providers report only whether paid usage is enabled. A monthly spending cap is separate from a prepaid balance. If the provider refuses a request, slopmax respects that refusal even if the same positive balance still appears. A new balance, renewed allowance, or reset can make the account usable again. To recheck an account after an unreported change, run `slopmax account check <account>`.

For Claude, slopmax reads monthly spend and the spending cap from usage, then checks the account's organization for prepaid credits. If the grants match the current balance, slopmax shows their original total and how much has been spent from them. The monthly counter can include other grants or lag behind purchases. Some organizations restrict billing access. Their usage windows still work when the balance is unavailable.

## Limit resets

Claude, ChatGPT and SuperGrok accounts can hold limit resets, which reset an account's windows on the spot. Claude's are grants, such as the one Pro and Max accounts got at Claude Opus 5.5's launch, which claude.ai lists under Limit resets; ChatGPT's are its reset credits; Grok's are reset coupons, which grok.com lists in its billing. slopmax lists them with each account and redeems them:

- on request, with `slopmax account redeem <account>`;
- in the last three hours before one would expire unused, if the account has usage to reset (`redeem_expiring_credits`, off by default; the `reset-expiring` [notification](monitoring.md#notifications) says when one is about to lapse);
- when every account of the provider has spent its included quota, before switching to paid usage credits (`redeem_when_exhausted`, off by default).

Claude lists and spends limit resets for Claude Code alone, so slopmax makes those two calls with the user agent Claude Code last sent through it, and makes neither before Claude Code has sent a request.

Grok's coupons have no count in its usage, so slopmax lists them every hour. Spending one carries no request id that grok.com could answer a repeat by, so slopmax looks the coupon up first, never sends a coupon grok.com no longer lists, and sends each redemption once: if the answer is lost, `slopmax status` shows whether the coupon went.

## Reading usage

slopmax reads usage from Claude and Codex response headers and Codex socket events. It also checks each subscription's usage endpoint every `poll_mins` minutes (5 by default), even while requests are flowing. Full and blocked accounts are checked at least every 10 minutes when polling is on. After traffic on Claude paid credits, slopmax rechecks the balance on its first scheduled pass at least a minute after the previous poll. Set `poll_mins = 0` to disable scheduled checks.

A known window reset takes effect on the next request. Redeeming a reset through slopmax also takes effect immediately. Purchases and resets made elsewhere are picked up on the next usage check. Run `slopmax status --refresh` to check now.

For how the code is laid out, see [ARCHITECTURE.md](../ARCHITECTURE.md).
