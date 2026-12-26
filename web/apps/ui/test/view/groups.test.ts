import { describe, expect, test } from "bun:test"
import {
  AccountView,
  Condition,
  LimitReset,
  Note,
  PoolView,
  PoolWindow,
  Report,
  UsageCredits,
  Window,
} from "@slopmax/client"
import { DateTime } from "effect"
import {
  across,
  credits,
  gauge,
  groups,
  nextAccountBack,
  nextQuotaReset,
  reportAt,
  slots,
  status,
  windowTitle,
} from "../../src/view/groups.ts"
import { account, fixtureReport } from "../support/fixtures.ts"

const now = DateTime.makeUnsafe("2026-10-31T12:00:00Z")
const zone = DateTime.zoneMakeNamedUnsafe("UTC")
const at = (minutes: number) => DateTime.add(now, { minutes })

const report = fixtureReport(now)
const byProvider = (provider: string) => groups(report, now, zone).find((group) => group.provider === provider)

describe("groups", () => {
  test("a timed hold ends without changing the original report or inferring a new route", () => {
    expect(reportAt(report, now)).toBe(report)
    const after = reportAt(report, at(52))
    expect(groups(after, at(52), zone)[0]?.ready).toBe(3)
    expect(after.pools).toEqual(report.pools)
    expect(report.accounts[2]?.condition._tag).toBe("Limited")
  })

  test("a first reset cannot restore the entire pool", () => {
    const claude = groups(report, at(53), zone).find((g) => g.provider === "claude")
    expect(claude?.overview.find((w) => w.slot.span === "5h")?.pending).toBe(true)
    expect(claude?.overview.find((w) => w.slot.span === "7d")?.pending).toBe(false)
  })

  test("the next quota reset skips past windows, unused quota and accounts out of service", () => {
    const candidates = new Report({
      ...report,
      accounts: [
        account({
          id: "claude-1",
          name: "off",
          provider: "claude",
          disabled: true,
          windows: [Window.of("5h", 10, at(2))],
        }),
        account({
          id: "claude-2",
          name: "signed out",
          provider: "claude",
          condition: Condition.cases.SignInNeeded.make({ error: "Expired" }),
          windows: [Window.of("5h", 8, at(3))],
        }),
        account({
          id: "codex-1",
          name: "team",
          provider: "codex",
          windows: [Window.of("5h", 15, at(-1)), Window.of("7d", 0, at(5)), Window.of("7d", 90, at(45), "Opus")],
        }),
        account({
          id: "claude-3",
          name: "later",
          provider: "claude",
          windows: [Window.of("5h", 20, at(60))],
        }),
      ],
    })
    expect(nextQuotaReset(candidates, now, zone)).toEqual({
      provider: "codex",
      account: "team",
      window: "Weekly · Opus",
      countdown: "45m00s",
      at: "12:45",
    })
    expect(nextQuotaReset(candidates, at(61), zone)).toBeUndefined()
  })

  test("the next account back uses the quota block's end, even when a different window resets first", () => {
    const blocked = account({
      id: "claude-1",
      provider: "claude",
      name: "blocked",
      condition: Condition.cases.Limited.make({ until: at(60) }),
      windows: [Window.of("5h", 30, at(15)), Window.of("7d", 100, at(60))],
    })
    expect(nextAccountBack([blocked], now, zone)).toEqual({
      account: "blocked",
      provider: "claude",
      at: "13:00",
      countdown: "1h00m",
    })
    expect(nextAccountBack([blocked], at(60), zone)).toBeUndefined()
  })

  test("a subscription whose limits are not read yet is a group with no columns, marked unread", () => {
    const fresh = new Report({
      ...report,
      accounts: [account({ id: "claude-00000001", provider: "claude", name: "new@studio.dev" })],
      pools: [],
    })
    const [claude] = groups(fresh, now, zone)
    expect(claude?.subscription).toBe(true)
    expect(claude?.columns).toEqual([])
    expect(claude?.overview).toEqual([])
    expect(claude?.unread).toBe(true)
    expect(byProvider("claude")?.unread).toBe(false)
    expect(byProvider("anthropic")?.unread).toBe(false)
  })

  test("carry a group per provider in try order, with gauges, status and the pool", () => {
    expect(groups(report, now, zone).map((group) => group.title)).toEqual([
      "Claude",
      "ChatGPT",
      "Anthropic API",
      "Compatible endpoint",
    ])
    const claude = byProvider("claude")
    expect(claude?.subscription).toBe(true)
    expect(claude?.working).toBe(3)
    expect(claude?.enabled).toBe(3)
    expect(claude?.ready).toBe(2)
    expect(claude?.overview.map((w) => [w.title, w.gauge.percent])).toEqual([
      ["5-hour session", "54%"],
      ["Weekly", "56%"],
      ["Weekly · Opus", "52%"],
    ])
    const ana = claude?.rows[0]
    expect(ana?.gauges[0]).toMatchObject({ percent: "62%", resetsIn: "1h40m", resetsAt: "13:40", tone: "good" })
    expect(ana?.status).toEqual({ text: "● active · 2 sessions", tone: "good" })
    expect(ana?.lastUsed).toBe("used 2m ago")
    const metered = byProvider("anthropic")
    expect(metered?.subscription).toBe(false)
    expect(metered?.columns).toEqual([])
    expect(metered?.rows[0]?.plan).toBe("Billed per token")
  })

  test("give a window for one model a column after the shared ones", () => {
    const accounts = [
      account({ id: "claude-1", provider: "claude", name: "a", windows: [Window.of("7d", 1, undefined, "Opus")] }),
      account({ id: "claude-2", provider: "claude", name: "b", windows: [Window.of("7d", 2), Window.of("5h", 3)] }),
    ]
    expect(slots(accounts).map(windowTitle)).toEqual(["5-hour", "Weekly", "Weekly · Opus"])
  })

  test("only label individual plan shares for a weighted pool", () => {
    const claude = byProvider("claude")
    expect(claude?.weighted).toBe(true)
    expect(claude?.rows.map((row) => row.planShare)).toEqual([0.66, 0.25, 0.09])
    const codex = byProvider("codex")
    expect(codex?.weighted).toBe(false)
    expect(codex?.rows.map((row) => row.planShare)).toEqual([undefined, undefined])
    expect(codex?.rows.map((row) => row.signedOut)).toEqual([false, true])
    expect(across(claude ?? assert())).toBe("3 accounts · Larger plans count more")
    expect(across(codex ?? assert())).toBe("1 of 2 accounts included")
  })

  test("mark a plan without the window as having no part in it, not as room", () => {
    const pooled = new Report({
      ...report,
      accounts: [
        account({ id: "claude-1", provider: "claude", name: "ultra", windows: [Window.of("7d", 100)] }),
        account({
          id: "claude-2",
          provider: "claude",
          name: "team",
          windows: [Window.of("5h", 62), Window.of("7d", 27)],
        }),
      ],
      pools: [
        new PoolView({
          provider: "claude",
          accounts: 2,
          windows: [
            new PoolWindow({ span: "5h", used: 62, weighted: false }),
            new PoolWindow({ span: "7d", used: 63.5, weighted: false }),
          ],
          scoped: [],
          shares: {},
        }),
      ],
    })
    const group = groups(pooled, now, zone)[0]
    const [hours, week] = group?.overview ?? []
    expect(hours?.gauge.percent).toBe("62%")
    expect(week?.gauge.fraction).toBe(0.635)
    expect(group?.rows.map((row) => row.gauges[0] !== undefined)).toEqual([false, true])
    expect(group?.rows.map((row) => row.gauges[1] !== undefined)).toEqual([true, true])
  })

  test("read plans in title case, keys per token, and name the tool a followed login comes from", () => {
    const claude = byProvider("claude")
    expect(claude?.rows.map((row) => row.plan)).toEqual(["Max 20x", "Max 5x", "Pro"])
    const ben = claude?.rows[1]
    expect(ben?.follows).toBe("Claude Code")
    expect(ben?.notes.map((note) => note.text)).toEqual(["follows Claude Code", "342 requests, 9.8M tokens all time"])
  })

  test("say a pin in the status, but not for an account turned off, and give use its period", () => {
    const pinned = account({ id: "claude-1", provider: "claude", name: "a", pinned: true })
    expect(status(pinned, now).text).toBe("ready · pinned")
    const off = account({
      id: "claude-2",
      provider: "claude",
      name: "b",
      pinned: true,
      disabled: true,
      condition: Condition.cases.Disabled.make({}),
    })
    expect(status(off, now)).toEqual({ text: "disabled", tone: "muted" })
    const ana = byProvider("claude")?.rows[0]
    expect(ana?.notes[0]?.text).toBe("1,284 requests, 48.2M tokens all time")
  })

  test("fade an account's other windows while one of them is full", () => {
    const ops = byProvider("claude")?.rows[2]
    expect(ops?.status).toEqual({ text: "limited · back in 52m00s", tone: "warn" })
    expect(ops?.faded).toEqual([false, true, true])
    expect(ops?.gauges[2]).toBeUndefined()
  })

  test("show usage credits separately from plan windows and limit resets", () => {
    const base = account({
      id: "claude-1",
      name: "personal",
      provider: "claude",
      windows: [Window.of("7d", 100, at(5)), Window.of("7d", 100, at(10), "Opus")],
    })
    const view = (usageCredits: UsageCredits) => new AccountView({ ...base, usageCredits })
    const paid = view(new UsageCredits({ available: true, unlimited: false, currency: "USD", used: 3.25, limit: 250 }))
    expect(status(paid, now).text).toBe("ready · Using paid credits · $3.25 spent this month · $250.00 monthly cap")
    expect(status(paid, at(5)).text).toBe(
      "ready · usage credits available · $3.25 spent this month · $250.00 monthly cap",
    )
    expect(credits(paid, now, zone)).toBeUndefined()
    const funded = view(
      new UsageCredits({ available: true, unlimited: false, currency: "USD", balance: 74.85, used: 3.15, limit: 200 }),
    )
    expect(status(funded, now).text).toBe(
      "ready · Using paid credits · balance $74.85 · $3.15 spent this month · $200.00 monthly cap",
    )
    const euros = view(
      new UsageCredits({ available: true, unlimited: false, currency: "EUR", balance: 84.12, granted: 100 }),
    )
    expect(status(euros, now).text).toBe("ready · Using paid credits · 84.12 EUR left of 100 EUR · 15.88 EUR spent")
    const codex = new AccountView({
      ...base,
      provider: "codex",
      usageCredits: new UsageCredits({ available: true, unlimited: false, used: 3.25, limit: 250 }),
    })
    expect(status(codex, now).text).toBe("ready · on usage credits · 3.25 of 250 used")
    expect(status(codex, now, "codex-2").text).toBe("ready · Paid credits on standby · 3.25 of 250 used")
    const prepaid = view(new UsageCredits({ available: true, unlimited: false, balance: 32.5 }))
    expect(status(prepaid, now).text).toBe("ready · Using paid credits · balance 32.5")
    const refused = new AccountView({ ...prepaid, condition: Condition.cases.Limited.make({ until: at(5) }) })
    expect(status(refused, now).text).toContain("usage credits unavailable · balance 32.5")
    const unlimited = view(new UsageCredits({ available: true, unlimited: true }))
    expect(status(unlimited, now).text).toBe("ready · Using paid credits · unlimited")
    const zero = view(new UsageCredits({ available: false, unlimited: false, currency: "USD", used: 0, limit: 0 }))
    expect(status(zero, now).text).toBe("ready · usage credits unavailable")
    const off = view(new UsageCredits({ available: false, unlimited: false }))
    expect(status(off, at(5)).text).toBe("ready")
  })

  test("show a gauge's pace only for an account's own window, not for the pool's", () => {
    const own = gauge(Window.of("5h", 90, at(150)), now, zone)
    expect(own.pace?.label).toEqual({ text: "Runs out ~12:16 at the pace so far", tone: "warn" })
    expect(own.pace?.elapsed).toBeCloseTo(0.5)
    expect(gauge(Window.of("5h", 90, at(150)), now, zone, false).pace).toBeUndefined()
    // Nothing used: nothing to reset, so no reset time.
    expect(gauge(Window.of("5h", 0, at(150)), now, zone).resetsIn).toBeUndefined()
  })
})

const limited = (id: string, name: string, minutes: number) =>
  account({ id, provider: "claude", name, condition: Condition.cases.Limited.make({ until: at(minutes) }) })

describe("where new sessions go", () => {
  test("a pool says which account takes the next session, and why", () => {
    const claude = byProvider("claude")
    expect(claude?.next).toEqual({
      text: "New sessions go to ben@studio.dev · a weekly or monthly limit resets within a day with quota left",
      tone: "muted",
    })
    expect(claude?.rows.map((row) => row.next)).toEqual([false, true, false])
  })

  test("a paid route shows the current grant on the overview and account until the shared quota resets", () => {
    const personal = account({
      id: "claude-5e6f7a8b",
      provider: "claude",
      name: "personal",
      windows: [Window.of("7d", 100, at(5)), Window.of("7d", 100, at(10), "Opus")],
    })
    const usageCredits = new UsageCredits({
      available: true,
      unlimited: false,
      currency: "USD",
      balance: 84.5,
      granted: 100,
      used: 0,
      limit: 500,
    })
    const paid = new AccountView({ ...personal, usageCredits })
    const snapshot = new Report({ ...report, accounts: [paid] })
    const claude = groups(snapshot, now, zone)[0]
    const detail = "Using paid credits · $84.50 left of $100.00 · $15.50 spent"
    expect(claude?.next).toEqual({ text: `${detail} · New sessions go to personal`, tone: "warn" })
    expect(claude?.rows[0]?.status).toEqual({ text: `ready · ${detail}`, tone: "warn" })
    const reset = groups(snapshot, at(5), zone)[0]
    expect(reset?.next.tone).toBe("muted")
    expect(reset?.next.text).not.toContain("paid credits")
    expect(reset?.rows[0]?.status.text).toBe("ready · usage credits available · $84.50 left of $100.00 · $15.50 spent")
  })

  test("credits stay on standby while a later account takes new sessions on included quota", () => {
    const personal = new AccountView({
      ...account({ id: "claude-1a2b3c4d", provider: "claude", name: "personal" }),
      windows: [Window.of("7d", 100, at(5))],
      usageCredits: new UsageCredits({
        available: true,
        unlimited: false,
        currency: "USD",
        balance: 84.5,
        granted: 100,
      }),
    })
    const accounts = report.accounts.map((a) => (a.id === personal.id ? personal : a))
    const claude = groups(new Report({ ...report, accounts }), now, zone)[0]
    expect(claude?.next).toEqual(byProvider("claude")?.next)
    expect(claude?.rows[0]?.status).toEqual({
      text: "ready · Paid credits on standby · $84.50 left of $100.00 · $15.50 spent",
      tone: "good",
    })
  })

  test("with no account free, it says when one is back", () => {
    const stuck = new Report({
      ...report,
      accounts: [limited("claude-1", "late@x.dev", 300), limited("claude-2", "soon@x.dev", 90)],
      pools: [new PoolView({ provider: "claude", accounts: 2, windows: [], scoped: [], shares: {} })],
    })
    const claude = groups(stuck, now, zone)[0]
    expect(claude?.next).toEqual({
      text: "No account can take a new session until 13:30, when soon@x.dev is back",
      tone: "warn",
    })
    const none = new Report({ ...stuck, accounts: [account({ id: "claude-3", provider: "claude", name: "x" })] })
    expect(groups(none, now, zone)[0]?.next.text).toBe("No account can take a new session")
  })
})

describe("limit resets", () => {
  test("show their dates, soonest first, and what one clears", () => {
    const codex = byProvider("codex")
    const found = codex?.rows[0]?.credits
    expect(found?.title).toBe("2 limit resets")
    expect(found?.clears).toBe("5-hour and weekly")
    expect(found?.held).toBeUndefined()
    expect(found?.credits.map((c) => [c.line, c.granted, c.tone])).toEqual([
      ["Expires in 1d6h · Sun 18:00", "Granted Oct 23", "warn"],
      ["Expires in 9d0h · Nov 9", "Granted Oct 29", "muted"],
    ])
    expect(codex?.credits).toBe("2 limit resets · the next expires in 1d6h")
  })

  test("say why none can be redeemed: signed out, turned off, or nothing used", () => {
    const base = {
      id: "codex-1",
      provider: "codex" as const,
      name: "a",
      resets: [new LimitReset({ id: "r", expiresAt: at(600) })],
    }
    const used = [Window.of("5h", 30, at(60))]
    const signedOut = account({ ...base, windows: used, condition: Condition.cases.SignInNeeded.make({ error: "x" }) })
    expect(credits(signedOut, now, zone)?.held).toBe("Sign in again to redeem one")
    expect(credits(account({ ...base, windows: used, disabled: true }), now, zone)?.held).toBe(
      "Turn it on to redeem one",
    )
    expect(credits(account({ ...base, windows: [Window.of("5h", 0, at(60))] }), now, zone)?.held).toBe(
      "Nothing to reset yet",
    )
    // Counted by its usage before slopmax has listed them.
    const counted = account({
      id: "codex-2",
      provider: "codex",
      name: "b",
      notes: [Note.cases.Resets.make({ count: 1 })],
    })
    expect(credits(counted, now, zone)).toMatchObject({ count: 1, title: "1 limit reset", credits: [] })
    // Keys bill by the token: no limit resets to show.
    expect(credits(account({ ...base, provider: "anthropic" }), now, zone)).toBeUndefined()
  })
})

const assert = (): never => {
  throw new Error("missing group")
}
