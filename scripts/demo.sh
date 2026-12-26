#!/usr/bin/env bash
# A throwaway slopmax for working on the dashboard: the
# bench rig's mock provider and proxy, four fake accounts with varied usage
# (one limited), and every config directory an agent could touch (Claude
# Code's, Codex's, Grok's) pointed into the demo, and the login service turned off,
# so nothing reaches a real account, a real setting, or launchd/systemd.
#
#   scripts/demo.sh            # prints what to export, runs until Ctrl-C
#
# Then, in another shell, export those and run the CLI, or open the dashboard
# with `slopmax dashboard`.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
demo=$(mktemp -d)
upstream=127.0.0.1:${UPSTREAM_PORT:-9200}
listen=127.0.0.1:${DEMO_PORT:-9201}
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$demo"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

cargo build --quiet --locked --manifest-path "$root/Cargo.toml" -p slopmax --example bench
bench=$root/target/debug/examples/bench

# The proxy inspects agent configs itself, before a client ever connects.
mkdir -p "$demo"/{home,user,claude,codex,grok,config}
run_bench() {
  HOME="$demo/user" XDG_CONFIG_HOME="$demo/config" SLOPMAX_NO_SERVICE=1 \
    CLAUDE_CONFIG_DIR="$demo/claude" CODEX_HOME="$demo/codex" GROK_HOME="$demo/grok" \
    exec "$bench" "$@"
}
cat >"$demo"/home/config.toml <<EOF
api_key = "bench"
listen = "$listen"
poll_mins = 0
refresh_tokens = false
# So the reset lapsing within the day is left to you, as a nudge says.
redeem_expiring_credits = false
EOF
up() { until curl -fs -o /dev/null "http://$listen/healthz"; do sleep 0.1; done; }
# A proxy left on the demo's port (say, one left from an earlier
# demo) would answer for this one.
for addr in "$upstream" "$listen"; do
  if curl -fs -o /dev/null "http://$addr/healthz"; then
    echo "something already listens on $addr; stop it, or set UPSTREAM_PORT and DEMO_PORT" >&2
    exit 1
  fi
done

run_bench upstream "$upstream" 2>/dev/null &
pids+=($!)
# A first run creates the accounts; then their saved state gets usage.
run_bench proxy "$listen" "http://$upstream" "$demo"/home 2>/dev/null &
first=$!
up
kill "$first"
wait "$first" 2>/dev/null || true
python3 - "$demo"/home <<'EOF'
import json, os, sys, time

home = sys.argv[1]
ids = sorted(f[:-5] for f in os.listdir(f"{home}/accounts") if f.endswith(".toml"))
now = time.time()
at = lambda secs: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + secs))


def windows(five, five_in, week, week_in):
    return [{"span": "5h", "used": five, "resets_at": at(five_in)},
            {"span": "7d", "used": week, "resets_at": at(week_in)}]


# A weekly limit on one model, as Claude reports for Fable.
def fable(used, resets_in):
    return [{"span": "7d", "model": "Fable", "used": used, "resets_at": at(resets_in)}]


looks = {
    "claude": [windows(82, 7_500, 47, 259_200) + fable(64, 259_200),
               windows(12, 14_400, 30, 432_000) + fable(18, 432_000)],
    # The second ChatGPT account's week resets within the day, mostly
    # unused: worth a nudge.
    "codex": [windows(100, 4_800, 64, 172_800), windows(35, 10_800, 21, 72_000)],
}
served = {"requests": 120, "input_tokens": 900_000, "output_tokens": 80_000,
          "cache_read_tokens": 4_000_000, "cache_write_tokens": 200_000}
# When each account last answered, in seconds ago: the limited one before
# its limit, the others lately.
used = {"claude": [180, 2_460], "codex": [7_500, 720]}
# As if Claude Code had come through already: Claude lists its limit
# resets to Claude Code alone.
state = {"accounts": {}, "agents": {"claude": "claude-cli/2.1.291 (external, cli)"}}
for provider, shapes in looks.items():
    accounts = [i for i in ids if i.startswith(provider)]
    for account, shape, ago in zip(accounts, shapes, used[provider]):
        entry = {"limits": {"windows": shape, "observed_at": at(0)}, "usage": served,
                 "last_used": at(-ago)}
        if shape[0]["used"] >= 100:
            entry["blocked_until"] = shape[0]["resets_at"]
        if provider == "codex":
            entry["limits"]["reset_credits"] = 2
        state["accounts"][account] = entry
# Four weeks of windows that reset, with how much of each was used: what
# was left on the table.
# Each account's plan, as the bench rig gave it.
plan_of = {}
for i in ids:
    with open(f"{home}/accounts/{i}.toml") as account:
        plan_of[i] = next((json.loads(line.split("=", 1)[1]) for line in account
                           if line.startswith("plan = ")), None)
weekly = {"claude": [[62, 88, 100, 45], [97, 100, 93, 100]],
          "codex": [[100, 100, 96, 100], [38, 55, 71, 40]]}
with open(f"{home}/windows.jsonl", "w") as f:
    for provider, used_by_account in weekly.items():
        accounts = [i for i in ids if i.startswith(provider)]
        for n, (account, weeks) in enumerate(zip(accounts, used_by_account)):
            for back, used in enumerate(weeks):
                # The latest ended a few days ago, inside a week's range.
                ended = now - back * 7 * 86_400 - 86_400 * (n + 2)
                f.write(json.dumps({"ended_at": at(ended - now), "account": account,
                                    "provider": provider, "plan": plan_of[account],
                                    "span": "7d", "used": used}) + "\n")

# Thirty days of requests in the ledger, for the dashboard's charts, as the proxy
# writes them: agents' sessions, busier on weekdays and in working hours,
# mostly cached and growing over the month; the odd answer after a failover
# and the odd failure; each session opening with a model listing (no
# tokens, so no request); and a daily warmup on each ChatGPT account.
import random

random.seed(7)
models = {"claude": [("claude-opus-5-5", 7), ("claude-sonnet-5-5", 2), ("claude-fable-5-1", 1)],
          "codex": [("gpt-6-sol", 1)]}
ledger = {}


def emit(at, entry):
    entry = {"at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(at)), **entry}
    ledger.setdefault(time.strftime("%Y-%m", time.gmtime(at)), []).append((at, entry))


clock = time.localtime(now)
midnight = now - (clock.tm_hour * 3_600 + clock.tm_min * 60 + clock.tm_sec)
for back in range(29, -1, -1):
    day = midnight - back * 86_400
    weekday = time.localtime(day + 43_200).tm_wday < 5
    for account in ids:
        provider = "claude" if account.startswith("claude") else "codex"
        agent = "claude" if provider == "claude" else "codex"
        names, weights = zip(*models[provider])
        if provider == "codex" and day + 7 * 3_600 <= now:
            emit(day + 7 * 3_600, {"account": account, "provider": provider, "model": "gpt-6-sol",
                                   "status": 200, "input": 9, "output": 1, "ms": 900, "agent": "slopmax"})
        busy = int((70 if weekday else 25) * (0.6 + 0.4 * (30 - back) / 30) * random.uniform(0.6, 1.4))
        while busy > 0:
            size = min(busy, random.randint(8, 40))
            busy -= size
            session = "%016x" % random.getrandbits(64)
            at = day + random.randrange(8, 23) * 3_600 + random.randrange(3_600)
            if at > now:
                continue
            emit(at, {"account": account, "provider": provider, "status": 200,
                      "ms": random.randint(80, 400), "agent": agent, "session": session})
            for _ in range(size):
                at += random.randint(20, 240)
                if at > now:
                    break
                origin = {"provider": provider, "model": random.choices(names, weights)[0],
                          "agent": agent, "session": session}
                roll = random.random()
                if roll < 0.01:
                    # Every account spent: no account could be tried.
                    emit(at, {"account": "", "status": 429, "ms": random.randint(5, 60),
                              "attempts": 0, **origin})
                elif roll < 0.02:
                    # The provider answered with an error.
                    emit(at, {"account": account, "status": random.choice([500, 529, 400]),
                              "ms": random.randint(300, 4_000), **origin})
                else:
                    entry = {"account": account, "status": 200, **origin,
                             "input": random.randint(20, 900), "output": random.randint(150, 2_500),
                             "cache_read": random.randint(20_000, 180_000),
                             "cache_write": random.randint(0, 12_000),
                             "ms": random.randint(4_000, 45_000),
                             "first_byte_ms": random.randint(350, 1_400) + (300 if provider == "codex" else 0)}
                    if roll > 0.96:
                        # Another account was limited first.
                        entry["attempts"] = 2
                    emit(at, entry)
# Each account's all-time counters, from the ledger it was given.
for account, entry in state["accounts"].items():
    mine = [e for month in ledger.values() for _, e in month
            if e.get("account") == account and e.get("status") == 200 and e.get("input")]
    entry["usage"] = {"requests": len(mine),
                      "input_tokens": sum(e["input"] for e in mine),
                      "output_tokens": sum(e["output"] for e in mine),
                      "cache_read_tokens": sum(e.get("cache_read", 0) for e in mine),
                      "cache_write_tokens": sum(e.get("cache_write", 0) for e in mine)}
# The proxy migrates a JSON seed on startup if no TOML state exists.
if os.path.exists(f"{home}/state.toml"):
    os.remove(f"{home}/state.toml")
with open(f"{home}/state.json", "w") as f:
    json.dump(state, f, indent=2)
os.makedirs(f"{home}/usage", exist_ok=True)
for month, entries in ledger.items():
    with open(f"{home}/usage/{month}.jsonl", "w") as f:
        for _, entry in sorted(entries, key=lambda e: e[0]):
            f.write(json.dumps(entry) + "\n")
EOF
run_bench proxy "$listen" "http://$upstream" "$demo"/home 2>"$demo"/proxy.log &
pids+=($!)
up

cat <<EOF
The demo proxy runs on $listen with four fake accounts. In another shell:

  export SLOPMAX_HOME=$demo/home SLOPMAX_LISTEN=$listen
  export CLAUDE_CONFIG_DIR=$demo/claude CODEX_HOME=$demo/codex GROK_HOME=$demo/grok XDG_CONFIG_HOME=$demo/config
  export SLOPMAX_NO_SERVICE=1

Then run the CLI, or open the dashboard:

  cargo run -p slopmax -- dashboard

Ctrl-C stops it and deletes the demo.
EOF
wait
