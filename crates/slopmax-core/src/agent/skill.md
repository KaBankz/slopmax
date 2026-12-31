---
name: slopmax-ai-usage-cost-and-accounts
description: Answers questions about this machine's AI usage and accounts with the `slopmax` command. Use it when the user asks how many tokens they used or spent, what their Claude, Codex, Grok or other AI use cost (today, yesterday, this week, any dates, by model, account or agent), whether their AI subscriptions are worth what they pay, their average or biggest day, how much quota is left or when a limit resets, or wants a report or chart of any of that. Also use it to add, remove or switch Claude, ChatGPT and Grok accounts, and when requests through slopmax fail.
metadata:
  managed-by: slopmax
---

# slopmax

slopmax is a local proxy that pools the user's own Claude, ChatGPT and Grok accounts. The coding agents on this machine send their requests through it, and it records each one. Its numbers cover every agent and session here, so use them rather than one agent's own logs, which hold only a part.

If `slopmax` isn't found, try `~/.local/bin/slopmax` or `~/.slopmax/bin/slopmax`.

## Tokens and cost

```sh
slopmax usage today                    # the TOKENS column of the last row is the day's total
slopmax usage yesterday --by model
slopmax usage 30d --by day,model --json
slopmax usage --since 2026-12-14 --until 2026-12-20 --by account,model
```

- Periods: `today`, `yesterday`, `7d` (the default), `30d`, `90d`, `all`, or `--since DAY --until DAY`, both days included. "This month" is `--since` its first day.
- `--by` takes any of `day`, `hour`, `model`, `account`, `agent`, `provider`, `machine`, joined with commas. `--account`, `--model` and `--agent` filter.
- `--json` gives `rows`, one flat object each (`day`, `model`, `requests`, `failed`, `tokens`, `input`, `output`, `cacheRead`, `cacheWrite`, `cost`, `unpriced`), and `total` with the same numbers. Nothing needs adding up: ask for the grouping you want.
- `tokens` includes cache reads, usually most of it. Give the total, and say how much of it was cache reads.
- `cost` is an estimate at API list prices. A subscription doesn't charge it, so call it "worth about $X at API prices", not money spent.
- Is a subscription worth it, averages, records: `slopmax usage 30d` ends with what each plan gave at API prices beside its fee (`plans` in `--json`: `totals.cost`, `monthlyFee`). `slopmax usage all` adds the daily average, the biggest day, streaks and an estimate for the year (`overall`).
- Single requests: `slopmax requests today --json --limit 100` (also `--failed`, `--model`, `--account`).

## Quota and limits

`slopmax status` shows each account's limits, how much of each is used, and when it resets; `--json` for scripts, `--refresh` to ask the providers first.

## Accounts

Signing in needs the person whose account it is. Everything else you can do yourself.

```sh
slopmax login claude                   # or codex, grok: prints a link for the person, then returns
slopmax login claude --code 'CODE'     # finishes it, when the page gave them a code
slopmax login claude --wait            # finishes it, when there is no code to bring back
```

Follow what the first command prints. The person can't see that output, so put the link in your reply with every character; cut short, it won't work. Then end your turn and wait for their answer.

`slopmax account` lists the accounts. `slopmax account --help` covers removing, naming, ordering and turning them off.

## When something is wrong

`slopmax doctor` checks the setup and prints the command that fixes each problem. `slopmax <command> --help` explains any command.
