# Changelog

Every version has a signed tag and a GitHub release, whose notes come from this file. Versions follow [Semantic Versioning](https://semver.org): a minor release adds features, a patch release only fixes. Before 1.0, a minor release may also change something you rely on, and its notes say what.

## [Unreleased]

## [0.31.1] - 2027-01-01

### Fixed

- Codex compacting its conversation on a model reached by translation no longer loses the history when the model's summary comes back empty, or as a tool call instead of a summary. slopmax sealed it anyway and Codex replaced the history with it, so the model forgot what it had done and could repeat the same steps. Now the compaction fails with the reason, and the conversation stays as it was. A summary stopped by a content filter, or cut off at the model's output limit, fails the same way.

## [0.31.0] - 2026-12-31

### Added

- Your coding agent can set slopmax up. Paste `Read https://slopmax.sh/agents.md and set up slopmax for me.` into it: [the guide](docs/agents.md) has it install slopmax, ask which accounts you want in it, connect them and your agents, and check the result.
- Agents can add accounts. Without a terminal, `slopmax login claude` (or `codex`, or `grok`) prints the link for you and returns, and the proxy keeps the sign-in for 30 minutes. `slopmax login claude --code CODE` or `--wait` finishes it. Before, Claude's sign-in refused to run there, and the others ended with the agent's command.
- Agents know where your usage is. `slopmax agent connect` and `slopmax setup` add a small skill to the agent, so it answers "how many tokens did I use today?" from slopmax. If you connected before this version, run `slopmax agent connect claude` again to add it. `agent_skill = false` in config.toml leaves it out, and `agent disconnect` removes it.
- `slopmax usage` covers any days and groupings: `yesterday`, `--since` and `--until`, `--by day,model` with several fields at once, the new fields `hour`, `agent` and `provider`, and the filters `--account`, `--model` and `--agent`. The table has a TOKENS column with the total. The API serves the same as `GET usage/table`.
- `slopmax usage 30d`, `90d` and `all` show what each subscription gave at API prices beside its fee. `90d` and `all` add the averages, records and estimates the dashboard has. `--json` has them as `plans` and `overall`, so an agent can answer "is my plan worth it?".

### Changed

- slopmax has the icon and the colors of [slopmax.sh](https://slopmax.sh). The Plume mark replaces the Option key in the README, the dashboard and its favicon, the terminal UI's sidebar and `slopmax.exe`. The dashboard is cobalt on warm paper in light mode, and peach and blue on midnight in dark; quota and charts are blue in both.
- `slopmax usage --json` prints `rows` as a list of flat objects (`{"day": …, "model": …, "tokens": …}`) instead of an object keyed by the group. Names are camelCase as in the other reports (`cacheRead`, `leftOnTheTable`), every row has all the numbers, and `by` is a list. A machine that uses a hub needs the hub on this version too.
- `slopmax usage` lists groups other than days with the most tokens first.
- Without a terminal, `slopmax login codex` and `slopmax login grok` return once they have printed the code, instead of waiting for it to be entered. `--wait` waits.
- `slopmax setup --yes` with no account to use says to ask which ones you want, and names the logins it finds on the machine with the command that takes them.
- A sign-in stays open for 30 minutes, up from 10.
- A sign-in code that was mistyped, or came from an older link, no longer ends the sign-in. slopmax says so, and the same link and code still work.

## [0.30.0] - 2026-12-31

### Added

- Usage and Performance have **90 days** and **All time**, in the dashboard and the terminal UI, and `slopmax usage 90d` prints the same span. All time covers every request in the ledger, by day at first, then by week and by month as it grows.
- Both ranges show what a day, a week, a month and a year come to, in tokens and at API prices: on average, and at the pace of the last 30 whole days. They also show your biggest days, active days and streaks, and what your subscriptions gave at API prices against what the plans have cost since each account joined. The dashboard adds a calendar of every day.
- All time also estimates the year: where the calendar year ends at this pace and, in the dashboard, the next 12 months and when you reach your next round number of tokens and dollars.

### Changed

- `GET /slopmax/api/usage?range=all` is counted from what the daemon keeps after the first time, instead of reading the whole ledger on each request.

## [0.29.5] - 2026-12-30

### Fixed

- On Windows, `slopmax update` no longer fails with "moving slopmax.exe aside" when a slopmax from before the last update still runs, such as a TUI left open or a proxy still finishing its requests. Windows keeps a running program's file, so the copy the last update moved aside could be neither removed nor replaced. The update now moves the binary to the next free `slopmax.exe.old.N` and removes the old copies once nothing runs from them.

## [0.29.4] - 2026-12-29

### Fixed

- On Windows, `slopmax run codex` and `slopmax run grok` start an agent installed with npm. npm installs them as `codex.cmd` and `grok.cmd`, which slopmax found on PATH but then could not start, looking only for `codex.exe`; the same goes for Claude Code installed with npm.

## [0.29.3] - 2026-12-28

### Fixed

- On Linux, stopping or restarting the login service after an update lets requests under way finish, for up to ten seconds, as it did before the update. systemd killed a proxy that an update had started at once, which cut agents' streams and could lose a sign-in's new token. The same went for a reboot. (What the old proxy is still finishing from before an update ends at once, as before.) The first update to this version moves the proxy twice, the second time once the old one has finished its requests; nothing is refused or cut.

## [0.29.2] - 2026-12-27

### Fixed

- On Linux, the proxy is no longer among the first processes killed when the machine runs out of memory. systemd starts a user's services with a handicap worth a fifth of the machine's memory, so the kernel could kill the proxy, a few megabytes, before the agent or build that used it all, cutting every agent's stream. The proxy now lowers its own priority for being killed as it starts, as far as the kernel allows without root. There is nothing to set up.
- A notify command killed for using too much memory no longer restarts the proxy with it.

## [0.29.1] - 2026-12-27

### Fixed

- When ChatGPT stops extending a sign-in's tokens, as it can about a month after you signed in, slopmax no longer refreshes the token on every request and every five minutes during its last four days. Each refresh returned the same expiry, so slopmax tried again straight away and could rotate the sign-in more than a thousand times before it ran out. It now waits halfway to the expiry between such refreshes.

## [0.29.0] - 2026-12-26

### Added

- Usage compares tokens and estimated API value by model, agent and account. Inspect an hour or day in the chart, see how much input came from cache, and compare 30 days of usage with each plan's monthly price.
- In the terminal, open a request to see its timing, output speed, token breakdown and API value. Click outside the dialog or on **esc close** to return to the list.

### Changed

- The terminal and web dashboards put alerts, remaining quota, resets and the account next in line together on Overview. Provider pages show the forecast alongside account activity. Usage credits stay with each provider, separate from estimates for a selected date range.
- In the terminal, **Connections** (`5`) brings accounts, agents and client keys together. **Settings** (`6`) now includes diagnostics. Press `d` there to jump to the report.

## [0.28.1] - 2026-12-25

### Fixed

- Claude's Overview and account details now highlight when requests use paid credits. They show the prepaid balance, the total of the current grants, and how much has been spent when the organization supplies these figures. The monthly cap is labeled separately.
- The monthly spend meter in T3 Code keeps using Claude's monthly spend and cap even when credits run out. slopmax refreshes Claude's paid balance more often during use.

## [0.28.0] - 2026-12-25

### Added

- slopmax reads paid usage credits on Claude, ChatGPT, and SuperGrok subscriptions. It uses included quota first and shows credit balances and spending caps when the provider reports them. Run `slopmax status --refresh` to pick up a top-up immediately.

### Changed

- With `fill-first`, active sessions return to an earlier account when its quota resets or it becomes usable again. All strategies leave paid usage as soon as an eligible account has included quota.

## [0.27.16] - 2026-12-22

### Fixed

- Claude Opus 5.6 and Claude Sonnet 5.6, which Claude now lists, are priced at Anthropic's rates: $4 per million input tokens, $20 output and $0.20 cached for Opus 5.6, and $2, $10 and $0.10 for Sonnet 5.6. Their requests showed no API value and were left out of `slopmax usage` and the dashboard as models without a price.
- Codex on a Chat Completions endpoint no longer fails a turn after another thread or a background task has sent it a message. Codex keeps such a message in the conversation as a tool output that answers no call; slopmax passed it on as a tool reply with no call id, which the endpoint refused ("messages with role 'tool' must be a response to a preceeding message with 'tool_calls'"), and the conversation failed on every turn after. The message now reaches the model as something the user passed on.

## [0.27.15] - 2026-12-21

### Fixed

- A ChatGPT plan without a 5-hour limit (Pro) no longer shows one. For such a plan ChatGPT sends the second window as 0% of a 0-minute window with no reset, which Codex itself reads as no window; slopmax read it as a 5-hour window at 0% that never reset. That window showed in `slopmax status`, the terminal UI and the dashboard, counted as room in the pool's 5 hours beside an account that has them, and reached Codex and T3 Code as a 5-hour limit. It is now left out, and the next usage check drops the one already saved, along with any window ChatGPT stops reporting when a plan loses it.

## [0.27.14] - 2026-12-21

### Fixed

- On a Windows laptop with Modern Standby used over Remote Desktop, accounts no longer sign out about 8 hours after you sign them in. Nobody sits at such a laptop's own screen, so Windows reports its display off for as long as you work over Remote Desktop; slopmax read that as the laptop standing by and held back every token refresh, unless an agent had been served in the last few minutes, until the tokens expired and each request on them failed. A refresh now goes ahead while someone is signed in to an active Remote Desktop session, after the usual wait for the network when the laptop has just woken. A laptop asleep still waits.

## [0.27.13] - 2026-12-19

### Fixed

- A Codex session that moves to an OpenAI API key or a Responses-speaking compatible endpoint no longer fails on its next turn. Codex sends its earlier reasoning back with every turn, sealed so that only whoever ran it can read it; another key, or the ChatGPT account the session came from, can't, and the API refuses the turn ("The encrypted content … could not be verified"). slopmax passed that refusal on to Codex, which stopped there. It now leaves that reasoning out when the session moves, and sends a turn the endpoint refused for it again without it, as it already did between ChatGPT accounts. A relay that adds its own tag to the refusal is understood too.

## [0.27.12] - 2026-12-18

### Fixed

- Grok Build no longer loses its session after slopmax moves it to another SuperGrok account. Grok Build sends its earlier reasoning back with every turn, sealed so that only xAI can read it; when xAI refused to read what the first account wrote ("Could not decrypt the provided encrypted_content"), slopmax passed that on to Grok Build, which ended the run with "This session's conversation history is incompatible with the current model" and failed every turn after. slopmax now sends the turn again without the reasoning the account can't read, as it already did for ChatGPT.
- A request Cloudflare turns away for the agent's headers no longer sets every account aside. An endpoint behind Cloudflare can answer a client it doesn't like with a bare 403 `error code: 1010`; slopmax read that as the account being forbidden, held it back for 30 minutes and tried the next, until every account was held back and Codex was told it had hit its usage limit. The agent now gets the 403, and the accounts keep serving.
- Codex on a Chat Completions endpoint now compacts a conversation that has grown past the model's context window, as it does on ChatGPT. slopmax passed the endpoint's refusal on without OpenAI's `context_length_exceeded` code, so Codex showed it as an invalid request and sent the same history again on the next turn. An endpoint that says it in words ("maximum context length", "prompt is too long") gets the code too.

## [0.27.11] - 2026-12-16

### Fixed

- A Codex web search that ChatGPT turns away under its search rate limit no longer holds the account back from Codex's turns. GPT-6 models search through slopmax, and searches have a limit of their own; slopmax read the refusal as the whole account being busy, so the session's next turns moved to another account and lost its prompt cache, and with one account every turn waited out the search's wait ("every ChatGPT account is busy"). Another account now runs the search while the session stays where it was, or, with no other account, Codex gets ChatGPT's answer. A search refused because the account's usage is spent still sets the account aside.

## [0.27.10] - 2026-12-16

### Fixed

- On a Windows laptop with Modern Standby, an agent left running with the screen off lost its accounts once their tokens expired. With the display off, Windows counts the laptop as standing by and keeps the network up, so slopmax went on serving the agent but held back every token refresh until someone came back to the machine; a Claude sign-in lasts about 8 hours, after which each request on it failed. A refresh now goes ahead when the provider has answered a request lately, sent after the laptop went to stand by. A laptop asleep, or awake for a few seconds of maintenance, still waits for you.
- A Codex request ChatGPT refuses for its session, not its account, no longer sets every ChatGPT account aside. A cyber access program (Codex's `daybreak_red`) answers 403 `daybreak_red_strong_session_required` when it needs a stronger sign-in than the session has; slopmax read that as the account being forbidden, held it back for 30 minutes and tried the next, until every account was held back and no session could use any of them. Codex now gets ChatGPT's answer, and the accounts keep serving.
- Codex over a WebSocket now learns how big a request the socket takes, as it does from ChatGPT directly, and sends a bigger one over HTTP. One past 64 MiB closed the socket with no reason given. The turn's routing token ChatGPT names when the socket opens reaches Codex too.
- ChatGPT's Go, Pro 100 and Pro 500 plans (`go`, `prolite` and `promax`) have list prices, $8, $100 and $500 a month, so `slopmax usage` and the dashboard count what their accounts' unused limits cost instead of leaving them out as unpriced.

## [0.27.9] - 2026-12-13

### Fixed

- An Anthropic-style endpoint added with an address ending in `/v1`, the way OpenAI-style ones are written (`slopmax login compat --dialect messages --url https://host/v1`), sent every request to `/v1/v1/messages`, so Claude Code's requests failed with a 404 and, without `--models`, the login failed to list the models. slopmax now keeps the base of the address you give it: a trailing `/v1` on an Anthropic-style endpoint, or a whole endpoint pasted as the address (`/v1/messages`, `/chat/completions`, `/responses`), is taken off. An endpoint already added that way keeps its address: remove it and add it again.

## [0.27.8] - 2026-12-12

### Fixed

- One request that every Claude account refuses no longer makes every session "overloaded". Anthropic has been refusing a session's request with a 429 on each account while those accounts went on serving other sessions, and slopmax then held every account back for about 30 seconds, answering all your sessions "every Claude account is busy" as an overloaded error. Claude Code showed retries ("Provider recovered (1/10 retries)") and sometimes gave up with "Claude API overloaded". Now, when more than one account refuses the same request and none serves it, only that request's agent is asked to retry, and the accounts keep serving everyone else.
- The proxy log says why an upstream refused a request: the error's type and message, `retry-after`, the request id, and Claude's rate-limit status, beside the status code it showed before.

## [0.27.7] - 2026-12-12

### Fixed

- GPT-6.3 Astra, which ChatGPT now lists for Codex, is priced like GPT-6.2 Astra: $8 per million input tokens, $40 output and $0.40 cached ($16, $60 and $0.80 past 272K input tokens). Its requests showed no API value and were left out of `slopmax usage` as a model without a price.

## [0.27.6] - 2026-12-12

### Fixed

- Codex lists every model your pool offers it, not one account's. Codex got its model list from a single ChatGPT account, so with accounts on different plans a model only some of the plans include didn't appear. slopmax now asks each ChatGPT account in use and lists their models together, and a request for a model only some plans have goes to an account on one of them. With `paid_overflow` on, the OpenAI API keys' models are listed too. Codex may keep the list it already holds until a request lands on another plan's account; to see the full list at once, delete `models_cache.json` from Codex's home (`~/.codex`, or `$CODEX_HOME` if set) and restart Codex.
- Codex lists new GPT models with only OpenAI API keys in the pool too, on your machine or on a hub. A key gets Codex's live model list from the same place Codex itself asks with one. Before, a hub with only keys sent Codex an empty list, and a pool of keys on your machine kept Codex's built-in list. Run `slopmax agent connect codex` again to pick this up.

## [0.27.5] - 2026-12-12

### Fixed

- Codex lists new GPT models as soon as ChatGPT offers them. Codex connected to slopmax never fetched the live model list, so it showed only the models built into it: a new model such as GPT-6.3 didn't appear in Codex or in apps that drive it, like T3 Code, even on a Codex version that supports it. With a ChatGPT account in the pool (or a hub), `slopmax agent connect codex` and `slopmax run codex` now point Codex at the live list through the proxy; with only OpenAI API keys, which can't serve that list, Codex keeps its own. If Codex is already connected, run `slopmax agent connect codex` again to pick this up.

## [0.27.4] - 2026-12-11

### Fixed

- A ChatGPT account whose plan doesn't offer the model you asked for no longer fails the request: it moves to an account whose plan does. ChatGPT refuses such a request with "The '<model>' model is not supported when using Codex with a ChatGPT account.", and slopmax passed that to Codex or Claude Code, so with accounts on different plans a model only some of them have failed whenever the pool started on one without it. For the next hour that account is asked for the model only when no other account can take it, and it keeps serving its other models. When no account's plan offers the model, the agent still gets ChatGPT's refusal.

## [0.27.3] - 2026-12-08

### Fixed

- A ChatGPT account whose Subscription Sharing usage limit is spent is set aside until it resets, and the request moves to another account. ChatGPT words that refusal as a bad request (`subscription_sharing_usage_limit_exceeded`), so slopmax passed it to the agent, which ended the turn, and kept sending requests to the spent account.

## [0.27.2] - 2026-12-07

### Fixed

- A ChatGPT request that is overloaded after a quiet start moves to another account instead of failing in the agent. When ChatGPT sent a metadata notice or a heartbeat before its `server_is_overloaded` error, or kept the response queued for more than three seconds before sending it, slopmax had already passed the stream on, so the error reached Claude Code, or Codex when it isn't on its WebSocket, and the turn ended ("Selected model is at capacity"). A response that has said it's under way is now held for up to 45 seconds while it says nothing else; the first content still passes on at once.

## [0.27.1] - 2026-12-06

### Fixed

- A Claude account that Anthropic has put on hold now says so, with Anthropic's `claude.ai/restricted` link, in the dashboard ("sign in again (on hold until the provider lifts it, see …)"), `slopmax doctor` and `slopmax status --json`. They said only "refresh token rejected (400 Bad Request)", which sent you to sign in again while the hold stood, and that can't work until it's lifted. slopmax already stopped using the account and moved its requests to the others.

## [0.27.0] - 2026-12-05

### Added

- `slopmax update --to <version>` installs that release rather than the newest, an older one included, and moves the running proxy to it without dropping a connection: a way back from a release that misbehaves. It installs the way slopmax was installed (the release download, or the version in mise's global config) and goes back as far as 0.12.0, the oldest release that can take over a running proxy. `slopmax update` returns to the newest.

## [0.26.3] - 2026-12-04

### Fixed

- When the accounts left are only throttled (ChatGPT's "Codex is at capacity", a per-minute limit) rather than spent, the agent gets an overloaded error with `Retry-After`, worded `(retry after 30s)`, and Codex waits and tries again. slopmax passed on ChatGPT's 429 or answered with the usage-limit message, so Codex ended the turn at once ("exceeded retry limit"), and apps that read `(reset after …)` from Claude Code's error took the wait for a quota reset.
- A Chat endpoint that reports usage under the Responses names (`input_tokens`, `output_tokens`, `input_tokens_details.cached_tokens`) has its tokens counted in usage, costs and the agent's reply. They were recorded as zero.

## [0.26.2] - 2026-12-03

### Changed

- The usage by machine the dashboard and the terminal UI show (and `/slopmax/api/usage` for today, 7 days and 30 days) is counted from the history slopmax keeps in memory instead of read from the ledger each time: with a year of history at 4,000 requests a day, 30 days take 0.8 ms instead of 115 ms and 7 days 0.4 ms instead of 36. Costs can differ from before in the 15th digit, from adding in another order. `--range all` still reads the ledger.
- A Claude conversation that moves to another account drops the advisor results the old account made in one pass over the request instead of one per result: 0.8 ms instead of 29 for a 4.5 MB conversation with 400 of them, time every other stream used to wait out.

### Fixed

- After the proxy moves to a new binary (an update, a restart through the login service), the usage the dashboard shows for today, 7 days and 30 days counts the answers the old process finishes while it drains. They were missing from those ranges, and from the history, until the next restart.
- A request to the tailnet's private path from another local user is no longer taken for Tailscale's when it closes its connection right after sending. Linux lists a closed socket as root's, and slopmax read that as tailscaled's, so it believed the tailnet identity the request claimed. Only an open connection's owner counts now.
- An account its provider calls spent with a reset already past (`Retry-After: 0`, or a date this machine's clock has passed) sits out for the default five minutes. It was blocked until a moment already gone, so every request tried the spent account first, and a Codex WebSocket reconnected to it.
- An upstream that answers with an error's headers and then never sends its body no longer holds the request: slopmax waits ten seconds for the body, then moves on to the next account. It waited until the connection closed.
- A reset time absurdly far off no longer keeps an account out of the pool for centuries. In a spent account's refusal (a bad `resets_in_seconds` from Codex, say) it keeps the account out for at most 31 days, past the longest window any provider has, as does such a block saved by an earlier version. On a full window a usage reading reports, it counts as no reset: the account sits out while the reading is fresh, and a later reading that leaves the window out drops it.
- An agent served in translation by a Chat endpoint that sends each tool call whole and without an index, as Gemini's does, gets each call on its own, in the order they were sent. The calls were merged into one, with both names run together and both argument objects back to back.
- An answer of known length (one not streamed, a token count, an empty one) is recorded as complete. It was recorded as abandoned by the agent, or as cut short and failed when slopmax was stopping.
- A line of the usage ledger cut inside a character (by a crash or a full disk) is skipped like any other unreadable line. Reading stopped there, so every request after it that month was missing from usage, the history and the pools' forecasts.
- A token count past what TOML holds, which a compatible server may report, no longer stops `state.toml` from saving until a restart, losing every session and block. Counts stop at the largest TOML can write.
- Where the clocks change at midnight (Chile, Paraguay, Cuba, the Azores), "today" in usage and the history starts at that day's first moment, not an hour into the day before, or an hour late where its first hour comes twice.
- A WebSocket close reason too long for its frame is cut between characters, so the frame stays valid UTF-8.
- Counts just under a thousand of a unit read `1.0M`, not `1000.0k`, and a timestamp with seconds past 60 is refused rather than read as 59.

## [0.26.1] - 2026-12-01

### Fixed

- Claude Code on a ChatGPT account tells GPT which of its earlier answers were commentary on the way to a tool call and which were final answers, as Codex does. slopmax replayed them with no phase, and GPT models answer worse on history that doesn't say.
- GPT-5.6 Sol is priced at its standard rates, $5 per million input tokens, $30 output and $0.50 cached ($10, $45 and $1 past 272K input tokens), now that its promotional price has ended. Its usage was valued at the promotion's $4, $20 and $0.40.

## [0.26.0] - 2026-11-30

### Changed

- The binary is about a quarter smaller (9.7 MB from 13.4 on Linux) and starts a little faster, and the proxy idles in about 1 MB less memory, at the same speed: the code a request passes through is still built for speed, the rest for size.
- Requests go through with less work: a Claude conversation is searched for another account's advisor results only when there are some, a Codex or Grok conversation that moves accounts is parsed only when it holds state bound to the old one (and a large one off the proxy's thread), a Codex WebSocket turn's usage is read without parsing the whole response, Chat streams parse only the chunk that carries usage, and requests over the tailnet's private path learn who sent them once per connection instead of reading the system's socket table each time.
- The hints for an empty account list name `slopmax login grok` too.
- The dashboard draws its charts itself instead of with Recharts: they look and behave as before (tooltips on hover and with the arrow keys), and the dashboard's script is a quarter smaller (337 KB from 452 KB compressed), so it loads and renders faster. A tap on a phone shows a chart's tooltip, and a chart reached with Tab shows its first one.

### Fixed

- A request finishing while the dashboard read the request history no longer waits for that read: it is counted as soon as the history is free. The wait used to pause every open stream until the read was done.

## [0.25.0] - 2026-11-30

### Added

- Grok's reset coupons: a SuperGrok account's banked limit resets, which grok.com lists in its billing, show with the account and are redeemed like ChatGPT's and Claude's: `slopmax account redeem`, the dashboard, before one expires (`redeem_expiring_credits`), and when every Grok account is spent (`redeem_when_exhausted`). A coupon grok.com no longer lists is never sent, and each redemption is sent once.
- As a CLIProxyAPI hub, slopmax answers Claude's and Grok's limit reset calls as it answers ChatGPT's, in each provider's own shape: Claude's grants in its usage (`?cedar_ember=1`), its `reset_rate_limits` claim and its profile's organization, and grok.com's `GetRemainingResets` and `RedeemReset` in gRPC-Web (as `application/grpc-web-text` through `api-call`). Claude's grants keep which windows each clears, so a client can tell a 5-hour reset from a weekly or a full one.

## [0.24.0] - 2026-11-29

### Changed

- Over the tailnet, T3 Code on your other machines reads slopmax's usage as a CLIProxyAPI hub without slopmax's `api_key`, as the dashboard opens there: your tailnet login may look, with any management key. Redeeming a limit reset and clearing an account's blocks still take the key or an admin machine. A wrong key used to get T3 a 401, and its limits read as unavailable.

## [0.23.1] - 2026-11-29

### Fixed

- T3 Code, reading slopmax as a CLIProxyAPI hub, merged two Claude accounts of one email (in different organizations) into one and showed only one's usage, so its pool read differently from slopmax's and flipped between the two. The hub now gives each Claude account its organization as its workspace, and T3 keeps them apart.

## [0.23.0] - 2026-11-29

### Changed

- Times read as your locale writes them, everywhere they're shown: `2:05 PM` where the clock has two halves, as in the US, Canada, Australia and India, and `14:05` elsewhere. The dashboard asks the browser. The terminal UI, the CLI and the messages slopmax sends take the first of `LC_ALL`, `LC_TIME` and `LANG` that is set (a locale with no region, such as `C.UTF-8`, reads 24 hours), or on Windows the time format in Windows' settings.
- Reaching slopmax in another time zone, such as on a server kept in UTC, the dashboard and the terminal UI show the hours of the usage charts and the week's activity on their own clock. A day still runs from midnight where slopmax runs.
- `slopmax proxy logs`, and the proxy's log when it writes to a terminal, show each line's time on the local clock. The log file keeps UTC.

### Fixed

- On Windows, times show in the local time zone, and usage is counted by local day and hour. Both followed UTC.

## [0.22.0] - 2026-11-29

### Added

- The terminal UI makes more of the terminal it runs in:
  - The window title names slopmax and what holds it up, such as `slopmax · Claude limited`, and the shell's own title comes back on quitting.
  - In Ghostty 1.2+, iTerm2 3.6.6+, kitty 0.47+, Windows Terminal and ConEmu, the progress indicator (OSC 9;4) turns red while a provider's requests fail and shows paused while an account waits to be signed in.
  - The pointer turns into a hand over what can be clicked (OSC 22).
  - Where the terminal shows kitty graphics placeholders (Rex, Ghostty, kitty), the sidebar shows slopmax's mark.
  - Rex can bring it back after a restart (the Program Resume Protocol, OSC 7577) once `rex.set("resume.trust.slopmax", { command = { "slopmax", "tui" } })` is in Rex's config. Quitting takes that back.
  - In Rex, a provider serving again is marked done on the tab until you've seen it, in place of a one-off notification.
- The terminal UI asks the terminal what it is (XTVERSION) and whether it keeps program status (OSC 7501), so notifications use the right protocol and Rex's status marks work over SSH, where the terminal's variables don't reach.

### Fixed

- `slopmax notify test` reaches the terminal UI and the dashboard, which show it and post it on the desktop, so a terminal's notifications can be checked. It went only to a webhook or command, and failed without one.
- After Ctrl-Z and `fg` in the terminal UI, Rex shows its sign-in mark again. The shell's prompt had cleared it, and slopmax didn't send it again.
- A terminal UI that crashes no longer leaves a stale error mark on Rex's tab.
- Copying in the terminal UI under tmux reaches the terminal's clipboard without `set-clipboard on`, when `allow-passthrough` is on.

## [0.21.1] - 2026-11-28

### Fixed

- A pool's window counts only the accounts that have it. An account whose plan has no 5-hour limit (Claude's Ultra, ChatGPT's Pro) no longer counts as unused 5 hours, so beside an account 62% into its 5 hours the pool's 5 hours read 62%, not 31%. The `pool-usage` notice, the forecast and the T3 Code reset times follow suit. In the terminal UI and the dashboard, that account's part of the bar shows `n/a` instead of an empty bar.

## [0.21.0] - 2026-11-28

### Added

- New notifications for running low and moving on:
  - `running-low`: an account's window reaches a share of its quota (90% by default, `[notify] account_usage`), so it is about to run dry.
  - `pool-usage`: a provider's pooled window reaches a share (75% and 90% by default, `[notify] pool_usage`).
  - `switched`: sessions move to another account because theirs couldn't serve them, told together with the reason.
  - `update`: a newer slopmax is out, once each version.

  All four are sent by default. Each notice now has a title (`Claude pool at 90%`) and the window, share and accounts it is about. Webhooks get these as fields, and commands get them as `SLOPMAX_TITLE`, `SLOPMAX_SPAN`, `SLOPMAX_USED`, `SLOPMAX_FROM` and `SLOPMAX_SESSIONS`. `slopmax notify` lists every kind and marks the ones sent.
- The terminal UI posts slopmax's notifications on the desktop through the terminal, as well as showing them as toasts: when every account of a provider is limited and when it recovers, when an account needs signing in again, and the nudges about limit resets and unused quota. It speaks each terminal's protocol (OSC 99 in kitty; OSC 777 in Rex, Ghostty, WezTerm, foot, rxvt-unicode and VTE terminals; OSC 9 in iTerm2 and elsewhere), passes it through tmux, and posts nothing while the terminal has focus. In Rex it also reports what holds slopmax up with the Program Status Protocol (OSC 7501): an error while every account of a provider is limited, and a sign-in to do while an account is signed out, shown on the tab until it is fixed. `SLOPMAX_TUI_NOTIFY` picks the protocol or turns it off.

### Changed

- The terminal UI and the dashboard post only the kinds in `[notify] events` as desktop notifications, and show the rest without posting them. Until now they posted every notice, including each account's `limited` and `available`, whatever `events` said.

### Fixed

- A pool's 5-hour window no longer counts an account without a 5-hour limit (Claude's Ultra, ChatGPT's Pro) as full while that account's week is spent. Beside an account 20% into its 5 hours, the pool's 5 hours read 60% instead of 10%, and could never fall below half, even after they reset. A blocked account now counts once, in the window that blocked it. Only a block that no window explains still counts as full in the account's shortest window.

## [0.20.3] - 2026-11-27

### Fixed

- A request moves to the next account when an OpenAI API key runs out of credit partway into opening its answer. OpenAI can start the stream and then send `{"type":"insufficient_quota","code":"credit_balance_exhausted"}`. slopmax read only the error's code, did not know that one, and passed the error to the agent while other accounts sat ready. It now reads the code and the type, holds the spent key out, and answers from the next account. A ChatGPT account that refuses the same way, over HTTP or Codex's WebSocket, is moved past too.

## [0.20.2] - 2026-11-25

### Fixed

- Claude and ChatGPT accounts on a Windows laptop with Modern Standby no longer need a new sign-in after the laptop sleeps. Such a laptop wakes by itself for a few seconds at a time with the display off, and a token refresh sent then could be cut off before the new refresh token came back, which spent the old one. slopmax now holds refreshes until someone wakes the laptop, and on any Windows machine for 15 seconds after a resume while the network comes back, as it already did for a Mac's maintenance wakes.
- Codex driven through the Agent Client Protocol adapter (`codex-acp`, as Zed runs it) gets the models ChatGPT keeps for recent Codex versions. slopmax reads Codex's version from its user agent, but the adapter's name has a slash in it (`@agentclientprotocol/codex-acp/0.166.0`), so slopmax read no version and sent ChatGPT none. It now reads the version after the adapter's name.
- Codex on a compatible endpoint that speaks Chat Completions keeps going after the model calls a tool with no arguments. Some servers send such a call with no argument text at all. slopmax passed that on as is, and sent it back in the next request, which strict servers refuse. It now sends `{}` both ways.

## [0.20.1] - 2026-11-23

### Fixed

- Codex sessions with output token replay turned on (`--enable output_token_replay`) keep going when slopmax moves them to another ChatGPT account. With replay on, Codex sends back each earlier message and tool call with an encrypted copy sealed to the account that wrote it. slopmax dropped only the sealed reasoning on a move, so the new account could reject the turn. It now drops the sealed copies of messages and tool calls too, and Codex's readable history goes on as it was. Compaction summaries are left as they are.

## [0.20.0] - 2026-11-22

### Added

- The dashboard opens on Quota. See the next accounts with quota left, when their windows reset, and the pace needed to use the allowance. Past resets estimates the unused value of subscriptions.
- Accounts compares readiness, recent activity, and the tightest shared limit for each subscription. API keys and compatible endpoints have their own group, and each row links directly to its account.

### Changed

- The sidebar groups Quota and Accounts, Analytics and Requests, and Connections and Settings. It remembers its desktop width and opens as a drawer on phones. Hairline dividers, lighter typography, and provider marks carry through both themes.
- Analytics brings usage and performance together. Switch the main chart between tokens, answered requests, and value at API prices. Token charts match their colors to providers, and a model served by multiple providers is attributed to the one that handled it.
- Requests keeps range and outcome controls visible, collects secondary filters in a panel, and shows the outcome first in request details. Connections brings coding agents, client keys, and instructions for other machines onto one page.
- Settings shows the active routing strategy and its effect before you change it. Compare strategies before applying a change, and open Advanced proxy settings for polling, session timeouts, and transport controls.
- The macOS crash check reports requests interrupted by a crash separately from errors on new connections.

### Fixed

- `slopmax update` installs a release made today when mise installed slopmax. mise held a release back for a day by default (its minimum release age) and could read the list of versions from a cache up to an hour old, so `slopmax update` said a new version was out and then failed to install it. It now has mise fetch the list fresh and take the newest release whatever its age; mise's settings are left as they are.

## [0.19.0] - 2026-11-20

### Added

- The web dashboard opens with answered and failed requests, success rate, cache use, equivalent value at API prices, and time to first response. Switch between today, 7 days, and 30 days, or open the selected range in Requests.
- Account readiness shows which providers can take work and when a quota-blocked account is expected back. Subscription cards show quota used and when it resets.

### Changed

- Overview and Usage use the same request chart. Wide bars retain the dithered finish, and narrow bars keep small failures visible. Both light and dark themes fit phone-sized screens.
- Usage shows actual API-key charges alongside the equivalent value at API prices. Estimates mark missing prices and compare periods only when both have complete pricing.

## [0.18.4] - 2026-11-20

### Fixed

- Grok Build's requests show their model and cost. Once xAI's settings say its API takes compressed requests, Grok Build sends each model turn zstd-compressed, which slopmax couldn't read, so nearly every turn was recorded without a model, and so without a price. slopmax now reads compressed request bodies and still sends them on as they came. A body it has to change, such as one carrying reasoning another Grok account sealed after a failover, goes on as plain JSON. Requests already recorded keep their missing model.
- The Requests page names Grok Build. It listed its requests as "Other", and its Agent filter didn't offer Grok Build.
- Grok usage has an API value like Claude's and ChatGPT's. slopmax had no xAI prices; it now knows them for the Grok models Grok Build runs (Grok 4.7, 4.6, 4.5, 4.3 and Grok Build 0.1), doubled from 200K prompt tokens as xAI bills them.

## [0.18.3] - 2026-11-20

### Fixed

- The install script no longer stops at once with `line 39: target?: unbound variable`. Some shells, macOS's `/bin/sh` among them, read the `…` after `$target` as part of the variable's name; the script now braces that name and is plain ASCII.
- `mise run install` builds the web UI first, so a slopmax installed from a checkout has its dashboard.
- The dashboard scrolls in one place. Hidden screen-reader text could stretch the window past the page, so a second scrollbar moved the whole window, header and all.
- The dashboard fits narrow windows: the Access page's buttons and forms, the settings rows, the Overview's subscriptions, and the Usage page's lists wrap instead of running off their cards, and descriptions show in full rather than cut at two lines.
- A subscription's Resets ahead lines its day labels up over the lanes, and gives the lanes more room in a narrow window.

### Changed

- The README is shorter: what slopmax does and why, how to install it, and how it compares. The details live in [docs/](docs/).

## [0.18.2] - 2026-11-20

### Fixed

- Claude Code's advisor keeps working when a conversation moves to another Claude account. Claude seals each advisor result to the account that asked for it and refuses it from any other ("Advisor tool result content could not be processed"), so the first turn after a failover was refused, and Claude Code went on without any of the conversation's advice, even what the new account gave later. slopmax now remembers which account made each advisor call and leaves out only the results the new account can't read, before sending. If Claude still refuses one, after a restart for instance, slopmax sends the turn again without them itself, and Claude Code doesn't see the error. Anthropic API keys get the same treatment.
- Claude Code on a GPT model shows the model's refusal. When a model declined, it said why in a refusal rather than in text, which slopmax dropped, so Claude Code got an empty answer. Refusals now arrive as the answer's text, from ChatGPT accounts and from Responses and Chat endpoints alike.

## [0.18.1] - 2026-11-19

### Fixed

- A sleeping Mac no longer signs your accounts out. On battery, macOS wakes for a few seconds at a time to do maintenance, and a token refresh that came due then could go out just before the Mac slept again: the provider replaced the refresh token, the reply was lost, and the account needed a new sign-in. slopmax now waits for the Mac to wake fully before it refreshes a sign-in, for Claude, ChatGPT and Grok alike.

## [0.18.0] - 2026-11-18

### Changed

- The dashboard's charts are dithered: bars and the fills under lines are a pixel scatter in the series' color, solid at the foot and thinning toward the top, under a soft cap on each bar. The columns you aren't pointing at step back, and a stacked column fades as one. On the Usage page the tokens, requests and API value charts take the colors of the figures above them.
- The bars in the Usage page's lists (models, agents, accounts, what was left on the table) and the Performance page's speeds are dithered too, in their provider's color from the Tokens chart, over a dotted track, instead of thin white lines. The Output speed card gains these bars, and the overview's hours of today have a tooltip.
- "When you work" is a contribution graph: a square per weekday and hour in four shades of the Requests blue, ranked so one busy burst doesn't wash out the rest, with the busiest hour and day, the part of the day most requests fall in, and the weekends' share beside it.
- Notes under the dashboard's figures wrap instead of being cut short, and a name like `a@b.dev (Work)` keeps its label when its column is narrow.
- Trend lines under the Performance page's figures start where there are readings, rather than leaving part of the card empty.
- `slopmax`'s terminal UI draws what the dashboard does: the Tokens chart stacks each provider in its color with a legend, the bars of models, agents, accounts, what was left and speeds take their provider's color, the requests and today's hours take the figures' blue and pink, and "When you work" ranks its hours in four levels of blue with the busiest hour and day, the most active part of the day and the weekends' share beneath. Account names keep their `(label)` when cut.

### Fixed

- Grok accounts show what they've used. slopmax read xAI's plain billing view, whose monthly credits count only on-demand use and stay at 0% on a subscription, however much it's used. It now reads the credits view Grok Build reads: a weekly allowance that grok.com and Grok Build share, shown as a 7-day window that resets when xAI's week ends. The CLIProxyAPI hub reports the period to T3 Code as weekly too.
- "A month at this pace" on the Usage page, on the dashboard and in the terminal UI, shows the same figure on 7 and 30 days, from the average of the last six whole days. It was blank except on 7 days, and there it assumed a full week of use, which halved it for a ledger younger than a week. On Today it is the day so far, scaled up.
- Requests from Grok Build are named Grok Build on the Usage page's agents, not "Other".
- The live Requests feed, on the dashboard and in the terminal UI, shows each request's API value, which it showed as "—".
- A window on models slopmax has no prices for reads "Not priced", not "$0.00 so far", in the terminal UI too.
- The dashboard no longer logs a content security policy violation on every load.
- Smaller wording fixes, in the terminal UI where it says the same: "xAI is reachable", "$20.05 per 1%", "One account" for a pool of one, "0%/h" and "Nothing used lately" for an idle pool, the Usage page's footnote names `[plan_prices]`, and the Session timeout setting says what it does.

## [0.17.1] - 2026-11-18

### Fixed

- A ChatGPT account that refuses a turn inside an HTTP stream now stays out for as long as the refusal says, as it already did over WebSocket. A spent account was set aside for a fixed 5 minutes and an overloaded one for 30 seconds, so slopmax kept going back to them. It now waits until the reset the refusal names, or its Retry-After. "Codex is at capacity", and plans that don't include Codex, now move the turn to another account inside a stream too.

## [0.17.0] - 2026-11-18

### Added

- GPT-6.2 Astra and GPT-6.2 Sol, which ChatGPT now lists for Codex, are priced: $8 and $2 per million input tokens, $40 and $10 output, $0.40 and $0.10 cached, and twice the input and half again the output past 272K input tokens. They showed no API value before.

### Fixed

- Claude Code on a GPT model can read PDFs: its Read tool hands a PDF back as a document inside the tool result, and slopmax passed on only the line of text beside it ("PDF file read: …"), so the model never saw the file. The document now follows the tool's output, as a tool's images already did, on ChatGPT accounts and on compat endpoints that speak Responses or Chat.
- A project doc Claude Code hands a GPT model as a text document keeps its title and context: the model got the doc's text with no name, so it could not tell which file it was reading.

## [0.16.0] - 2026-11-18

### Added

- The dashboard's overview opens with API value and tokens per day: the last 7 days' average, how it moved week over week, and a line over the month. Every figure on the overview, Usage and Performance pages now carries its own trend line over the range.

### Fixed

- The Requests page no longer lists agents' housekeeping as blank rows: Claude Code listing models (`GET /v1/models`), token counts, and Grok Build fetching its settings moved no tokens and showed with no model. Every other count already left them out; the page now does too, and so does `slopmax requests`. The live feed no longer shows them either.
- The dashboard's forecast names the first account out in full: it showed the part before the `@`, so two logins of one address read the same.

### Changed

- The Requests page answers in about a millisecond over any range: its totals and filters are counted from the history the daemon keeps in memory, and only the hours a page's rows are in are read from the ledger. At 8,000 requests a day a 30-day page took 223 ms and now takes 0.6 ms; at 40,000 a day, 1.1 s and now 0.9 ms. An open dashboard or TUI asks for it every few seconds while requests flow.
- The daemon reads its ledger into the history and pool indexes as it starts, not on the first view, so the first dashboard or Requests page after a start no longer waits on it (half a second at 8,000 requests a day, three at 40,000). A page asked for while it reads waits for that read instead of starting a second.
- The provider is called Grok, as Claude and ChatGPT are named for the product and not the plan; SuperGrok, Lite, and Heavy are its plans. The sign-in help lists Claude's Ultra and Team plans beside Pro and Max.
- A window's "Runs out" says which pace it means: an account's row measures the pace since the window began ("at the pace so far"), and the forecast the last few hours ("at the recent pace"), which is why the two can name different days.

## [0.15.1] - 2026-11-17

### Fixed

- Grok Build driven by an editor is still Grok Build: run over ACP, as T3 Code runs it, it names the editor's client before itself (`grok-code-extension/1.0.77 grok-shell/1.0.77 …`), and slopmax refused it with "serves SuperGrok accounts to Grok Build only".

## [0.15.0] - 2026-11-17

The command line is rebuilt on [usage](https://usage.jdx.dev) and regrouped: things are nouns with verbs under them (`account`, `agent`, `proxy`, `key`, `tailscale`), the same verbs and flags mean the same thing everywhere, and every command that prints data takes `--json`. Many commands moved; each moved command now fails with its new spelling, so a script learns it once (`completions` and `tailscale users`/`admins` are kept as hidden aliases). Renamed flags (below) fail as unknown flags.

### Changed

- Commands moved under the thing they act on:

  | Before | Now |
  | --- | --- |
  | `import`, `own`, `use`, `label`, `priority`, `order`, `enable`, `disable`, `redeem`, `remove` | `account import`, `account adopt`, `account use`, `account rename`, `account priority`, `account order`, `account enable`, `account disable`, `account redeem`, `account remove` |
  | `ls` | `status` |
  | `use auto` | `account use --auto` |
  | `start`, `stop`, `logs`, `serve` | `proxy start`, `proxy stop`, `proxy logs`, `proxy serve` |
  | `service install`, `service uninstall`, `service status` | `proxy install`, `proxy uninstall`, `proxy status` |
  | `setup <agent>`, `setup <agent> --undo`, `env <agent>` | `agent connect <agent>`, `agent disconnect <agent>`, `agent env <agent>` |
  | `tailscale users …`, `tailscale admins …` | `tailscale user …`, `tailscale admin …` (names as separate words, or comma-separated) |
  | `notify` | `notify test` (`notify` alone shows where notifications go) |
  | `completions <shell>` | `completion <shell>` |

  `slopmax login` and `slopmax run` stay as shortcuts for `account add` and `agent run`, and `slopmax serve` still runs the proxy, as the login services installed before run it.
- Flags renamed: `--own` is `--adopt` (`account import`, `setup`), `setup --hub`'s `--key` and `--name` are `--hub-key` and `--key-name`, and `dashboard --print` is `dashboard --no-browser`, as `login` has it.
- `account remove` and `key remove` ask before forgetting an account or revoking a key, as `account redeem` asks before spending a limit reset. Without a terminal all three fail unless given `--yes`, rather than doing nothing.
- A command line that doesn't parse says so as before, with the possible values and a suggestion, and exits 2; a value outside a flag's choices (`--by week`, `--strategy sideways`) is now such an error.
- Shell completion completes every subcommand, flag, and value, the accounts and key names included, for bash, zsh, fish, nushell, PowerShell, and elvish; `slopmax completion <shell> --install` puts the script where the shell looks.
- `--help` shows examples, the environment variables slopmax reads, and what each exit code means.
- `slopmax` alone at a terminal starts the proxy if it isn't running (as `slopmax dashboard` does) and opens the terminal UI, instead of printing the accounts' standing; piped or redirected, it prints the standing as before, and `slopmax status` always does.

### Added

- A terminal UI: `slopmax tui`, and `slopmax` alone at a terminal. It has the dashboard's pages (the overview, each provider's pool and forecast, usage, performance, the live request feed, agents, access, diagnostics, and settings), follows the proxy's event stream, and turns accounts on and off, prefers, checks and redeems them, connects agents, makes and revokes client keys, and changes the live settings, asking first where a change can't be taken back. It draws in the terminal's own colors, takes the mouse, and works against this machine's proxy or a hub.
- `slopmax account list`: the accounts, numbered as every `<account>` takes them. `slopmax account` alone lists them too.
- `slopmax account check <account>`: lifts slopmax's hold on an account and reads its usage again, as the dashboard's Check does.
- `slopmax requests`: the requests the proxy answered, newest first, as the dashboard's Requests page lists them (`--failed`, `--account`, `--model`, `-n`, `--json`).
- `slopmax agent list`: the agents, and whether each points at slopmax.
- `slopmax proxy status`, which also tells a proxy started from another home, and `slopmax proxy restart`, which hands the proxy's connections to a new process as an update does.
- `--json` on every command that prints data: `account [list]`, `account order`, `account check`, `agent [list]`, `proxy [status]`, `key [list]`, `config` (keyed as `config` takes the settings, with typed values), `tailscale user` and `admin`, `notify`, `doctor`, `requests` (with `--offset` to page back), and `update --check`.
- `slopmax __usage_spec__` prints the command line as a usage spec, each command marked as reading, changing, or destroying; the spec and a CLI reference made from it are in [docs/cli](docs/cli/README.md).

### Fixed

- The dashboard named the config file `config.json`; it is `config.toml`.
- Codex run by another app, such as T3 Code or the Codex desktop app, shows as sent by Codex rather than Other, and its version reaches ChatGPT as Codex's own does. Those apps give Codex their own name, which slopmax didn't recognize; every request Codex makes carries its window id, which slopmax now reads instead.

## [0.14.1] - 2026-11-17

### Fixed

- A ChatGPT account that said it was overloaded inside Codex's WebSocket is set aside for as long as ChatGPT asked. ChatGPT puts that delay (often five minutes) inside the error rather than beside it, so slopmax missed it and tried the account again after 30 seconds, sending Codex back to reconnect to a server still refusing it.

## [0.14.0] - 2026-11-16

slopmax is its CLI and the dashboard it serves: the desktop apps are gone. `slopmax tailscale on` no longer needs root: Tailscale now reaches the hub at a private path on the proxy's port rather than at its socket, which Tailscale lets only root publish. Your machines still need no key, and a hub on Windows or Tailscale's macOS app now needs none either. Run `slopmax tailscale on` again on a hub published before, to move it.

### Changed

- `slopmax tailscale on` publishes the proxy's port under a private path made from the owner key, which only Tailscale is told, instead of slopmax's socket. Tailscale's operator may publish it, so on Linux `sudo tailscale set --operator=$USER` once is all the setup, and `on` and `off` need no sudo after. A request under the path is the tailnet's when it came from Tailscale: on Linux its connection must belong to root or you, so another user of the machine, who can read the path back from Tailscale, can't pass for your tailnet. On a hub published at the socket or the bare port before, `on` moves it to the path. `--socket` still publishes the socket, and `--loopback` the bare port.
- Machines need no key for a hub on Windows, or one that uses Tailscale's macOS app.
- Adding a Claude or ChatGPT subscription by key is refused with "…through `slopmax login <provider>` or the dashboard" rather than "…, or the app".

### Removed

- The desktop apps: the macOS app (`apple/`), `slopmax-app` and the GPUI app, with their CI workflows, the icon files only they used, and the dashboard's code for running in a desktop window (its menu bar panel, start and stop buttons, and the bridge to an app). The CLI, with the dashboard it serves, is slopmax's interface. A `~/.slopmax/app.toml` left by the app is no longer read and can be deleted.
- `slopmax daemon-info`, which the apps ran to find the proxy and its key.
- The `exe` field of the event stream's `Hello`, which the apps compared with the CLI they shipped.

### Fixed

- `slopmax tailscale on --socket` says what to run when Tailscale refuses to publish slopmax's socket. Tailscale lets only root publish a socket: it lets an operator too only when the operator may run `sudo tailscale`, which it checks under the account's full name rather than its login (so it fails where the two differ, such as `ec2-user`, "EC2 Default User"), and its next release drops the operator altogether. slopmax showed Tailscale's raw 401; it now gives the one `sudo tailscale serve` command.
- `slopmax tailscale on` finishes when slopmax is already published, by hand or by an earlier run: it no longer asks Tailscale to publish it again, which needed root just to change nothing.
- The dashboard said it could not open a link, such as the release notes or a sign-in address, even when the browser had opened it.
- `slopmax start` with another `SLOPMAX_HOME` starts that home's proxy. The login service, one per machine, runs the proxy for the home it was installed from, but `start` from any home started the service instead, which ran the other home's proxy, and then waited in vain for its own. `slopmax stop`, `service status` and `doctor` now also tell the service's home from this one, and `service uninstall` refuses to remove another home's service.

## [0.13.1] - 2026-11-16

### Fixed

- Claude Code's advisor works with a model you name through slopmax: an alias, a selector such as `work/claude-opus-5-5`, or a fallback. slopmax asked for the routed model but sent the advisor tool's own model on under the name Claude Code used, so Claude refused the request (`tools.N.model: work/claude-opus-5-5`) and Claude Code turned the advisor off for the conversation. The advisor now asks for the same model the request does, where it named the same one.

## [0.13.0] - 2026-11-16

Your other machines can now use one machine's accounts over your Tailscale tailnet, without a key. Only that machine, the hub, refreshes each login, so copies no longer sign each other out. The dashboard is rebuilt on shadcn/ui, forecasts each subscription pool, and looks back over every request. Changes to rely on: a client key sent to `/slopmax/api` now gets 403 instead of 401, and an older slopmax can't read a config.toml with `[tailscale]` or `[hub]`.

### Added

- `slopmax tailscale on` publishes slopmax to your tailnet with `tailscale serve`; the proxy itself still listens on 127.0.0.1 only. On Linux it first needs `sudo tailscale set --operator=$USER` once, and says so; slopmax never runs sudo. `slopmax tailscale off` stops publishing, and `slopmax tailscale status` shows where slopmax is published and who may use it.
- Your machines use the hub without a key: Tailscale tells slopmax which machine is asking. Machines signed in as a login in `[tailscale] users` use the proxy and see slopmax's status, usage and history; machines in `[tailscale] admins` may also manage it. `slopmax tailscale users` and `slopmax tailscale admins` change the lists. Tagged machines, and hubs on Windows or with Tailscale's macOS app, use client keys as before.
- `slopmax setup --hub <machine>` on another machine points its Claude Code and Codex at the hub; it runs no proxy of its own, and its commands go to the hub. `slopmax setup --hub off` goes back to its own accounts. On a new machine, `slopmax setup` offers a hub it finds on your tailnet.
- `slopmax usage --by machine` shows which of your machines sent what. The ledger records the machine that sent each request: a client key's name, or a tailnet machine's.
- The dashboard opens from your tailnet without a key, on any of your machines or your phone, read-only unless the machine is an admin. Its Access page shows how your other machines reach slopmax, its Usage page sums usage by machine, and its live feed names the machine each request came from.
- `GET` and `PATCH /slopmax/api/tailnet`, and `/healthz` says what the caller may do (`access`, `login`, `machine`, and `via` over the tailnet). `slopmax doctor` checks the published hub, or the hub a machine uses.
- Each subscription's page forecasts its pool. A chart shows the pool's 5-hour or weekly use over the last day or week, then where it is heading at the recent pace as each account's window resets. Under it: the pace against the one that would last the window, when the pool would run dry, which account would run out first, and what the next reset gives back.
- The proxy records each pool's quota every 2 minutes, in the usage ledger, when it changed or an hour has passed. The forecast fills in from the first reading.
- A lane per account shows its resets over the next week, so resets bunched together stand out.
- Each account shows its last day as a strip of half hours, green where requests were answered and amber or red where they failed, and each window shows what it has served so far at API prices and what a percent of it has bought.
- `GET /slopmax/api/pools/{provider}` answers all of it, for any client.
- The Requests page looks back over today, 7 days or 30 days of the ledger as well as the live feed. It filters by account, model, agent and outcome (answered, failed, or saved by failover), sums what matched, and shows each request's cost at API prices. A row opens the request in full: the machine that sent it, its tokens by kind, the accounts tried, its status in words, and how it ended. The listing exports as CSV.
- `GET /slopmax/api/requests` answers the ledger's requests a page at a time, filtered.
- A limited or throttled account has a Check now button, and every account's menu has Check its limits now: slopmax lifts its own hold on the account and reads its usage again, so an account whose limit has passed is back at once. `POST /slopmax/api/accounts/{id}/check` does the same for any client.
- The overview has a Last day section: each subscription account's requests in half hours, and today's failed requests with a link to all of them on the Requests page.
- The Usage page's figures and the overview's Today say how each moved since the span before: yesterday up to this hour, or the 7 days before. The history API carries the earlier span's totals as `previous`.
- The overview says when a newer slopmax is out, with the command that updates this install (`slopmax update`, or the package manager's), a button that copies it, and a link to the release notes. The report carries it as `update`.
- Settings › Appearance › Hide email addresses masks every address the dashboard shows, as `a•••@s•••.dev`, for screen sharing and streams: account names, tailnet logins, nudges, toasts, notifications and exports.

### Changed

- Tailscale and forwarding headers (`Tailscale-*`, `X-Forwarded-*`, `Forwarded`) are no longer sent on to providers.
- The dashboard and `/slopmax/api` need view or admin access per endpoint: the owner key has both, a machine's tailnet identity may have either, and client keys have neither, as before. A machine set up with `slopmax setup --hub` sends its client key, and may still do what its tailnet login may, so `slopmax status` works there.
- A client key sent to `/slopmax/api` now gets 403 instead of 401: slopmax knows the key, and it reaches the proxy only.
- Requests that come through Tailscale Funnel are refused with 403, even with a key.
- An older slopmax can't read a config.toml with `[tailscale]` or `[hub]`. Remove those tables before going back to one.
- The web dashboard is rebuilt on shadcn/ui: its components, its neutral theme and the Geist font, in light and dark. The page content is centred, up to 1152 px wide.
- The usage and performance charts are Recharts charts. Each bar or point shows its figures on hover.
- The sidebar collapses to the edge and becomes a sheet on a narrow window. Its edge still drags to resize it, and `\` still shows or hides it.
- Toasts use Sonner. The dashboard's content security policy now allows Sonner's stylesheet by its hash, and nothing else inline.
- The dashboard's scripts are larger: about 390 KB with brotli, up from 310 KB, mostly the charts.

### Fixed

- The dashboard's sidebar had been drawn in the page's background color instead of its own.

## [0.12.0] - 2026-11-15

The login service keeps the proxy's listening socket open, so a crash or a restart no longer refuses a single connection, and on macOS an update leaves no stand-in process behind. One change to rely on: on macOS, `slopmax stop` now unloads the login agent until `slopmax start` or the next login.

### Changed

- The login service keeps the proxy's listening socket between one process and the next. systemd holds it in the unit's file-descriptor store, and launchd owns it outright, as the plist now says. After a crash, a `systemctl restart`, or a restart of the agent, requests wait about a second for the new process instead of being refused. The proxy rewrites an older Linux unit by itself, with nothing restarted.
- On macOS, an update no longer leaves the old process running as a stand-in for the new one. Once the old one has finished its requests, it exits, and launchd starts the service again: that process takes launchd's socket and has the process the proxy moved to make way. It saves its state, lets go of the home, and finishes its own requests. Moving from 0.11 or older writes the login agent anew with `slopmax update`, which restarts the proxy once.
- On macOS, `slopmax stop` unloads the login agent, since launchd would otherwise start the proxy again for the next connection to the socket it holds. `slopmax start` loads it again, and so does the next login. Changing `listen` takes `slopmax service install`, which writes the new address into the agent.
- `slopmax status` says when the login service was written by another version or for another listen address.

## [0.11.0] - 2026-11-15

slopmax updates itself, and the running proxy moves to a new version without refusing or cutting off a single connection. One change to rely on: the Linux login service is now a `Type=notify` unit that runs `~/.slopmax/bin/slopmax`, which updates move to each new binary.

### Added

- `slopmax update` installs the newest release the way slopmax was installed and moves the running proxy to it. Installed by the install script, it downloads the release, checks its SHA-256, and replaces the binary in place. Installed by mise, it runs `mise upgrade`, moving a version pinned in the global mise config. Installed by Homebrew, cargo, or Nix, it prints the command to run. `slopmax update --check` only looks.
- The proxy moves to a new binary without a gap. It hands its listening socket to the new one, which takes every new connection from its first moment, and finishes what it has: streams run to their end, Codex's sockets finish their turn before closing, and requests on connections already open are still answered. Under systemd, the new process becomes the service's main one.
- The proxy follows updates made another way. Within a minute of a newer slopmax being installed (`mise upgrade`, the install script run again, `brew upgrade`), it moves to it.
- The proxy looks up the newest release once a day, one request to github.com, and `slopmax status` says when one is out, and when the proxy runs an older version than the CLI. `check_updates = false` or `SLOPMAX_NO_UPDATE_CHECK=1` turns the lookup off.

### Changed

- The login service runs `~/.slopmax/bin/slopmax`, a link to the installed binary. mise removes old versions a day after an upgrade, and a service that named a version's own path would have failed at its next start.
- The Linux unit is `Type=notify`: systemd counts the proxy started once it listens. After a crash it restarts within a second, as often as it takes, rather than after 5 seconds.
- `POST /slopmax/api/shutdown {"restart": true}` restarts the proxy by handing its socket to a new process, so nothing is refused while it starts. The request also takes `exe`, a binary to hand the proxy to.
- A stopping proxy closes its listener at once. Connections that came in while it drained used to wait for an answer and then be reset; now they are refused at once, and agents retry at once.

### Fixed

- The install script checks the download's SHA-256. It asked for the checksum under the wrong file name, found none, and went on without checking. It now fails when the checksum is missing or doesn't match, and puts the new binary in place with a rename, so a running proxy keeps its file.

## [0.10.1] - 2026-11-15

Claude requests count their tokens again, and moving the Linux login service to a new version no longer leaves the proxy stopped.

### Fixed

- Claude requests count their tokens again. Anthropic now sends Claude Code's answers gzip-compressed, and slopmax passed compressed answers through unread, so every Claude request showed 0 tokens in `slopmax status`, the dashboard's costs and value figures, and the history. slopmax now reads a decompressed copy of gzip and deflate answers. What Claude Code receives is unchanged.
- On Linux, `slopmax service install` run while the service is already running, as when moving to a new version, no longer leaves the proxy stopped. It now restarts the service on the new binary. Before, the old proxy stopped and nothing started again until the next login or `slopmax start`.

## [0.10.0] - 2026-11-15

slopmax now pools SuperGrok subscriptions for Grok Build. One change to rely on: with a SuperGrok account connected, xAI API keys serve Grok Build only as paid overflow. T3 Code shows when a spent pool frees up, and an account's old sign-in error clears once it signs in again.

### Added

- SuperGrok subscriptions, for Grok Build. `slopmax login grok` signs in with xAI's device code, `slopmax import cliproxyapi` brings over CLIProxyAPI's xAI sign-ins, and `slopmax run grok`, `env grok`, and `setup grok` point Grok Build at the proxy (`/grok/v1`) through its chat-proxy and auth-provider settings. Sessions stay on one account by Grok Build's conversation group and move when an account's monthly allowance is spent. Each account's allowance, read from xAI's billing endpoint, shows as a 30-day window, and its plan (`lite`, `supergrok`, `plus`, or `heavy`, as `[plan_prices]` names them under `grok/`) is priced for the dashboard's value figures. SuperGrok accounts serve Grok Build alone. The dashboard signs in to SuperGrok, and `slopmax doctor` checks Grok Build's wiring, that its own xAI sign-in isn't bypassing slopmax, and that xAI is reachable. The CLIProxyAPI hub lists SuperGrok accounts as `xai`, as CLIProxyAPI does, and answers T3 Code's read of their allowance from slopmax's own reading.

### Changed

- xAI API keys now back SuperGrok: with a SuperGrok account connected, they serve Grok Build only as paid overflow (`paid_overflow = true`). They still serve `grok-*` models to every other client.
- When every account is rate limited, the agent's error says when the first frees up as `(reset after 2h 5m 12s)`, to the second, so T3 Code and other apps running Claude Code show the time.
- A limit reset redeemed from T3 Code goes to ChatGPT with T3's own request id, so a retry from any machine is answered as the first was, and a redemption that names no reset spends the soonest to expire, as ChatGPT does.

### Fixed

- An account's last error, such as `usage poll: refresh token rejected`, no longer stays in `slopmax status` and the dashboard after you sign in again. Signing in again or a successful usage check now clears it. Before, only a request served by the account did, so an account that fill-first wasn't using kept the old error.

## [0.9.0] - 2026-11-15

New sessions now fill accounts in an order you set, and limit resets are no longer redeemed by themselves. Both are new defaults: a config that names its own keeps it. Errors and empty states across the CLI, the proxy and the dashboard now say what happened and what to run.

### Added

- `slopmax order` shows the order new sessions use accounts in, and `slopmax order 3 1` puts accounts 3 and 1 first, in that order, the rest following as they were. Priority tiers still come first.

### Changed

- New sessions now fill accounts in order (`fill-first`), moving to the next only when one is limited, instead of spending the quota that resets soonest. `strategy = "reset-first"` brings back the old default.
- Limit resets are no longer redeemed by themselves before they expire; the `reset-expiring` notification says when one is about to lapse, and `slopmax redeem` spends it. `redeem_expiring_credits = true` brings back the old default.
- When no account is connected for what a request asks for, the agent gets a 503 that names the command adding one, such as `slopmax has no Claude account connected yet; run `slopmax login claude` (or `slopmax import`)`, instead of a 404 that Claude Code reads as an unknown model.
- When every account fails a request, the agent hears why: `every Claude account failed: couldn't connect to api.anthropic.com (connection refused). Check your network, or run `slopmax logs`.` When every account is disabled or signed out, it names them and the command that fixes each.
- Network errors read plainly in `slopmax status`, the log, notifications and the agent's errors: `couldn't connect to api.anthropic.com (connection refused)`, `couldn't find api.anthropic.com (DNS lookup failed)`, `api.anthropic.com closed the connection before it answered`. A new connection the server closes before the request goes out is tried once more.
- When every kept connection to a provider is busy, a request takes the first to come free if that is sooner than making a new one.
- `slopmax config` names settings as you type them (`poll_mins`, not `pollMinutes`), whether or not the proxy runs, and takes `refresh_tokens` and `websockets` with the proxy stopped too. `slopmax config listen` shows the address and how to change it.
- `slopmax login compat` for an endpoint and key already connected says it updated that account. An endpoint or key check that doesn't answer is still saved, and you're told so, in the CLI and the dashboard.
- A reference that matches several accounts lists them by their `slopmax status` numbers. `slopmax label` and `login --label` refuse a label another account already goes by. `slopmax use` refuses a disabled account.
- `slopmax status` shows a signed-out account as `signed out: run `slopmax login claude``; the detail stays in `--json` and `slopmax doctor`.
- `slopmax usage` leaves out rows with no successful requests, and when every request failed it says so instead of showing zeros.
- `slopmax start` with an older version running says so, and how to restart it. `slopmax doctor` warns about accounts whose last request failed, and says to install Claude Code or Codex first when it is not on PATH.
- Notification failures say what happened (`the notify command exited with 3 (no output)`), and a `[notify] webhook` that isn't a web address is a config error when the config loads.
- Signing in without a terminal, when the sign-in needs a pasted code, is refused before the link is shown; pasted codes that don't fit, codes from an earlier sign-in and the time limit each say what to do next. Argument mistakes say what's expected (`priority must be a whole number, like 2 or -1`), and `--import`, `--agents` and `--login` list the values they take.
- The dashboard says which action failed (`Could not rename ana@studio.dev: …`), shows progress while it adds a key or an endpoint, imports, makes a client key or refreshes usage, and those buttons can't be pressed twice. A page that couldn't read something offers Try again, and after slopmax answers again the dashboard reads everything again. Quiet pages link to Agents, and its key gate checks a key before opening.

### Fixed

- A config.toml with a mistake stopped every command, even `slopmax stop`. The error names the line and how to fix it; `stop`, `logs`, `daemon-info`, `config <name> <value>` and `completions` work anyway, and `doctor` reports it beside its other checks.
- A proxy started from another `SLOPMAX_HOME` (or before `api_key` changed) on the same port made commands fail with `missing or invalid slopmax key; see `slopmax env``. They now name it, with its pid, and say how to stop it.
- `slopmax start` took several seconds (over a minute if the port's holder never answered) and then pointed at the log. It now says at once why the proxy did not start, such as `python3 (pid 3836776) is using 127.0.0.1:7567. Set `listen` in config.toml to a free port.` A port below 1024 is reported as needing administrator rights.
- `slopmax run claude` without Claude Code installed left a proxy running and said `No such file or directory`. It now checks first and says to install it (the same for Codex).
- Importing CLIProxyAPI logins with no email gave every one the same id, so each replaced the last; they are now told apart. Ids of other accounts are unchanged. `slopmax import` names each login file it couldn't read, and says where it looked when it found nothing.
- A change through the proxy to an account saved while it ran failed with `no such account`; the proxy now reads its accounts again first.
- `slopmax own` on an account that already refreshes in slopmax, or on an API key, no longer warns about signing out the other tool's copy. `slopmax setup claude` says how to undo once, as a command that runs.
- A minute setting too large for config.toml was written as -1; it is now refused. A token refresh refused with an HTML error page no longer puts the whole page in `last error`. `slopmax status --watch` into a pipe no longer writes screen-clearing codes.
- The dashboard showed raw request errors such as `Transport: Failed to fetch (POST http://…)`; it now says slopmax is not answering. A subscription account signed in moments ago was missing from the Overview until its usage was read; it now shows, with `Limits not read yet`. While slopmax wasn't answering, Agents and Client keys pulsed forever. An import that saved nothing read as a success. Set priority closed and did nothing on anything but a whole number, and Create key cleared the form before slopmax answered.

## [0.8.1] - 2026-11-15

### Changed

- The proxy allocates about a third less for each request it forwards (180 allocations for a Claude Code request, from 265), and keeps its connections to the providers itself: one task watches them while any is open, and an idle proxy wakes for none. The dashboard's 30-day history answers in about 0.3 ms, from 2.5.

### Fixed

- `slopmax usage`, `/history` and the dashboard cost a long prompt at the higher prices the API charges for it: Claude Haiku 5.5 over 100,000 prompt tokens, and GPT models over 272K input tokens, with cache reads and writes counting toward both. Each such request pays them on all of its tokens. They were costed at the prices for shorter prompts, which put a 150K-token Haiku 5.5 request at a fifth of its price.

## [0.8.0] - 2026-11-15

### Added

- On Windows, `slopmax service install` (and `slopmax setup`) starts the proxy at login, as systemd and launchd do elsewhere. It adds `slopmaxw.exe`, which the Windows release archives now carry, to your login programs, with no administrator rights needed. `slopmaxw.exe` runs the proxy without a console window and starts it again 5 seconds after a failure; `slopmax stop` stops both. Before, the proxy on Windows ran only until it was stopped or you logged out.
- `slopmax setup` asks what to do with CLIProxyAPI's logins: follow them while CLIProxyAPI keeps renewing them, take them over so slopmax renews them (signing CLIProxyAPI's copies out), or skip them. It used to offer only following. Unattended, `--own` takes them over.
- `slopmax status` says when accounts follow CLIProxyAPI, and that `slopmax own all` takes them over once it is stopped.

### Changed

- `slopmax login codex --no-browser` signs in with a device code, as on a machine without a browser, since the address may be opened on another machine. With device codes turned off for the workspace, it signs in at the address instead.

### Fixed

- `slopmax login codex --device` fails again when device codes are unavailable, as it did before 0.7.0, rather than waiting for an address nobody can paste when there is no terminal.
- A model refused at its limit is set aside on that account however its name is capitalized, so a request for `Claude-Fable-5-2` no longer goes back to the account that just refused `claude-fable-5-2`.

## [0.7.0] - 2026-11-15

### Added

- While the proxy is stopped, `slopmax status` says how to fill in the accounts it knows no usage for: `slopmax status --refresh` reads it once, and `slopmax start` keeps it current. Such accounts showed only dashes.

### Changed

- `slopmax login codex --device` falls back to signing in at the address, then pasting back the one the browser ends on, when the workspace has device codes turned off, rather than failing.
- `slopmax login claude --no-browser` signs in with the code Anthropic's page shows, as it does on a machine without a browser, since the address may be opened on another machine.

### Fixed

- Signing in to ChatGPT on a machine without a browser, such as a server reached over SSH, shows a device code to enter on any device, from `slopmax login codex` and from the dashboard as `slopmax setup` already did. It used to send the browser to a localhost page that cannot load.
- Over SSH, a sign-in no longer opens a browser on the far machine's screen, which nobody at the terminal sees, even when that machine has a desktop. It takes a code instead. The terminal decides this, not the proxy, which runs without SSH in its environment.

## [0.6.0] - 2026-11-14

### Added

- `slopmax usage` prices Claude Haiku 5.5, Claude Mythos 5.2, Claude Opus 4.5 and Claude Sonnet 4.5, and GPT-6 Astra, GPT-6.1 Sol and Terra, and GPT-5.6 Sol, Terra and Luna, which Claude and ChatGPT now offer. Their usage showed no cost before.

### Fixed

- Claude Fable 5.2's usage is costed at its own list price, $8 and $40 per million tokens with cache reads at $0.20, rather than Fable 5.1's higher one, and Claude Sonnet 5.5's cache reads at $0.10 rather than $0.20. `slopmax usage` overstated both.

## [0.5.1] - 2026-11-13

### Fixed

- A thinking model behind a Chat endpoint that sends its answer in typed parts, as Mistral's do, now reaches Claude Code and Codex whole. slopmax dropped every part, so the answer came through with pieces missing, or empty, and Codex never showed the thinking.
- When a Chat endpoint sends a model's thinking under two names at once, `reasoning_content` and `reasoning`, Codex shows it once rather than twice.

## [0.5.0] - 2026-11-12

### Added

- Claude Fable 5.2 is priced, at Fable 5.1's rates. Its usage showed no cost before.

### Fixed

- Claude Code can run tools on a thinking model behind a Chat endpoint, such as DeepSeek's. From the second tool call on, the endpoint refused the request ("reasoning_content in the thinking mode must be passed back"), because Claude Code is not shown the model's thinking and so cannot send it back. slopmax now remembers that thinking and returns it with the turn it led to.
- Codex can compact a conversation on an endpoint that speaks Responses but cannot compact, such as Ollama's. The endpoint used to refuse the compaction request or answer it as an ordinary turn. slopmax now asks the model for a summary itself, as it already did for Chat endpoints.

## [0.4.4] - 2026-11-09

### Fixed

- Signing in to Claude works again. Since early November claude.ai refuses a sign-in that does not ask for the Console scope, as Claude Code's does, and shows "Invalid request format". Accounts already signed in were not affected.
- A Claude account or model refused at its limit is no longer set aside until the next billing month. When extra usage is the limit in question, Claude can report the month's end as the reset; slopmax now ignores any reset more than a week away, and waits the time Claude asks instead.
- ChatGPT accounts renew their sign-in once it is six days old rather than nine. ChatGPT now cancels sign-ins about a week after they are issued, although they claim ten days, which cost a refused request and a refresh each time.
- When ChatGPT answers Codex over its WebSocket with "Codex is at capacity" (`turn_rate_limit_exceeded`), Codex moves to another account, as it already did over HTTP, and the account is set aside only for as long as ChatGPT asks.
- A tool Claude Code adds partway through a conversation, such as a subagent's `SubagentHandback`, now reaches GPT models too. Before, the model was told the tool was available but could not call it.
- When a GPT model answers in two messages, saying what it is about to do and then answering, the two no longer run together in Claude Code and Chat clients.
- A provider that accepts a connection but never completes the TLS handshake now fails the request after 20 seconds, and slopmax moves on, where it used to wait 10 minutes.

## [0.4.3] - 2026-11-09

### Changed

- Claude's plans go by their new names: Max 20x is Ultra and Max 5x is Max, as Anthropic renamed them on 2026-10-30. Accounts signed in before then are renamed at their next usage check. `[plan_prices]` takes `"claude/ultra"` and `"claude/max"`, and the old names still work.
- A pool's usage weighs Claude plans by their weekly allowance, 5 and 10 times Pro's for Max and Ultra, where Max 20x used to count as 20.

### Fixed

- Plans without a 5-hour limit, Claude Ultra once verified and ChatGPT Pro, no longer make a pool's 5-hour window look fuller than it is. They count as room in it, so a spent 5-hour window on another account shows as part of the pool rather than all of it.

## [0.4.2] - 2026-11-09

### Fixed

- Signing in to Claude on a machine without a browser, such as a server reached over SSH, no longer sends the browser to a localhost page that cannot load. Anthropic's own page shows a code to paste back instead, as Claude Code does. The dashboard asks for the code too. With a browser on the same machine, nothing changes.

## [0.4.1] - 2026-11-09

### Security

- rustls 0.23.46, which fixes GHSA-c8m5-c952-6cm4, GHSA-h2v8-394m-p7vv, GHSA-w44r-93j7-qv28 and GHSA-vp88-798v-h67f.

### Fixed

- On Windows, asking whether the proxy runs when it does not (`slopmax status`, the apps, `doctor`) answers at once instead of after a second or two. Windows sends a refused connection's SYN again before giving up; slopmax now turns that off for connections to this machine, as curl and Chrome do.

## [0.4.0] - 2026-11-09

### Added

- A native macOS app (`apple/`): a menu bar item showing the fullest pool window, and a window with the overview, accounts, usage charts, recent requests, settings and sign-in, in SwiftUI. It is a client of the daemon's API and its event stream, with no logic of its own: the daemon is the bundled CLI, run at login as a launch agent, and an update restarts it (`/shutdown {"restart": true}`, exit 75). Its core (`SlopmaxKit`) decodes the same contract fixtures as Rust and TypeScript, and is tested on macOS and Linux.
- `slopmax daemon-info --json` says where the proxy listens, its key, whether one answers there and which version, the path of this binary, and the login service's state, for the apps that drive it.
- `slopmax-client`, a typed client of `/slopmax/api` and its event stream, which the CLI and the desktop app reach the proxy with.
- A sign-in started through the API (`POST /slopmax/api/logins`) takes a `label` for the account and `noBrowser`, for a client that opens the address itself.
- slopmax's typed API, under `/slopmax/api`: status, refresh, sync, shutdown (with `{"restart": true}`, which exits 75 so the service manager starts it again), accounts (add a key or an endpoint, change, pin, unpin, own, remove, redeem a limit reset), imports, sign-ins started from a browser with their progress on the event stream, settings, client keys, agents, usage, history, and one event stream (`/events`) that pushes the report whenever it changes, each request as it is answered, and sign-in progress, so nothing polls. It is the API the TypeScript UI and the coming macOS app speak; `contract/` holds Rust and TypeScript to the same wire format. The `/slopmax/*` endpoints stay as they are until the dashboard has moved to it.
- Claude's limit resets, such as the one Pro and Max accounts got at Claude Opus 5.5's launch, are listed and redeemed as ChatGPT's are: on request (`slopmax redeem`), in the last three hours before one would expire unused, and when every Claude account is spent (`redeem_when_exhausted`). Claude lists and spends them for Claude Code alone, so slopmax makes those two calls with the user agent Claude Code last sent through it, and neither before Claude Code has sent a request.
- The dashboard's API can rename (`/slopmax/accounts/<id>/label`) and remove (`…/remove`) accounts, and `POST /slopmax/sync` applies changes made on disk at once instead of at the proxy's next check.
- A `round-robin` strategy hands each new session to the account handed one longest ago. An agent's housekeeping, such as Claude Code listing models before a session, takes no turn.
- `session_affinity = false` places every request by the strategy, for load balancing at the cost of the prompt cache. A request can decide for itself with the header `x-slopmax-affinity: on` or `off`. The session's last account is still remembered, so state another account minted is dropped when a request lands elsewhere. slopmax's own `x-slopmax-*` headers never reach a provider.
- A server error (500, 502, 503, 504, or 529) is retried once on the same account, keeping the session's cache, then on the next account; the client sees it only when every account answered so.
- The proxy applies a changed config.toml without a restart; only the address needs one. Background tasks such as polling and redeeming read the config each time they run.
- `GET` and `POST /slopmax/settings` read and change the strategy, session affinity, and the redeem settings while the proxy runs, keeping config.toml's comments. `GET /slopmax/history` serves the same usage analytics the desktop app charts: tokens, cost, failovers, caching, speed, and the split by account, model, and agent.
- API prices for GPT-6 Sol and Luna, so ChatGPT usage is costed beside Claude's.
- `slopmax setup` takes you from nothing to a running proxy: choose the kinds of accounts to pool and sign in or add keys, choose the strategy and session affinity, wire the agents, and start the proxy at login. With `--yes`, or without a terminal, it asks nothing and takes flags instead (`--import`, `--login`, `--keys-from-env`, `--strategy`, `--affinity`, `--agents`, `--no-service`), so an agent or a script can run it. `slopmax init` is its alias, and `slopmax setup <agent>` still wires one agent.
- `slopmax config` lists the settings that apply while the proxy runs, shows one, or changes one and has the proxy apply it at once.
- Left on the table: slopmax notes each window that resets with how much of it was used, and values the unused part of each week at the plan's price (list prices, or `[plan_prices]`). `slopmax usage`, the dashboard, and the app show it by account.
- Two notifications, on by default: `reset-expiring`, a limit reset lapsing within the day that slopmax won't redeem by itself, and `quota-unused`, a week resetting within the day with a quarter or more unused. `slopmax status`, the dashboard, and the app list them, and the app posts them.
- Each pool says where a new session would go and why (`slopmax status`, `/slopmax/status`), and shows its model-scoped windows, such as a weekly Fable cap.
- slopmax's icon, a glass Option key (⌥) on a cobalt tile, everywhere slopmax shows one: the README, the dashboard's logo and favicon, the macOS app's icon and menu bar glyph, the desktop app's logo, tray and bundle, and `slopmax.exe` on Windows. Its Blender source and the script that derives every size are in `assets/icon`. The cobalt replaces the pink as the accent.

### Removed

- The first API under `/slopmax/` (`/slopmax/status`, `/slopmax/accounts/<id>/<action>`, `/slopmax/events` and the rest): every client of slopmax's own uses `/slopmax/api`, and the old addresses answer 404, naming it. A script that called them moves to the matching `/slopmax/api` endpoint, listed in the README.
- The TypeScript slopmax (its engine, CLI and Electron app), which was measured against the Rust one and lost in every configuration. Rust is the one core and CLI. The web dashboard stays, moved to `web/`, on `@slopmax/client`, the TypeScript client of the API.

### Changed

- The proxy keeps the windows that reset in its usage ledger, beside the month's requests, instead of in `windows.jsonl`, which is still read for what earlier versions wrote.
- A pin set, dropped, or taken away by removing an account is saved the moment it changes. The proxy's background work runs every 30 seconds rather than 15, waking six times a minute while idle; a notice comes at most 30 seconds after its cause.
- A client key with a name already taken is refused with 409 Conflict, and a setting the API cannot take with 400, rather than 500.
- The proxy, its API and its background work are their own crate, `slopmax-daemon`, on the engine, `slopmax-core`; neither reads the environment behind its caller, so every path comes from the home the CLI or the daemon starts with.
- While the proxy runs, the CLI changes what it holds through its API instead of in the files: `use`, `label`, `priority`, `enable`, `disable`, `remove`, `own`, `redeem`, `import`, `login`, `key` and `config`. A sign-in started from the CLI follows the proxy's progress events, takes an address pasted from another machine, and cancels on Ctrl-C. With no proxy running, the CLI changes the files itself, as before.
- `slopmax status --watch` follows the proxy's event stream, redrawing the moment the report changes and once a minute for its countdowns, instead of asking every 5 seconds. `slopmax status --json` prints the API's report (camelCase, as `/slopmax/api/status` answers), from the proxy or read from disk.
- The pins `slopmax use` sets, the nudges already told, and what was last seen of Codex live in `state.toml`, which the proxy alone writes while it runs; `pins.toml` and `nudged.toml` are read once into it and left in place. The proxy no longer reads a month of the ledger at every start to find the model Codex used last.
- The usage history (`/slopmax/api/history`, the app's charts) is kept by the hour in the proxy once first asked for, and added to as each request is answered, so it answers in about a millisecond without reading the ledger again. Medians of time to first byte and of speed are within 0.1% of the exact ones.
- The desktop app is a client of the proxy's API and nothing else: it changes nothing on disk, follows the event stream instead of asking every 2 seconds, and posts the notices the proxy tells, which the proxy remembers across restarts, instead of deciding them itself. It runs the slopmax CLI it ships with to find, start, and install the proxy. Its notification switch is kept in `app.toml`; the `desktop-notified` file is no longer used.
- The proxy's background work (saving state, watching for notices, the rescan, polls, limit resets, warming, refreshes) runs on one timer instead of eight, waking about once every 15 seconds while idle, and the state is written only when it changed. The notices it tells now also go out on the API's event stream, which the macOS app posts as notifications.
- slopmax keeps its accounts and state as TOML (`accounts/<id>.toml`, `state.toml`), like `config.toml`. The JSON files earlier versions wrote are converted the first time they are read, and removed; an earlier version will not see the converted files. The usage ledger stays one JSON line per request, which keeps each record one atomic append.
- The dashboard is the React UI the desktop app has, served by the proxy at `/slopmax/` and built into the binary (about 300 KB, gzip-compressed, on the system's font). It speaks the typed API and follows the event stream, so it updates the moment something changes instead of every few seconds. `slopmax dashboard` opens it; the old address, `/slopmax/dashboard`, leads there.
- The proxy runs on one thread, which carries a desktop's agents with room to spare, adds less to each request, and holds less memory. `SLOPMAX_WORKERS` spreads it over more threads (`auto` for one per CPU, which the Docker image sets) for a proxy shared by many clients.
- The proxy serves requests from the accounts it holds in memory, and no longer reads an account's file for each one. It learns of changes when told (`POST /slopmax/sync`, which the CLI now sends after each change to accounts or pins) and checks the files for any it was not told of every 30 seconds, instead of reading every account every 2 seconds.
- A usage record is written to the ledger as the request ends, in one write to the month file the proxy keeps open, instead of by a background writer.
- The ledger records how a streamed answer ended when it did not complete (`"end"`: the upstream broke it off, it stalled, the agent hung up, or the proxy stopped). A stream the upstream broke off, stalled, or cut by a stop counts as a failure; one the agent hung up on, as when you interrupt Claude Code, does not.
- A request body is checked for its framing instead of parsed whole, which costs a third as much on a long conversation. A key held to some models still has its body parsed in full.
- A Codex WebSocket is relayed by one task instead of four, reading only the type of each message unless it must edit one. When slopmax stops it closes each open socket with 1001 (going away), so Codex reconnects, and records the turn it cut short; a socket that carries nothing either way for 10 minutes is closed.
- Translating a long conversation for a model of another format runs beside the proxy's thread instead of on it, so the other streams it carries do not wait on it.
- Reset credits are now called limit resets, as claude.ai calls Claude's; on Claude, credits are money.
- The dashboard counts an account's limit resets as listed, and offers Redeem on any account that holds one, not just ChatGPT's.
- The source is a Cargo workspace: the `slopmax` CLI on top of `slopmax-core`, the engine it shares with the coming desktop app, and three small libraries beneath. Installing from source now names the package: `cargo install --locked --git https://github.com/KaBankz/slopmax slopmax`.
- Removing an account through the dashboard's API also drops its pin, as `slopmax remove` does.
- Without a running proxy, `slopmax status --refresh` shows a failed usage poll as the account's last error instead of a warning line above the table.
- The page the browser lands on after signing in says to return to slopmax, not to the terminal.

### Fixed

- Windows: a proxy `slopmax start` left running held the CLI's output open, so a script or agent that read it waited until the proxy stopped.
- Windows: `slopmax doctor` said Claude Code and Codex were not installed, looking on PATH for `claude` and `codex` rather than `claude.exe` or `codex.cmd`; the desktop app finds the CLI the same way.
- Windows: a second `slopmax serve` on the same home now names the process that serves it, as it does elsewhere.
- The desktop app redrew its whole window every second for its countdowns, which kept a CPU busy where the GPU is drawn in software. It now redraws when a countdown it shows would read differently: each second only while one shows seconds, otherwise each minute or hour.
- Several clients refreshing at once (the dashboard, the app, `slopmax status --refresh`) each polled every account; a refresh asked for while one runs now waits for it and shares what it found.
- An answer translated from another format and read whole could be recorded twice when it carried an error; it is recorded once, with the status the client got.
- A Codex stream that broke off while the proxy held back its start now reaches Codex as a broken stream instead of ending as if it had completed.
- The last usage records could be lost when the proxy stopped. Stopping now runs in order: open requests finish, background work in flight finishes, a token refresh in flight saves what it got, state is saved, and the ledger is flushed to disk.
- A refreshed token is saved before slopmax asks the provider who the account is, so a lookup that hangs or fails can no longer lose a token whose predecessor is already spent.
- A second `slopmax serve` on the same home refuses to start, naming the process that serves it, instead of racing the first for its files.
- An unreadable `state.json` no longer stops the proxy from starting: it is moved aside as `state.json.bad-<time>` and the proxy starts without it.
- Stopping the proxy no longer waits 10 seconds while a dashboard follows its events.
- The `7d` and `30d` usage ranges start at the first day's own midnight when they span a daylight saving change, instead of an hour off.
- A `Retry-After` days or years away no longer sidelines an account for good: a week is the longest wait taken, and one that is not a number or a date is ignored.
- Changing an account from the dashboard no longer holds up requests while a token refresh holds the account's lock, and reading usage no longer holds them up while the ledger is read.
- Two writes of the same file at once within one process no longer share a temporary file, and a replaced file's directory is synced so the replacement outlasts a crash.
- A log line is written whole, in one write, instead of in pieces that another thread's line could split.
- When several slopmax processes started at once on a fresh home, each could write its own `api_key`, leaving a proxy with a key no client had.
- A request no longer tries an account whose sign-in another process found revoked, before the proxy reloads its accounts.
- A browser sign-in that could neither receive the callback nor read a pasted address now fails at once instead of waiting 10 minutes.
- A demo (`mise run demo`) can no longer install the real login service; `SLOPMAX_NO_SERVICE` hides the service manager.
- In `slopmax init`, the answer to the question after a browser sign-in could be swallowed by input the sign-in kept waiting for.

## [0.3.0] - 2026-10-04

Agents and quota tools such as T3 Code see the pool as one account, and requests pass through the proxy much faster.

### Added

- Agents see the pool's usage instead of the serving account's. Codex's `x-codex-*` headers and `codex.rate_limits` socket events, and Claude's `anthropic-ratelimit-unified-*` headers, report each window's average use across the provider's working accounts and the soonest reset. `slopmax status` and the dashboard show the pool as a row of its own.
- The log notes when a session moves to another account.
- CLIProxyAPI's management calls for quota tools (`auth-files`, `api-call`, `reset-quota` under `/v0/management/`), so apps such as T3 Code can show every pooled account's usage and redeem reset credits. `api-call` answers only those tools' usage and reset-credit calls, and never relays a request with an account's token.
- `/slopmax/status` reports each provider's pool, and the dashboard and `slopmax status` draw their pool rows from it.
- `mise run bench` measures what the proxy adds to a request (latency, throughput, memory) against a local mock provider, and how fast slopmax starts.
- A `mimalloc` build feature for proxies that many clients share: more throughput under many concurrent streams, for a few times the memory. The Docker image uses it.

### Changed

- Large requests cost less: slopmax reads a request body only as far as the values it needs, and finds the ends of strings with SIMD search. The stream tap finds lines and keywords the same way and no longer copies most lines. A 300 KB Claude Code request now takes about 2 ms through the proxy instead of 3.5 ms, and throughput on large requests doubled.
- `slopmax status`, `run`, and the other commands that only talk to the local proxy start about 15 ms sooner (2 ms instead of 18): they no longer load the system's trusted certificates.

### Fixed

- Streamed answers reach the agent as they arrive. The proxy's own connections now set `TCP_NODELAY`; without it, small writes waited for the agent to acknowledge the previous one, which added about 40 ms to every response.
- Only reset credits for Codex's own windows (`codex_rate_limits`) are counted and redeemed. A credit of another kind could be spent on Codex's windows, which it does not reset.

## [0.2.0] - 2026-10-04

A rebuild on a lean stack, with providers and agents behind registries.

### Added

- `slopmax init`, a guided setup: imports, sign-ins, wiring Claude Code and Codex, and starting at login. A bare `slopmax` runs it when there are no accounts.
- `slopmax doctor`, which checks the setup end to end and names the fix for each finding.
- `slopmax service install|uninstall|status`: a systemd user unit or a launchd agent.
- Linked imports from CLIProxyAPI. slopmax adopts the tokens CLIProxyAPI rotates and never refreshes them itself, so both proxies can run during a switch-over. `slopmax own` hands refreshing to slopmax.
- Codex's WebSocket transport, relayed to ChatGPT on the session's account.
- Failover when a Codex stream opens with a refusal inside a 200 response.
- A usage ledger, and `slopmax usage` with API-equivalent cost.
- Notifications by webhook or command when accounts are limited, recover, or need signing in again.
- An admin API under `/slopmax/` and an embedded dashboard (`slopmax dashboard`).
- Client keys (`[[keys]]`, `slopmax key`), `slopmax logs`, and `slopmax completions`.
- Routing by model to API keys (Anthropic, OpenAI, xAI) and to OpenAI- or Anthropic-compatible endpoints, with aliases, fallbacks, selectors, and opt-in paid overflow.
- Translation between Messages, Responses, and Chat: Claude Code on GPT models through ChatGPT, Chat clients on ChatGPT, and Codex on Chat-only APIs, with Codex's remote compaction emulated. `/v1/models` lists what the accounts serve.
- Opt-in warming of idle ChatGPT windows (`warm_windows`).
- Upstream HTTP CONNECT and SOCKS5 proxies.
- CI, release builds (static Linux and macOS, x86_64 and aarch64), `install.sh`, and a Dockerfile.

### Changed

- Claude Code requests reach Anthropic as Claude Code sent them, apart from the account's token and the OAuth beta flag. 0.1.0's per-account rewriting of `metadata.user_id` and the billing-header checksum is gone.
- Claude accounts serve Claude Code only.
- Built on hyper and rustls, with in-house time, logging, command-line, and form code: 64 crates instead of about 150, and a binary under 6 MB instead of 7.0 MB.
- Session bindings survive their account being blocked, and restarts.

### Fixed

- A fast-mode refusal that needs usage credits no longer benches every account in turn.
- Token usage is counted for non-streaming responses.
- slopmax creates its directories private (0700).

## [0.1.0] - 2026-10-04

The first version.

- Pools Claude and ChatGPT subscriptions behind one local proxy for Claude Code and Codex. A session stays on its account until that account is spent, then moves on before the agent sees an error.
- New sessions go to the quota that resets soonest (`reset-first`), or by `fill-first` or `least-used`, within priority tiers. `slopmax use` prefers one account.
- Signs in with each provider's OAuth flow (browser or device code), or imports logins from Claude Code, Codex, and CLIProxyAPI.
- Tracks 5-hour and weekly windows from the usage APIs and from response headers, shown by `slopmax status`.
- Redeems ChatGPT reset credits on request, before they expire, and optionally when every account is spent.
- `slopmax run`, `env`, and `setup` (with `--undo`) connect Claude Code and Codex.
- Adapted Claude requests to the serving account (`metadata.user_id` and the billing-header checksum). 0.2.0 removed this.

[Unreleased]: https://github.com/KaBankz/slopmax/compare/v0.31.1...HEAD
[0.31.1]: https://github.com/KaBankz/slopmax/compare/v0.31.0...v0.31.1
[0.31.0]: https://github.com/KaBankz/slopmax/compare/v0.30.0...v0.31.0
[0.30.0]: https://github.com/KaBankz/slopmax/compare/v0.29.5...v0.30.0
[0.29.5]: https://github.com/KaBankz/slopmax/compare/v0.29.4...v0.29.5
[0.29.4]: https://github.com/KaBankz/slopmax/compare/v0.29.3...v0.29.4
[0.29.3]: https://github.com/KaBankz/slopmax/compare/v0.29.2...v0.29.3
[0.29.2]: https://github.com/KaBankz/slopmax/compare/v0.29.1...v0.29.2
[0.29.1]: https://github.com/KaBankz/slopmax/compare/v0.29.0...v0.29.1
[0.29.0]: https://github.com/KaBankz/slopmax/compare/v0.28.1...v0.29.0
[0.28.1]: https://github.com/KaBankz/slopmax/compare/v0.28.0...v0.28.1
[0.28.0]: https://github.com/KaBankz/slopmax/compare/v0.27.16...v0.28.0
[0.27.16]: https://github.com/KaBankz/slopmax/compare/v0.27.15...v0.27.16
[0.27.15]: https://github.com/KaBankz/slopmax/compare/v0.27.14...v0.27.15
[0.27.14]: https://github.com/KaBankz/slopmax/compare/v0.27.13...v0.27.14
[0.27.13]: https://github.com/KaBankz/slopmax/compare/v0.27.12...v0.27.13
[0.27.12]: https://github.com/KaBankz/slopmax/compare/v0.27.11...v0.27.12
[0.27.11]: https://github.com/KaBankz/slopmax/compare/v0.27.10...v0.27.11
[0.27.10]: https://github.com/KaBankz/slopmax/compare/v0.27.9...v0.27.10
[0.27.9]: https://github.com/KaBankz/slopmax/compare/v0.27.8...v0.27.9
[0.27.8]: https://github.com/KaBankz/slopmax/compare/v0.27.7...v0.27.8
[0.27.7]: https://github.com/KaBankz/slopmax/compare/v0.27.6...v0.27.7
[0.27.6]: https://github.com/KaBankz/slopmax/compare/v0.27.5...v0.27.6
[0.27.5]: https://github.com/KaBankz/slopmax/compare/v0.27.4...v0.27.5
[0.27.4]: https://github.com/KaBankz/slopmax/compare/v0.27.3...v0.27.4
[0.27.3]: https://github.com/KaBankz/slopmax/compare/v0.27.2...v0.27.3
[0.27.2]: https://github.com/KaBankz/slopmax/compare/v0.27.1...v0.27.2
[0.27.1]: https://github.com/KaBankz/slopmax/compare/v0.27.0...v0.27.1
[0.27.0]: https://github.com/KaBankz/slopmax/compare/v0.26.3...v0.27.0
[0.26.3]: https://github.com/KaBankz/slopmax/compare/v0.26.2...v0.26.3
[0.26.2]: https://github.com/KaBankz/slopmax/compare/v0.26.1...v0.26.2
[0.26.1]: https://github.com/KaBankz/slopmax/compare/v0.26.0...v0.26.1
[0.26.0]: https://github.com/KaBankz/slopmax/compare/v0.25.0...v0.26.0
[0.25.0]: https://github.com/KaBankz/slopmax/compare/v0.24.0...v0.25.0
[0.24.0]: https://github.com/KaBankz/slopmax/compare/v0.23.1...v0.24.0
[0.23.1]: https://github.com/KaBankz/slopmax/compare/v0.23.0...v0.23.1
[0.23.0]: https://github.com/KaBankz/slopmax/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/KaBankz/slopmax/compare/v0.21.1...v0.22.0
[0.21.1]: https://github.com/KaBankz/slopmax/compare/v0.21.0...v0.21.1
[0.21.0]: https://github.com/KaBankz/slopmax/compare/v0.20.3...v0.21.0
[0.20.3]: https://github.com/KaBankz/slopmax/compare/v0.20.2...v0.20.3
[0.20.2]: https://github.com/KaBankz/slopmax/compare/v0.20.1...v0.20.2
[0.20.1]: https://github.com/KaBankz/slopmax/compare/v0.20.0...v0.20.1
[0.20.0]: https://github.com/KaBankz/slopmax/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/KaBankz/slopmax/compare/v0.18.4...v0.19.0
[0.9.0]: https://github.com/KaBankz/slopmax/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/KaBankz/slopmax/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/KaBankz/slopmax/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/KaBankz/slopmax/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/KaBankz/slopmax/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/KaBankz/slopmax/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/KaBankz/slopmax/compare/v0.4.4...v0.5.0
[0.4.4]: https://github.com/KaBankz/slopmax/compare/v0.4.3...v0.4.4
[0.4.3]: https://github.com/KaBankz/slopmax/compare/v0.4.2...v0.4.3
[0.4.2]: https://github.com/KaBankz/slopmax/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/KaBankz/slopmax/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/KaBankz/slopmax/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/KaBankz/slopmax/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/KaBankz/slopmax/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/KaBankz/slopmax/releases/tag/v0.1.0
