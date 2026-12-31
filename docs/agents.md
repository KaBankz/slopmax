# Setting up slopmax: a guide for coding agents

You are reading this because someone asked you to set up slopmax, or to use it. Every step is a command you can run yourself, except signing in, which needs the person.

## What it is

slopmax is an open-source (MIT) command-line program. It runs a small proxy on the user's own machine, at `127.0.0.1:7567`, and points Claude Code, Codex or Grok Build at it. When one of the user's Claude, ChatGPT or Grok accounts reaches its limit, the next one answers. It also records every request, so it can say what was used and what is left.

- **Where data goes:** requests go from the machine to the provider's own API, as before. There is no slopmax server. Sign-ins are kept in `~/.slopmax`, readable by the user alone.
- **What it changes:** it adds the binary in `~/.local/bin`, `~/.slopmax`, a login service, and settings plus a skill in each connected agent's own directory. `slopmax agent disconnect <agent>` puts the agent's settings back, and `slopmax proxy uninstall` removes the service.
- **What to tell the user:** using several subscriptions together may conflict with a provider's terms. Anthropic allows Claude subscriptions in Claude Code only, and slopmax serves them to nothing else. Say so once. Which accounts to connect is the user's decision.

## Set it up

### 1. Install

On Linux and macOS:

```sh
curl -fsSL https://slopmax.sh/install | sh
export PATH="$HOME/.local/bin:$PATH"
```

The script checks the download's SHA-256 and needs no root ([source](https://github.com/KaBankz/slopmax/blob/master/install.sh)). For Windows, see [Installing](https://github.com/KaBankz/slopmax/blob/master/docs/install.md#windows).

### 2. Connect an account and the agent

Pick the line that fits. For Codex, write `codex` in place of both `claude-code` and `claude`.

**The user is already signed in to Claude Code on this machine.** This uses that login, so nobody has to sign in:

```sh
slopmax setup --yes --import claude-code --agents claude
```

**They are not signed in, or want to use another account:**

```sh
slopmax setup --yes --login claude --agents claude
```

It prints a link. Go on with [Signing in](#signing-in), then run `slopmax setup --yes --agents claude` to finish.

If you don't know which one fits, run `slopmax setup --yes`. It changes nothing when there is no account to use, and prints the command for the logins it finds.

### 3. Check it

```sh
slopmax doctor
```

It prints the command that fixes each problem it finds. Lines about agents the user didn't ask for can be ignored.

### 4. Tell the user

- Restart Claude Code (or Codex, or Grok Build), so it reads its new settings. The session you are in may need it too.
- `slopmax` shows their accounts and limits, and `slopmax dashboard` opens the same in a browser.
- One account works, but there is nothing to switch to until there is a second one. Offer to add it.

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
