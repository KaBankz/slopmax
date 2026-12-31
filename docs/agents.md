# Setting up slopmax: a guide for coding agents

You are reading this because someone asked you to set up slopmax, or to use it. Every step is a command you can run yourself, except signing in, which needs the person.

## What it is

slopmax is an open-source (MIT) command-line program. It runs a small proxy on the user's own machine, at `127.0.0.1:7567`, and points Claude Code, Codex or Grok Build at it. When one of the user's Claude, ChatGPT or Grok accounts reaches its limit, the next one answers. It also records every request, so it can say what was used and what is left.

- **Where data goes:** requests go from the machine to the provider's own API, as before. There is no slopmax server. Sign-ins are kept in `~/.slopmax`, readable by the user alone.
- **What it changes:** it adds the binary in `~/.local/bin`, `~/.slopmax`, a login service, and settings plus a skill in each connected agent's own directory. `slopmax agent disconnect <agent>` puts the agent's settings back, and `slopmax proxy uninstall` removes the service.
- **What to tell the user:** using several subscriptions together may conflict with a provider's terms. Anthropic allows Claude subscriptions in Claude Code only, and slopmax serves them to nothing else. Say so once, when you ask which accounts to use.

## Set it up

### 1. Install

On Linux and macOS:

```sh
curl -fsSL https://slopmax.sh/install | sh
export PATH="$HOME/.local/bin:$PATH"
```

The script checks the download's SHA-256 and needs no root ([source](https://github.com/KaBankz/slopmax/blob/master/install.sh)). For Windows, see [Installing](https://github.com/KaBankz/slopmax/blob/master/docs/install.md#windows).

### 2. Ask which accounts to use

This is the user's choice, so ask before you connect anything. Skip the question only if they already told you which accounts they want.

First see what is here:

```sh
slopmax setup --yes
```

With no account connected yet, it changes nothing. It names the agents that are already signed in on this machine, and the command that uses their logins. Then ask one short question and end your turn, for example:

> Which accounts should slopmax use? Claude Code and Codex are signed in here, so I can use those two as they are. You can also add other Claude, ChatGPT or Grok accounts, as many as you like: I'll give you a link to sign in to each. Pooling several subscriptions may conflict with a provider's terms, so which to add is up to you.

Name only the logins it found.

### 3. Connect them

**Logins already on this machine.** Nobody has to sign in. Leave out what the user didn't choose:

```sh
slopmax setup --yes --import claude-code,codex
```

**Every other account** takes a sign-in by the user, one account at a time. Follow [Signing in](#signing-in) for each, then run this once to finish:

```sh
slopmax setup --yes
```

Setup points each agent installed here at slopmax, if one of the accounts can serve it, and starts the proxy at login. `--agents claude` limits it to the agents you name.

### 4. Check it

```sh
slopmax doctor
```

It prints the command that fixes each problem it finds. Lines about agents the user didn't ask for can be ignored.

### 5. Tell the user

- Which accounts and agents are connected.
- To restart those agents, so they read their new settings. The session you are in may need it too.
- `slopmax` shows their accounts and limits, and `slopmax dashboard` opens the same in a browser.
- With one account there is nothing to switch to yet. Offer to add another.

## Signing in

Only the person can do this part. Run this for `claude`, `codex` or `grok`:

```sh
slopmax login claude
```

It prints a link and returns at once, and the proxy keeps the sign-in open for 30 minutes. Then:

1. Put the link in your reply, with every character: cut short or with "..." in it, it won't work. The person can't see the output of your commands, so "the link above" means nothing to them.
2. End your turn and wait for them.
3. Finish with the command it printed:
   - `slopmax login claude --code 'CODE'` when the page showed them a code.
   - `slopmax login claude --wait` when the browser on this machine finishes by itself, or when they entered a code that you gave them.

Run `slopmax login claude` again to see the same link. To add another account, do the same once more: the person signs in to that account in the browser. If the browser is still signed in to the first one, a private window helps.

## Answering questions about usage

```sh
slopmax usage today                                  # tokens and cost today
slopmax usage yesterday --by model
slopmax usage --since 2026-12-14 --until 2026-12-20 --by account,model
slopmax usage 30d --by day,model --json              # flat rows, for a chart or a report
slopmax usage 30d                                    # ends with each plan's worth beside its fee
slopmax usage all                                    # adds averages, the biggest day, and the year's estimate
slopmax status                                       # limits, and when they reset
slopmax requests today --json --limit 100            # single requests
```

- `tokens` counts input, output, and cache reads and writes. Cache reads are usually most of it, so say how much.
- `cost` is an estimate at API list prices, not what the user's subscription charges.
- `--by` takes any of `day`, `hour`, `model`, `account`, `agent`, `provider` and `machine`. `--account`, `--model` and `--agent` filter.

An agent connected to slopmax also gets this as a skill, so it can answer "how many tokens did I use today?" in any later session. `agent_skill = false` in `~/.slopmax/config.toml` leaves the skill out.

## More

Every command explains itself with `--help`, and reports take `--json`. A command that fails exits with 1 and says what to run instead.

- [Setup and agents](https://github.com/KaBankz/slopmax/blob/master/docs/setup.md)
- [Every command](https://github.com/KaBankz/slopmax/blob/master/docs/cli/README.md)
- [Accounts](https://github.com/KaBankz/slopmax/blob/master/docs/accounts.md)
- [Usage and the API](https://github.com/KaBankz/slopmax/blob/master/docs/monitoring.md)
- [How it works](https://github.com/KaBankz/slopmax/blob/master/docs/how-it-works.md)
