# Status, usage, and the dashboard

## Status

```
CLAUDE                PLAN       5H                      WEEK                    STATUS
 1 work@example.com   ultra      —                       █████░░░░░  49% 1d23h   ● active · 2 sessions · 41 req · 1.2M tok
   └ 7d Fable                                            ██████░░░░  58% 1d23h
 2 home@example.com   max        ██████████ 100% 1h02m   ███████░░░  71% 4d2h    limited · back in 1h02m
 3 team@example.com   team       ░░░░░░░░░░   0%         ░░░░░░░░░░   0%         ready · priority -1
   pool               3 accts    ███░░░░░░░  33% 1h02m   ████░░░░░░  40% 1d23h   what the agents see

CODEX                 PLAN       5H                      WEEK                    STATUS
 4 me@example.com     pro        —                       ███░░░░░░░  29% 5d17h   ● active · 1 session · 3 limit resets · 9 req · 310.4k tok

XAI                   BILLING    MODELS                                          STATUS
 5 xAI API key …x9Qe  per token  grok-*                                          ready

strategy reset-first · proxy running
```

`slopmax status` (or `slopmax`, piped) shows how much of each window is used and when it resets. The pool row is the provider's accounts read as one, which is what the agents are shown (see [One account](how-it-works.md#one-account)). Limits scoped to one model, such as a weekly cap on a Claude model, are listed under their account. `--watch` keeps the display updated, `--refresh` polls the providers first, and `--json` prints the report for scripts.

The CLI, terminal UI, and dashboard show [usage credits](how-it-works.md#usage-credits) beside the account's condition. “Using paid credits” on the Claude overview means the next route has exhausted its included window and can use paid credits. “Paid credits on standby” means another account is next. These labels describe routing. The provider records the actual charges.

On **Overview**, **Usage credits** appears alongside each provider’s included limits. The meter compares the prepaid balance with the original amount of the current grants. When only the balance is available, Slopmax shows the amount in the provider’s units. Claude and Grok can report currency amounts. Codex reports credits and can hide the balance. Slopmax keeps wallets separate because two accounts can share funds. A $0 spending cap prevents extra spending even when a wallet has funds.

On each provider’s account page, **This month** shows spending against the monthly cap when both readings are available. **Prepaid used** measures consumption of Claude’s current non-promotional grants when the provider supplies a matching breakdown. These figures can overlap and include activity outside Slopmax. The **Usage** date range applies to recorded requests. It has no effect on current balances or the provider’s billing period. The request ledger has no per-request charge or invoice data.

In the JSON report, `usageCredits.available` tells you whether the account can spend credits. Claude's `enabled` setting can stay on even at a zero cap. When available, `balance` is the prepaid amount left and `granted` is the original total of the grants behind it. Their difference includes promotional usage. `nonPromoUsed` excludes promotional grants and is omitted when a split cannot be verified. Claude's `used` and `limit` are monthly spend and the monthly cap. T3 Code uses this pair for its **Monthly spend** bar, so 99% left means 99% of the monthly cap remains. Currency amounts are in major units, such as dollars. Codex reports credits. Its optional `approxLocalMessages` and `approxCloudMessages` ranges estimate how many messages the same balance could fund in either mode. Limit resets are listed separately.

## Usage and cost

Every request that reached an account, answered or failed, is recorded in `~/.slopmax/usage/`, one JSON line each in monthly files: the account, model, status, tokens, latency, and time to first token.

```
$ slopmax usage 7d --by model
MODEL               REQ    TOKENS     INPUT    OUTPUT  CACHE READ  CACHE WRITE   API COST
claude-opus-5-5     412    105.8M    310.2k    188.0k      102.4M         2.9M     $39.98
qwen3-coder          96     12.1M     88.1k     41.7k       12.0M            0          —
total               508    117.9M    398.3k    229.7k      114.4M         2.9M    $39.98+
```

`TOKENS` adds up the four columns after it. `API cost` is what the same tokens would cost on the pay-as-you-go API, at Anthropic's, OpenAI's and xAI's list prices and any you set under `[prices]` in the config; it isn't what a subscription charges. Requests to models without a price are counted apart and marked `+`.

- **Which days:** `today`, `yesterday`, `7d`, `30d`, `90d`, or `all`, or `--since 2026-12-14 --until 2026-12-20`, both days included. Days are the proxy's own.
- **Grouped by** any of `day`, `hour`, `model`, `account`, `agent`, `provider`, and `machine`. Several give a row for each combination: `--by day,model`.
- **Only some:** `--account`, `--model opus` (any model with that in its name), and `--agent codex`.

For a chart or a report, `--json` prints one flat object per row, with the same fields in `total`:

```
$ slopmax usage --since 2026-12-14 --until 2026-12-20 --by day,model --json
{
  "since": "2026-12-14T00:00:00Z",
  "until": "2026-12-21T00:00:00Z",
  "by": ["day", "model"],
  "rows": [
    { "day": "2026-12-14", "model": "claude-opus-5-5", "requests": 18, "failed": 0, "tokens": 3206032,
      "input": 34163, "output": 80489, "cacheRead": 2917829, "cacheWrite": 173551, "cost": 3.197831, "unpriced": 0 },
    …
```

`30d`, `90d` and `all`, without a filter, also show what each subscription gave at API prices beside its fee, as `plans` in the JSON. `90d` and `all` add your daily average, biggest day and streaks, and `all` an estimate for the year, as `overall`. They are the dashboard's numbers.

An agent connected to slopmax knows these commands, so you can also [just ask it](setup.md#connecting-agents). `slopmax requests` lists the requests themselves, newest first (`--failed`, `--account`, `--model`, `-n`).

On a [hub](hub.md), `--by machine` shows which of your machines sent what. A machine is named by its client key, or by its name on your tailnet. The hub's own agents show as `this machine`, or as `hub` when another machine asks.

### Reading the Usage dashboard

In the TUI, press `2` for Usage and `r` to change the range. Press `m` to switch between tokens and API value. The chart highlights the busiest hour or day for that metric. Click a column or use `[` and `]` to inspect another one. In the web dashboard, open **Analytics → Usage** and select a metric above the chart.

The two shares beside each model show how much of your token volume and estimated API value it accounts for. Both use the entire range. Processed tokens include fresh input, cache reads, cache writes and output. The rate per million blends those categories. A `+` marks a partial estimate. Value shares use known prices, and a dash marks unavailable rates.

The cache read discount compares cached reads with fresh input at the same model and prompt tier. It excludes the extra cost of cache writes. API value already uses the discounted read price.

**90 days** and **All time** add the long view. They show what a day, a week, a month and a year come to, on average and at the pace of the last 30 whole days, with your records and streaks. They also add up what your subscriptions gave at API prices against what the plans have cost since each account joined. **All time** covers every request in the ledger, by day at first, then by week and by month as it grows. It also estimates the next 12 months and where the calendar year will end. These are estimates from your recent pace, never a bill. Long ranges mark a multiple with a `+` when some answers had no price, as the real one can only be higher. **Requests** still lists up to 30 days.

Select **30 days** to compare each current subscription’s API value with its monthly fee. A ratio of **2.00×** means the same usage at API prices would cost twice the current fee. This benchmark includes idle accounts and only counts usage Slopmax observed on current subscriptions. It excludes direct API keys, paid extras, removed accounts and historical fee changes. Use `[plan_prices]` to set the fees you pay. Missing prices or a zero denominator leave the ratio unavailable.

### Left on the table

A subscription's weekly quota that goes unused is lost at the reset, and with it that part of the fee. slopmax notes each window that resets with how much of it was used (in the usage ledger), and values the unused part of each week at the plan's monthly price: Claude Pro $20, Max $100, Ultra $200, Team $30; ChatGPT Plus $20, Pro $200 (ChatGPT reports every Pro tier as `pro`), Team and Business $30; SuperGrok Lite $10, SuperGrok $30, Plus $100, Heavy $300. Set what you really pay under `[plan_prices]`.

```
Left on the table: $39.74, 20% unused on average, across 16 weekly windows
  work@example.com               $24.23  26% unused over 4
  me@example.com                  $9.05  49% unused over 4
```

`slopmax usage` and the dashboard show it; the `reset-first` strategy and the `quota-unused` notification are there to keep it small.

## Terminal UI

`slopmax` at a terminal (or `slopmax tui`) opens the dashboard's pages in the terminal: the overview, each provider's pool with its forecast and every account's windows, usage and performance from a day to all time, the requests as they are answered, and the agents, keys, diagnostics and settings. It keeps itself up to date from the proxy's event stream, like the dashboard, and works against this machine's proxy (starting it if needed) or the hub this machine uses.

**Overview** groups accounts by provider. The meters show how much of each limit the provider’s accounts have left together. The first reset frees capacity only on accounts due then. Below the meters, each account has its own row showing the plan, status and remaining allowances. A dash means there is no current reading for that account and limit. Select a row to open the account and its forecast.

Only accounts with that limit contribute. For example, if one account has a weekly limit only, the five-hour row reflects the other accounts. When Slopmax knows the relative sizes of every plan, a plan with twice the allowance counts twice as much. Otherwise each account counts equally. Accounts that are off or need sign-in are excluded. A limited account can still count toward the total, so check the ready count before starting work.

Select an account with ↑ or ↓, press Enter for its windows and forecast, and Esc to return to the same row. The highlighted row is your selection. **→ Next session** marks where new work will go. Moving the selection does not change routing. Alerts appear above the accounts. Press `!` to return to the first one. Overview always shows the hourly chart and latest requests below today’s totals. Click a recent request to inspect it in place. Page shortcuts 1–6 stay the same as you add providers. Click a footer shortcut to run it or drag the scrollbar to move through a long page.

**Forecast** plots the quota left across the provider’s accounts. The line to the right of **Now** projects recent usage through scheduled resets. A rise of 10 points means the reset returns 10% of the combined allowance. Each chart has its own time scale. The activity table and last-day chart below the forecast follow the selected account.

**Last 30 days** covers all requests Slopmax recorded for the provider. Each model’s share uses that provider’s token total. An active day is a day with recorded tokens. API value estimates what those tokens would cost at API prices. Only provider billing records can confirm an actual charge.

In **Requests**, press Enter to inspect a request. Scroll the details with the mouse wheel. Click **esc close** or anywhere outside the dialog to return to the same row. Cache share divides cache reads by total input, including fresh input and cache writes. Output speed uses the time from the first response byte to the last. It appears for completed responses with at least 64 output tokens and a measurable interval. The usage ledger stores request metadata and token counts without prompt or response bodies.

The TUI uses your terminal’s foreground, background and ANSI palette. In Overview and Usage, neutral arrows show whether activity rose (▲) or fell (▼) compared with the previous period. Green indicates ready accounts, amber marks temporary limits or holds, and red flags failures. True-color terminals that report their colors also get subtle shading for groups and selection. Set `NO_COLOR=1` to rely on labels and text weight alone.

**Observed** counts the answers and tokens the proxy saw in the current window. Its dollar value uses API prices. Slopmax retains eight days of detailed observations, so a monthly window can show only part of its activity. In Performance, answers saved by failover are part of successful traffic. Failures that reached no account are counted separately within failures.

Move between pages with Tab, the arrow keys, the number keys or the mouse. Press `?` for shortcuts. On a provider’s page, Space turns the selected account on or off, `p` prefers it for new sessions, `c` checks it and `R` redeems a limit reset.

**Connections** (`5`) lists provider accounts, agents, client keys and access from other machines. Each account shows its sign-in method and current availability separately. A signed-in account can still be limited. Use ↑ and ↓ to select an account, Enter to see its quota and Esc to return.

The agent count includes agents configured to use this proxy. Running an agent once with `slopmax run` leaves its configuration unchanged. Press `c` to connect the selected agent or `a` to create a key. Pressing `x` asks you to confirm disconnecting the selected agent or revoking the selected key.

**Settings** (`6`) includes the full diagnostics report beneath the proxy settings. Press `d` to jump to the report, `F5` to check again and `g` to return to the top.

Each [notice](#notifications) the proxy tells shows as a toast. While the terminal doesn't have focus, the terminal also posts the kinds in `events` as desktop notifications. It speaks the protocol your terminal knows: OSC 99 in kitty, OSC 777 in Rex, Ghostty, WezTerm, foot, rxvt-unicode and GNOME Terminal and other VTE terminals, and OSC 9 in iTerm2 and terminals it doesn't recognize, which ignore it if they don't take it. The terminal is told by the variables it sets and, where those don't reach (over SSH), by the name it gives when asked (XTVERSION). `SLOPMAX_TUI_NOTIFY` names the protocol (`osc9`, `osc777`, `osc99`, or `bell` for the terminal bell) or turns the notifications `off`.

In a terminal that keeps program status (the Program Status Protocol, OSC 7501, which Rex made), it also keeps a status for each provider held up: an error while all its accounts are limited and a sign-in while one needs signing in, so the tab and the Dock show it until it is fixed, and a provider serving again stays marked done until you have seen it. A confirmation left open when you switch away also gets a status. It contains no account details and clears on return. The terminal notifies of these statuses by itself, so they are posted only once. It is asked whether it speaks the protocol, so this works over SSH too.

Around the screen:

- The window title names slopmax and what holds it up (`slopmax · Claude limited`), and the shell's title comes back on quitting.
- In Ghostty 1.2 and later, iTerm2 3.6.6 and later, kitty 0.47 and later, Windows Terminal and ConEmu, the progress indicator (OSC 9;4) turns red while a provider's requests fail and shows paused while an account waits to be signed in.
- The pointer turns into a hand over what can be clicked (OSC 22).
- Where the terminal shows images with the kitty graphics protocol (Rex, Ghostty and kitty), the sidebar shows slopmax's mark.

Rex can bring the terminal UI back after it restarts (the Program Resume Protocol, OSC 7577): slopmax tells it how, and Rex resumes it once a trust rule names it, in `~/.config/rex/init.lua`:

```lua
rex.set("resume.trust.slopmax", { command = { "slopmax", "tui" } })
```

Quitting with `q` takes it back. slopmax doesn't report itself under tmux, or with `SLOPMAX_HOME` set, which the resumed terminal UI wouldn't have.

In tmux, `set -g allow-passthrough on` lets notifications, status, the progress indicator and copied text out to the terminal, and `set -g focus-events on` keeps notifications from being posted while you are looking at slopmax.

## Dashboard

`slopmax dashboard` opens a page that shows every account's windows and reset countdowns, usage and cost by day, model, account, or machine, and a live feed of answered requests. It can enable, disable, pin, reprioritize, and redeem. The page is built into the binary and loads nothing from elsewhere. It takes the slopmax key from its address's `#fragment`, which browsers never send to a server.

When slopmax is [published to your tailnet](hub.md#over-tailscale), open `https://<hub>.<tailnet>.ts.net:7567/slopmax/` on any of your machines, your phone included, without a key. It is read-only unless the machine is an admin. Otherwise, on a remote machine, forward the port first (`ssh -L 7567:127.0.0.1:7567 host`).

## API

The dashboard's data is available as JSON under `/slopmax/api`, with the slopmax key as a bearer token. From your tailnet, a machine's identity works instead, with any token, such as `Bearer tailnet`: users may read status, events, history, usage, and the tailnet's view, and admins may do everything. It is slopmax's one API: the CLI and the dashboard both use it, and `contract/fixtures/` holds sample answers from most endpoints.

| Endpoint                                       | Gives                                                                                                                                  |
| ---------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| `GET status`, `POST refresh`                   | every account's condition, windows, usage credits, limit resets and notes, and each provider's pool (the usage the agents see)                        |
| `GET events`                                   | server-sent events: the report whenever it changes, each request as it is answered, notices, and sign-in progress                      |
| `GET history?range=today\|7d\|30d\|90d\|all`             | tokens, cost, failovers, caching, and speed over time, by account, model, and agent                                                    |
| `GET usage?range=…&by=…`                       | totals by day, model, account, or machine                                                                                              |
| `GET usage/table?…`                            | what `slopmax usage --json` prints, by the same names: `range`, or `since` and `until`; `by=day,model`; `account` (an id), `model`, `agent` |
| `GET`, `PATCH settings`                        | the settings; `PATCH` takes the live ones as JSON, such as `{"strategy": "round-robin"}`, writes config.toml, and applies them at once |
| `PATCH`, `DELETE accounts/<id>`                | change an account's label, priority, order or whether it is on, or remove it                                                           |
| `POST accounts/<id>/pin`, `DELETE pins`        | prefer an account for new sessions, or let slopmax choose again                                                                        |
| `POST accounts/<id>/redeem`, `…/own`           | redeem a limit reset; have slopmax refresh an imported login itself                                                                    |
| `GET logins`                                   | the sign-ins under way, what each needs from the person, and how the last ones ended                                                   |
| `POST accounts`, `POST imports`, `POST logins` | add an API key or a compatible endpoint, import logins, or sign in to a subscription                                                   |
| `GET`, `POST keys`, `DELETE keys/<name>`       | client keys for other machines, as `slopmax key` makes them (shown once)                                                               |
| `GET agents`, `POST agents/<id>/connect`       | how Claude Code, Codex, and Grok Build are wired, and wiring them                                                                      |
| `GET doctor`                                   | the findings `slopmax doctor` prints                                                                                                   |
| `GET`, `PATCH tailnet`                         | where slopmax is published on your tailnet, who may use it, and what is wrong; `PATCH` changes `users` and `admins`                    |

`/healthz`, outside the API, needs no key. It answers `service`, `version`, and the proxy's `pid`, which it leaves out over the tailnet. Asked with a token, it adds `owner`, whether that is the owner key, and `access`: `none`, `use`, `view`, or `admin`, with the `login` and `machine` the hub knows the caller by. `via` is `tailnet` for a request that came over the tailnet.

### Tools built for CLIProxyAPI

Apps that show a CLIProxyAPI hub's quotas can show slopmax's. In T3 Code, add a CLIProxyAPI hub to the provider settings, with slopmax's `api_key` as the management key and, as the hub URL, the address your agents use (`http://127.0.0.1:7567` unless you changed `listen`; `localhost` won't match it). T3 then lists every pooled account's windows and ChatGPT's limit resets, and can redeem them. On another of your machines, with slopmax [published to your tailnet](hub.md#over-tailscale), use the hub's tailnet address (`https://<hub>.<tailnet>.ts.net:7567`): any management key will do, as your tailnet login reads the usage as it opens the dashboard. Redeeming a limit reset there and clearing an account's blocks (`reset-quota`) still take slopmax's `api_key` or an [admin](hub.md#over-tailscale) machine. When every account is spent, T3 shows when the first frees up: slopmax's limit error says `(reset after 2h 5m 12s)`, and T3 asks the hub at the agent's address when the error doesn't.

slopmax answers the three management calls these tools make: `auth-files`, `api-call`, and `reset-quota`. Its `api-call` answers only the usage and limit reset calls those tools send and refuses every other request, so the key never puts an account's token in a client's hands:

- `auth-files` names each Claude account's organization as its workspace, as it names each ChatGPT account's, so two logins of one email (a personal and a team organization) stay two accounts in T3's pool. T3 takes each window's plain average over the accounts, where slopmax weights Claude plans by size when it knows every one, so a pool of Pro and Max accounts reads a little differently in each.
- Usage comes from the readings slopmax already keeps, without calling the providers.
- Limit resets are listed by the provider, and each list is reused for five minutes. A redemption goes through the same path as `slopmax account redeem`, with the client's request id, so a retry from any machine is answered as the first was.
- `api-call` answers each provider's own reset calls in its own shape, so a client written for the provider works unchanged: ChatGPT's `rate-limit-reset-credits` and `…/consume`; Claude's grants in its usage asked with `?cedar_ember=1`, `reset_rate_limits` under the account's organization, and `/api/oauth/profile` for that organization; Grok's coupons through grok.com's `GetRemainingResets` and `RedeemReset`, in gRPC-Web. A JSON string can't carry binary gRPC-Web whole, so send those as `application/grpc-web-text` (base64), and slopmax answers in kind. T3 Code reads ChatGPT's today; it reads Claude's only from a Claude Code sign-in on its own machine, and Grok's not at all.
- `reset-quota` lifts slopmax's blocks on the account and reads its usage again.

## Notifications

slopmax tells you when something needs your attention, or is about to. Every notice shows in the terminal UI and the dashboard. The kinds in `events` are also posted as desktop notifications there, and sent to a webhook or a command if one is set.

| Kind | Sent when | By default |
|---|---|---|
| `exhausted` | every account of a provider is limited or signed out, so its requests fail | yes |
| `recovered` | that provider's requests are served again | yes |
| `signed-out` | an account needs `slopmax login` again | yes |
| `pool-usage` | a provider's pooled window reaches a share in `pool_usage` (75% and 90%) | yes |
| `running-low` | an account's window reaches a share in `account_usage` (90%): it is about to run dry | yes |
| `switched` | sessions move to another account because theirs couldn't serve them, with why | yes |
| `reset-expiring` | a limit reset lapses within the day, and slopmax won't redeem it by itself (`redeem_expiring_credits` is off) | yes |
| `quota-unused` | a week resets within the day with a quarter or more of it unused, and what that is worth | yes |
| `update` | a newer slopmax is out, once each version | yes |
| `limited`, `available` | each account hits a limit or comes back | no |

Each share is told once as a window climbs past it. A window has to fall well below a share (5 points) before crossing it again counts, so a reading that wavers around 90% isn't told twice. A provider with one working account is told about through its pool alone. Sessions moved in the same half minute are told together: "2 Claude sessions moved from work@example.com to home@example.com: work@example.com hit a usage limit and is back in 1h02m (14:00)."

```toml
[notify]
webhook = "https://hooks.slack.com/services/…"            # JSON with "text" and "content" for Slack and Discord
command = 'notify-send "$SLOPMAX_TITLE" "$SLOPMAX_MESSAGE"'
events = ["exhausted", "recovered", "signed-out", "pool-usage", "switched"]  # leave out for the defaults
pool_usage = [50, 75, 90]   # [] turns pool-usage off
account_usage = [80, 95]
```

A webhook gets the notice as JSON: `event`, `title`, `message`, `at`, and as they apply `provider`, `account`, `until`, `span`, `used`, `from`, `sessions` and `worth`. A command gets the same in `SLOPMAX_EVENT`, `SLOPMAX_TITLE`, `SLOPMAX_MESSAGE`, `SLOPMAX_PROVIDER`, `SLOPMAX_ACCOUNT`, `SLOPMAX_UNTIL`, `SLOPMAX_SPAN`, `SLOPMAX_USED`, `SLOPMAX_FROM` and `SLOPMAX_SESSIONS`.

`slopmax notify` lists every kind, marks the ones sent, and shows the shares; `slopmax notify test` sends a test: to the terminal UI and the dashboard, which show it and post it on the desktop while you look elsewhere, and to the webhook or command if one is set. `slopmax status` and the dashboard list the current nudges.
