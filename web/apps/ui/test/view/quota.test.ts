// Account-level reset decisions stay separate from pool means and request totals.
import { expect, test } from "bun:test"
import { AccountView, Condition, Report, UsageCredits, Window } from "@slopmax/client"
import { DateTime } from "effect"
import { creditPool, quotaLeft, requiredPace, resetOpportunities } from "../../src/view/quota.ts"
import { account, emptyReport } from "../support/fixtures.ts"

const now = DateTime.makeUnsafe("2026-11-20T12:00:00Z")
const inSixHours = DateTime.add(now, { hours: 6 })

test("ranks actionable resets and calculates the pace from the actual deadline", () => {
  const current = account({
    id: "claude-1a2b3c4d",
    provider: "claude",
    name: "work",
    windows: [
      Window.of("7d", 40, inSixHours),
      Window.of("7d", 5, inSixHours, "opus"),
      Window.of("5h", 20, DateTime.add(now, { hours: 2 })),
      Window.of("30d", 60),
    ],
  })
  const expired = account({
    id: "codex-1a2b3c4d",
    provider: "codex",
    name: "old",
    windows: [Window.of("7d", 0, now)],
  })
  const blocked = account({
    id: "codex-9a2b3c4d",
    provider: "codex",
    name: "blocked",
    condition: Condition.cases.Limited.make({ until: inSixHours }),
    windows: [Window.of("7d", 0, inSixHours)],
  })
  const report = new Report({
    ...emptyReport(now),
    accounts: [expired, blocked, current],
  })
  const opportunities = resetOpportunities(report, now, "long")
  expect(opportunities.map(({ account: name, span, left }) => [name, span, left])).toEqual([["work", "7d", 60]])
  for (const entry of opportunities) {
    expect(requiredPace(entry, now)).toBe("10.0")
    expect(requiredPace(entry, DateTime.subtract(inSixHours, { minutes: 2 }))).toBeUndefined()
  }
  expect(resetOpportunities(report, now, "5h").map(({ left }) => left)).toEqual([80])
})

test("quota left preserves the last fraction and rounds half points like the terminal", () => {
  expect(quotaLeft(0.005)).toBe(">99%")
  expect(quotaLeft(0.995)).toBe("<1%")
  expect(quotaLeft(0.625)).toBe("37%")
  expect(quotaLeft(1)).toBe("0%")
})

const withCredits = (id: string, spec: ConstructorParameters<typeof UsageCredits>[0]) =>
  new AccountView({
    ...account({ id, name: id, provider: id.startsWith("codex") ? "codex" : "claude" }),
    usageCredits: new UsageCredits(spec),
  })

test("credit meters use each wallet’s grant, independent of monthly caps", () => {
  const usd = { available: true, unlimited: false, currency: "USD" }
  const a = withCredits("claude-a", {
    ...usd,
    limit: 500,
    used: 15.75,
    balance: 184.25,
    granted: 200,
    nonPromoUsed: 15.75,
  })
  const b = withCredits("claude-b", { ...usd, limit: 100, used: 12, balance: 10 })
  const c = withCredits("claude-c", { ...usd, limit: 0, available: false })
  const d = withCredits("codex-a", { available: true, unlimited: false, balance: 12345.678901, limit: 50, used: 25 })
  const { rows } = creditPool("claude", [a, b, c, d])
  const codex = creditPool("codex", [a, b, c, d])
  expect(rows[0]?.grant?.total).toBe("$200.00")
  expect(quotaLeft(rows[0]?.grant?.fraction ?? 0)).toBe("92%")
  expect(rows[0]).toMatchObject({ balance: "$184.25", paid: "$15.75", spend: "$15.75 / $500.00" })
  expect(rows[1]?.grant).toBeUndefined()
  expect(codex.rows[0]?.grant).toBeUndefined()
  expect(rows[2]?.spend).toBe("$0.00 cap")
  expect(codex.rows[0]?.balance).toBe("12,345.68 credits")
})

test("unknown spend and hidden balances do not turn into zeroes", () => {
  const usd = { available: true, unlimited: false, currency: "USD" }
  const a = withCredits("claude-a", { ...usd, limit: 300, used: 4, balance: 5, granted: 4 })
  const b = withCredits("claude-b", { ...usd, limit: 100 })
  const c = withCredits("codex-a", { available: true, unlimited: true })
  const { rows } = creditPool("claude", [a, b, c])
  expect(rows[0]?.grant).toBeUndefined()
  expect(rows[1]?.balance).toBe("Unreported")
  expect(creditPool("codex", [c]).rows[0]?.balance).toBe("Unlimited")
  expect(rows[1]?.spend).toBe("$100.00 cap")
})
