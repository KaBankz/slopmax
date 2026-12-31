// What went through slopmax over a range: the Usage page (tokens, requests,
// value, models, agents, machines, when you work, accounts, quota left on
// the table)
// and the Performance page (reliability, cache, speed, first byte).
import { useAtomRefresh, useAtomSet, useAtomValue } from "@effect/atom-react"
import type { Daily, History, HistoryRange } from "@slopmax/client"
import { compact, grouped, providerTitle } from "@slopmax/client/format"
import { Option } from "effect"
import { AsyncResult } from "effect/reactivity"
import { ChevronRight } from "lucide-react"
import { type ReactNode, useState } from "react"
import { go, groupsAtom, historyAtom, machinesAtom, rangeAtom, requestFilterAtom, requestLimitAtom } from "../atoms.ts"
import {
  Calendar,
  Columns,
  Growth,
  Heatmap,
  type Ink,
  Legend,
  Lines,
  RequestColumns,
  requestInks,
  Share,
  SplitBar,
  Swatch,
} from "../components/charts.tsx"
import { HealthCard, RecentFailures } from "../components/health.tsx"
import { Loaded, Section, Skeleton, StatChange, Stats } from "../components/parts.tsx"
import { providerInk, ProviderMark } from "../components/provider-mark.tsx"
import { Quiet } from "../components/quiet.tsx"
import { Button } from "../components/ui/button.tsx"
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "../components/ui/card.tsx"
import { Separator } from "../components/ui/separator.tsx"
import {
  Table,
  TableBody,
  TableCell,
  TableFooter,
  TableHead,
  TableHeader,
  TableNumber,
  TableRow,
} from "../components/ui/table.tsx"
import {
  cacheAxis,
  cacheTip,
  countTick,
  firstByteTip,
  grainOf,
  inProgress,
  labelEvery,
  moneyAxis,
  moneyTick,
  percentTick,
  reliabilityTip,
  secondsTick,
  tokensTick,
  usageTip,
  zeroAxis,
} from "../view/charts.ts"
import { calendar, feesView, outlook, rates, records, yearAhead } from "../view/daily.ts"
import { Pages } from "../view/pages.ts"
import { pageSize } from "../view/requests.ts"
import {
  accountRows,
  agentRows,
  type MachineRow,
  isQuiet,
  leftAccountValue,
  machineRows,
  modelRows,
  perRequest,
  performanceStats,
  planComparison,
  routeValues,
  shareLabel,
  previousMetric,
  speedRows,
  type Stat,
  tokenMix,
  type UsageMetric,
  usageMetrics,
  usageStats,
} from "../view/usage.ts"
import { dollars, leftLine, priced, rangeTitle } from "../view/words.ts"

// Alternate shades so adjacent token segments stay distinguishable.
const mixInks: ReadonlyArray<Ink> = ["chart-1", "chart-4", "chart-3", "chart-2"]
const valueInk: Ink = "chart-1"

/** A chart's Card: its title and legend over the plot. */
function ChartPanel({
  title,
  legend,
  children,
}: {
  readonly title: string
  readonly legend?: ReactNode
  readonly children: ReactNode
}) {
  return (
    <Card>
      <CardHeader>
        <div className="flex flex-wrap items-start justify-between gap-x-5 gap-y-2">
          <CardTitle>
            <h2>{title}</h2>
          </CardTitle>
          {legend}
        </div>
      </CardHeader>
      <CardContent>{children}</CardContent>
    </Card>
  )
}

/** Two panels side by side, one over the other where there is no room. */
function Pair({ children }: { readonly children: ReactNode }) {
  return <div className="grid grid-cols-1 gap-4 @2xl:grid-cols-2">{children}</div>
}

/** The history for the chosen range, with its empty and loading states. */
function WithHistory({
  children,
  allowEmpty = false,
}: {
  readonly children: (history: History, range: HistoryRange) => ReactNode
  readonly allowEmpty?: boolean
}) {
  const range = useAtomValue(rangeAtom)
  const history = useAtomValue(historyAtom(range))
  const again = useAtomRefresh(historyAtom(range))
  return (
    <Loaded
      result={history}
      title="Could not read the ledger"
      onRetry={again}
      loading={
        <div className="flex flex-col gap-4" role="status" aria-label="Reading the ledger…">
          <Skeleton lines={2} />
          <Skeleton lines={6} />
        </div>
      }
    >
      {(found) =>
        // A history for another range is not shown while this one is read.
        found.range !== range ? (
          <Skeleton lines={6} />
        ) : isQuiet(found) && !allowEmpty ? (
          <Quiet title={range === "today" ? "Nothing yet today" : "Nothing in this range"} />
        ) : (
          children(found, range)
        )
      }
    </Loaded>
  )
}

function MachineBars({ rows }: { readonly rows: ReadonlyArray<MachineRow> }) {
  return (
    <div className="@container flex flex-col gap-2.5">
      {rows.map((row) => (
        // In a narrow card the bar takes a line of its own under the figures, so they stay inside it.
        <div key={row.name} className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs @md:flex-nowrap">
          <span className="min-w-0 flex-1 truncate @md:w-28 @md:flex-none">{row.name}</span>
          <span className="order-last basis-full @md:order-none @md:min-w-0 @md:flex-1 @md:basis-auto">
            <Share fraction={row.fraction} ink={providerInk(undefined)} />
          </span>
          <span className="w-14 shrink-0 text-right tabular-nums">{row.tokens}</span>
          <span className="w-28 shrink-0 text-right text-muted-foreground tabular-nums">{row.requests}</span>
          <span className="w-16 shrink-0 text-right text-muted-foreground tabular-nums">{row.value}</span>
        </div>
      ))}
    </div>
  )
}

function Distribution({
  title,
  rows,
  metric,
}: {
  readonly title: string
  readonly rows: ReturnType<typeof modelRows>
  readonly metric: UsageMetric
}) {
  const by = metric === "tokens" ? "tokens" : metric === "requests" ? "answered requests" : "API value"
  return (
    <ChartPanel title={title} legend={<span className="text-xs text-muted-foreground">By {by}</span>}>
      <Table aria-label={title + " by " + by}>
        <TableHeader>
          <TableRow>
            <TableHead>{title === "Models" ? "Model" : "Agent"}</TableHead>
            <TableHead className="hidden text-right @2xl:table-cell">Answered</TableHead>
            {["Tokens", "API value"].map((label) => (
              <TableHead key={label}>
                <span className="flex justify-end @lg:justify-between">
                  {label}
                  <span className="hidden @lg:inline">Share</span>
                </span>
              </TableHead>
            ))}
            <TableHead className="hidden text-right @2xl:table-cell">$ / 1M</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((row) => (
            <TableRow key={row.key}>
              <TableCell className="w-2/5">
                <div className="flex items-center gap-2">
                  {row.provider !== undefined && (
                    <span className="hidden @md:inline-flex">
                      <ProviderMark provider={row.provider} />
                    </span>
                  )}
                  <div className="min-w-0">
                    <span className="block whitespace-normal wrap-anywhere">{row.name}</span>
                    {title === "Models" && row.provider !== undefined && (
                      <span className="block text-xs text-muted-foreground">{providerTitle(row.provider)}</span>
                    )}
                    <span className="block text-xs text-muted-foreground @2xl:hidden">{row.requests} answered</span>
                  </div>
                </div>
              </TableCell>
              <TableCell className="hidden @2xl:table-cell">
                <TableNumber>{row.requests}</TableNumber>
              </TableCell>
              {(
                [
                  ["tokens", row.tokens, row.tokenShare, row.fraction],
                  ["value", row.value, row.valueShare, row.costFraction],
                ] as const
              ).map(([key, amount, share, fraction]) => (
                <TableCell key={key}>
                  <div className="flex min-w-14 flex-col gap-1 @lg:min-w-32">
                    <span className="flex flex-col items-end justify-between gap-x-2 tabular-nums @lg:flex-row @lg:items-baseline">
                      <span className={metric === key ? "font-medium" : undefined}>{amount}</span>
                      <span className="text-xs text-muted-foreground">{share}</span>
                    </span>
                    <Share fraction={fraction} ink={providerInk(row.provider)} />
                  </div>
                </TableCell>
              ))}
              <TableCell className="hidden @2xl:table-cell">
                <TableNumber muted>{row.rate}</TableNumber>
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </ChartPanel>
  )
}

function PlanComparison({ history }: { readonly history: History }) {
  const { rows, fee, value, multiple } = planComparison(history)
  if (rows.length === 0) return null
  const long = history.daily !== undefined
  return (
    <ChartPanel
      title={long ? `${rangeTitle(history.range)} by plan` : "30 days vs. current plans"}
      legend={
        <span className="text-sm font-medium tabular-nums">
          {value} at API prices / {fee} in fees {multiple !== "—" && <strong className="ms-2">{multiple}</strong>}
        </span>
      }
    >
      <Table aria-label={`Subscription value over ${long ? rangeTitle(history.range).toLowerCase() : "30 days"}`}>
        <TableHeader>
          <TableRow>
            <TableHead>Account</TableHead>
            <TableHead className="hidden text-right @lg:table-cell">Tokens</TableHead>
            <TableHead className="text-right">{long ? "Fees" : "Fee / mo"}</TableHead>
            <TableHead className="text-right">API value</TableHead>
            <TableHead className="text-right">Value / fee</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((p, i) => (
            <TableRow key={[p.provider, p.name, i].join("/")}>
              <TableCell className="w-full whitespace-normal wrap-anywhere">
                {p.name}
                <span className="block text-xs text-muted-foreground">
                  {providerTitle(p.provider)} {p.plan}
                </span>
              </TableCell>
              <TableCell className="hidden @lg:table-cell">
                <TableNumber>{p.tokens}</TableNumber>
              </TableCell>
              <TableCell>
                <TableNumber>{p.fee}</TableNumber>
              </TableCell>
              <TableCell>
                <TableNumber>{p.value}</TableNumber>
              </TableCell>
              <TableCell>
                <TableNumber>{p.multiple}</TableNumber>
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      <p className="mt-3 text-xs text-muted-foreground">
        {long
          ? "Observed usage through Slopmax at API prices, compared with today's plan fees by the day since each account joined. Fees exclude paid extras and past plan changes."
          : "Observed usage through Slopmax at API prices, compared with current monthly fees. Fees exclude paid extras and past plan changes."}
      </p>
    </ChartPanel>
  )
}

function RouteValues({ history }: { readonly history: History }) {
  const values = routeValues(history)
  const range = useAtomSet(rangeAtom)
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-sm font-medium">At API prices</h3>
        {(history.range === "today" || history.range === "7d") && (
          <Button size="sm" variant="ghost" onClick={() => range("30d")}>
            Compare plans over 30 days <ChevronRight aria-hidden data-icon="inline-end" />
          </Button>
        )}
      </div>
      <dl className="grid grid-cols-2 gap-x-5 gap-y-3 @2xl:grid-cols-4">
        {[
          ["Subscription routes", values.subscriptions],
          ["Direct API", values.direct],
          ["Per 1M tokens", values.rate],
          ["Cache read discount", values.cache],
        ].map(([name, amount]) => (
          <div key={name}>
            <dt className="text-xs text-muted-foreground">{name}</dt>
            <dd className="mt-1 text-lg font-medium tabular-nums">{amount}</dd>
          </div>
        ))}
      </dl>
      {history.total.unpriced > 0 && (
        <span className="text-xs text-muted-foreground">
          {grouped(history.total.unpriced)} unpriced. A + marks partial estimates. Value shares use known prices.
        </span>
      )}
    </div>
  )
}

function TokenMix({ history }: { readonly history: History }) {
  const costs = history.tokenCosts
  const amounts = costs === undefined ? [] : [costs.input, costs.cacheRead, costs.cacheWrite, costs.output]
  const mix = tokenMix(history.total).map((part, i) => ({ ...part, cost: amounts[i] }))
  const per = perRequest(history.total)
  return (
    <div className="flex flex-col gap-3.5">
      <div className="grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-2 text-xs text-muted-foreground">
        <span>Tokens</span>
        <SplitBar
          parts={mix.map((part) => ({
            share: part.share,
            ink: mixInks[part.series - 1] ?? "meter",
            title: part.title,
          }))}
        />
        {costs !== undefined && history.total.cost > 0 && (
          <>
            <span>API value</span>
            <SplitBar
              parts={mix.map((part) => ({
                share: (part.cost ?? 0) / history.total.cost,
                ink: mixInks[part.series - 1] ?? "meter",
                title: part.title,
              }))}
            />
          </>
        )}
      </div>
      <div className="grid grid-cols-2 gap-x-4 gap-y-2 text-xs @3xl:grid-cols-4">
        {mix.map((part) => (
          <span key={part.title} className="flex items-center gap-2">
            <Swatch ink={mixInks[part.series - 1] ?? "meter"} solid />
            <span className="flex-1 text-muted-foreground">{part.title}</span>
            <span className="text-right tabular-nums">
              {compact(part.tokens)}
              <span className="text-muted-foreground"> · {shareLabel(part.tokens, history.total.tokens)}</span>
              {part.cost !== undefined && (
                <span className="block">
                  {priced(part.cost, history.total.unpriced, history.total.requests)}
                  <span className="text-muted-foreground"> · {shareLabel(part.cost, history.total.cost)}</span>
                </span>
              )}
            </span>
          </span>
        ))}
      </div>
      <Separator />
      <div className="grid grid-cols-2 gap-x-4 text-xs">
        <span className="flex justify-between gap-2">
          <span className="text-muted-foreground">Context per request</span>
          <span className="tabular-nums">{per.context}</span>
        </span>
        <span className="flex justify-between gap-2">
          <span className="text-muted-foreground">Output per request</span>
          <span className="tabular-nums">{per.output}</span>
        </span>
      </div>
    </div>
  )
}

function AccountsTable({ history }: { readonly history: History }) {
  const { rows, unplaced, total } = accountRows(history)
  return (
    <Card>
      <CardContent>
        <Table aria-label="Requests and token use by account">
          <TableHeader>
            <TableRow>
              <TableHead className="w-full @2xl:w-2/5">Account</TableHead>
              <TableHead className="text-right">Tokens</TableHead>
              <TableHead className="hidden w-18 text-right @2xl:table-cell">Requests</TableHead>
              <TableHead className="hidden w-14 text-right @2xl:table-cell">Failed</TableHead>
              <TableHead className="text-right" aria-label="Value at API prices">
                API value
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((row) => (
              <TableRow key={`${row.provider}-${row.name}`}>
                <TableCell>
                  <span className="block whitespace-normal wrap-anywhere">{row.name}</span>
                  <span className="block text-xs text-muted-foreground whitespace-normal">{row.provider}</span>
                  <span className="block text-xs text-muted-foreground whitespace-normal @2xl:hidden">
                    {row.requests} requests · {row.failed} failed
                  </span>
                </TableCell>
                <TableCell>
                  <span className="flex min-w-14 flex-col gap-1 text-right tabular-nums @2xl:w-40">
                    {row.tokens}
                    <Share fraction={row.fraction} ink={providerInk(row.providerId)} />
                    <span className="text-xs text-muted-foreground">{row.share}</span>
                  </span>
                </TableCell>
                <TableCell className="hidden @2xl:table-cell">
                  <TableNumber>{row.requests}</TableNumber>
                </TableCell>
                <TableCell className="hidden @2xl:table-cell">
                  <TableNumber muted>{row.failed}</TableNumber>
                </TableCell>
                <TableCell>
                  <TableNumber>{row.value}</TableNumber>
                </TableCell>
              </TableRow>
            ))}
            {unplaced > 0 && (
              <TableRow>
                <TableCell>
                  <span className="flex flex-col text-muted-foreground whitespace-normal">
                    <span>No account could take it</span>
                    <span className="text-xs">
                      {grouped(unplaced)} requests with every account limited or out of rotation
                    </span>
                  </span>
                </TableCell>
                <TableCell />
                <TableCell className="hidden @2xl:table-cell" />
                <TableCell className="hidden @2xl:table-cell">
                  <TableNumber muted>{grouped(unplaced)}</TableNumber>
                </TableCell>
                <TableCell />
              </TableRow>
            )}
          </TableBody>
          <TableFooter>
            <TableRow>
              <TableCell>
                Total
                <span className="block text-xs text-muted-foreground whitespace-normal @2xl:hidden">
                  {total.requests} requests · {total.failed} failed
                </span>
              </TableCell>
              <TableCell>
                <TableNumber>{total.tokens}</TableNumber>
              </TableCell>
              <TableCell className="hidden @2xl:table-cell">
                <TableNumber>{total.requests}</TableNumber>
              </TableCell>
              <TableCell className="hidden @2xl:table-cell">
                <TableNumber>{total.failed}</TableNumber>
              </TableCell>
              <TableCell>
                <TableNumber>{total.value}</TableNumber>
              </TableCell>
            </TableRow>
          </TableFooter>
        </Table>
      </CardContent>
    </Card>
  )
}

function LeftOnTheTable({ history }: { readonly history: History }) {
  const left = history.left
  if (left.windows === 0) {
    return (
      <Card size="sm">
        <CardHeader>
          <CardDescription>No weekly or monthly resets were recorded in this range.</CardDescription>
        </CardHeader>
      </Card>
    )
  }
  return (
    <div className="flex flex-col gap-2">
      <Card>
        <CardHeader>
          <CardTitle>
            {left.unused > 0 && left.unpriced === left.windows ? (
              "Plan prices unavailable"
            ) : (
              <span className="flex flex-col items-start gap-1.5">
                <span className="font-display text-5xl font-normal tracking-tight wrap-anywhere lining-nums">
                  {dollars(left.dollars)}
                </span>
                <span className="text-sm font-medium text-muted-foreground">Estimated unused value</span>
              </span>
            )}
          </CardTitle>
          <CardDescription>{leftLine(left.windows, left.unused)}</CardDescription>
          {left.unused > 0 && left.unpriced > 0 && (
            <p className="text-xs text-muted-foreground">
              {left.unpriced === 1
                ? "1 reset has no known plan price."
                : `${left.unpriced} resets have no known plan price.`}
            </p>
          )}
        </CardHeader>
        <CardContent>
          <Table aria-label="Unused subscription quota by account">
            <TableHeader>
              <TableRow>
                <TableHead className="w-full">Account</TableHead>
                <TableHead className="text-right">Unused</TableHead>
                <TableHead className="text-right">Est. value</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {left.accounts
                .toSorted((a, b) => b.unused - a.unused || b.windows - a.windows || b.dollars - a.dollars)
                .map((account) => (
                  <TableRow key={`${account.provider}-${account.name}`}>
                    <TableCell>
                      <span className="block whitespace-normal wrap-anywhere">{account.name}</span>
                      <span className="block text-xs text-muted-foreground whitespace-normal">
                        {providerTitle(account.provider)} · {account.windows}{" "}
                        {account.windows === 1 ? "reset" : "resets"}
                      </span>
                    </TableCell>
                    <TableCell>
                      <span className="flex min-w-12 flex-col gap-1 text-right tabular-nums @lg:w-28">
                        {percentTick(account.unused)}
                        <Share fraction={account.unused / 100} ink={providerInk(account.provider)} />
                      </span>
                    </TableCell>
                    <TableCell>
                      <TableNumber>{leftAccountValue(account, left.unpriced)}</TableNumber>
                    </TableCell>
                  </TableRow>
                ))}
            </TableBody>
          </Table>
        </CardContent>
      </Card>
      <p className="text-xs text-muted-foreground">
        Based on the last readings before weekly and monthly resets. Estimates use configured plan prices where
        available, or list prices. A weekly window is valued at 12/52 of the monthly fee.
        {left.unused > 0 &&
          left.unpriced > 0 &&
          " Values cover priced resets. A dash means the price of the unused quota is unknown."}
      </p>
    </div>
  )
}

/** Usage by the machine that sent it, once machines other than this one use slopmax. */
function Machines({ range }: { readonly range: HistoryRange }) {
  const summary = useAtomValue(machinesAtom(range))
  const rows = Option.match(AsyncResult.value(summary), {
    onNone: () => [],
    onSome: machineRows,
  })
  if (rows.length === 0) return null
  return (
    <ChartPanel title="Machines">
      <MachineBars rows={rows} />
    </ChartPanel>
  )
}

function MetricReadout({ stat }: { readonly stat: Stat }) {
  return (
    <div className="flex min-w-0 flex-col gap-1.5 bg-card py-3.5 pe-3 ps-3 sm:px-6">
      <dt className="text-xs font-medium text-muted-foreground sm:text-sm">{stat.title}</dt>
      <dd className="text-2xl leading-none font-normal tracking-tight tabular-nums @lg:text-3xl">{stat.value}</dd>
      <dd className="text-xs text-muted-foreground">{stat.note}</dd>
    </div>
  )
}

function ProviderTotals({ history, value }: { readonly history: History; readonly value: boolean }) {
  const rows = history.providers
    .map((provider, index) => ({
      provider,
      amount: history.buckets.reduce((sum, bucket) => sum + ((value ? bucket.costs : bucket.tokens)?.[index] ?? 0), 0),
      accounts: history.accounts.filter((a) => a.provider === provider),
    }))
    .toSorted((a, b) => b.amount - a.amount)
  const total = rows.reduce((sum, row) => sum + row.amount, 0)
  return (
    <div className="min-w-0 @3xl:col-start-1 @3xl:row-start-2">
      <h3 className="mb-1 text-sm font-medium">{value ? "API value" : "Tokens"} by provider</h3>
      <dl>
        {rows.map(({ provider, amount, accounts }) => {
          const unpriced = accounts.reduce((n, a) => n + a.totals.unpriced, 0)
          const answers = accounts.reduce((n, a) => n + a.totals.requests, 0)
          return (
            <div key={provider} className="flex items-baseline justify-between gap-2 border-t py-2 first:border-t-0">
              <dt className="flex min-w-0 items-center gap-2 text-sm">
                <span className="hidden @3xl:inline-flex">
                  <Swatch ink={providerInk(provider)} />
                </span>
                <ProviderMark provider={provider} />
                <span className="wrap-anywhere">{providerTitle(provider)}</span>
              </dt>
              <dd className="shrink-0 text-right text-sm font-medium tabular-nums">
                {value ? priced(amount, unpriced, answers) : compact(amount)}
                <span className="block text-xs font-normal text-muted-foreground">
                  {value && unpriced > 0 && unpriced === answers ? "—" : shareLabel(amount, total)}
                </span>
              </dd>
            </div>
          )
        })}
      </dl>
    </div>
  )
}

function UsageTrend({
  history,
  range,
  metric,
  select,
}: {
  readonly history: History
  readonly range: HistoryRange
  readonly metric: UsageMetric
  readonly select: (metric: UsageMetric) => void
}) {
  const setFilter = useAtomSet(requestFilterAtom)
  const setLimit = useAtomSet(requestLimitAtom)
  const [tokens, requests, value, pace] = usageStats(history)
  const figures = { tokens, requests, value }
  const selected = figures[metric]
  const comparison = previousMetric(history, metric)
  const partialPeriod = inProgress(history)
  const providersShown =
    (metric === "tokens" || (metric === "value" && hasCostSeries(history))) && history.providers.length > 0
  const chartTitle =
    metric === "tokens"
      ? `${{ hour: "Hourly", day: "Daily", week: "Weekly", month: "Monthly" }[grainOf(history)]} tokens`
      : metric === "requests"
        ? "Request outcomes"
        : history.total.unpriced > 0
          ? "Value of priced answers"
          : "Value over time"

  return (
    <section aria-labelledby="usage-heading" className="flex min-w-0 flex-col gap-5 sm:gap-6">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="usage-heading" className="font-heading text-xl font-semibold tracking-tight">
          Usage over time
        </h2>
        <Button
          variant="outline"
          size="sm"
          onClick={() => {
            // Requests lists up to a month.
            setFilter({ span: range === "90d" || range === "all" ? "30d" : range, outcome: "all" })
            setLimit(pageSize)
            go(Pages.requests)
          }}
        >
          View requests
          <ChevronRight aria-hidden data-icon="inline-end" />
        </Button>
      </div>
      <div
        className="flex flex-wrap gap-x-1.5 gap-y-0.5 border-b sm:gap-x-5"
        role="group"
        aria-label="Usage chart metric"
      >
        {usageMetrics.map((key) => (
          <Button
            key={key}
            variant="metric"
            size="sm"
            aria-pressed={key === metric}
            aria-controls="usage-trend"
            onClick={() => select(key)}
          >
            {figures[key].title}
          </Button>
        ))}
      </div>
      <section
        id="usage-trend"
        aria-label={selected.title}
        className="grid min-w-0 gap-4 @3xl:grid-cols-[minmax(12rem,1fr)_minmax(0,2.5fr)] @3xl:gap-x-8"
      >
        <div className="flex min-w-0 flex-col items-start gap-2 @3xl:col-start-1 @3xl:row-start-1">
          <p className="text-sm font-medium text-muted-foreground">{selected.title}</p>
          <strong className="font-display text-display-number font-normal tracking-tight wrap-anywhere lining-nums">
            {selected.value}
          </strong>
          <div className="flex flex-wrap gap-x-3 gap-y-1 text-xs">
            {selected.change !== undefined && <StatChange change={selected.change} />}
            <span className="text-muted-foreground">{selected.note}</span>
          </div>
          {comparison !== undefined && <p className="text-xs text-muted-foreground">{comparison}</p>}
        </div>
        <figure className="min-w-0 @3xl:col-start-2 @3xl:row-span-2 @3xl:row-start-1">
          <figcaption className="mb-2 flex flex-wrap items-baseline justify-between gap-x-2 gap-y-1">
            <span className="text-sm font-medium">{chartTitle}</span>
            <span className="text-xs text-muted-foreground">{partialPeriod}</span>
          </figcaption>
          {providersShown && history.providers.length > 1 && (
            <div className="mb-2 @3xl:hidden">
              <Legend
                items={history.providers.map((provider) => ({
                  ink: providerInk(provider),
                  title: providerTitle(provider),
                }))}
              />
            </div>
          )}
          {metric === "requests" && (
            <div className="mb-2">
              <Legend
                items={[
                  { ink: requestInks.answered, title: "Answered" },
                  { ink: requestInks.failed, title: "Failed" },
                ]}
              />
            </div>
          )}
          <UsagePlot history={history} metric={metric} />
        </figure>
        {providersShown && <ProviderTotals history={history} value={metric === "value"} />}
      </section>
      <dl className="grid grid-cols-2 gap-px border-y bg-border @2xl:grid-cols-3">
        {[...usageMetrics.filter((key) => key !== metric).map((key) => figures[key]), pace].map((stat) => (
          <MetricReadout key={stat.title} stat={stat} />
        ))}
      </dl>
    </section>
  )
}

/** What the subscriptions gave for their fees: the multiple, beside both adding up. */
function FeesReturned({ history, daily }: { readonly history: History; readonly daily: Daily }) {
  const view = feesView(history, daily)
  if (view === undefined) return null
  return (
    <ChartPanel
      title="Subscriptions vs. API prices"
      legend={
        <Legend
          items={[
            { ink: "activity", title: "API value" },
            { ink: "fees", title: "Plan fees" },
          ]}
        />
      }
    >
      <div className="grid min-w-0 gap-5 @3xl:grid-cols-[minmax(12rem,1fr)_minmax(0,2.5fr)] @3xl:gap-x-8">
        <div className="flex min-w-0 flex-col gap-4">
          <div className="flex flex-col gap-2">
            <strong className="font-display text-display-number font-normal tracking-tight lining-nums">
              {view.multiple}
            </strong>
            <span className="text-xs text-muted-foreground">what your plans cost, back in API value</span>
          </div>
          <dl className="grid grid-cols-2 gap-x-4 @3xl:grid-cols-1">
            {view.facts.map((fact) => (
              <div key={fact.title} className="flex flex-wrap items-baseline justify-between gap-x-2 border-t py-2">
                <dt className="text-xs text-muted-foreground">{fact.title}</dt>
                <dd className="text-sm font-medium tabular-nums">{fact.value}</dd>
              </div>
            ))}
          </dl>
        </div>
        <Growth
          steps={view.steps}
          labels={view.labels}
          tips={view.tips}
          tick={moneyAxis}
          series={[
            { ink: "activity", look: "area", values: view.value },
            { ink: "fees", look: "line", values: view.fees },
          ]}
        />
      </div>
    </ChartPanel>
  )
}

/** Where the recent pace leads, over all time. */
function Outlook({ history, daily }: { readonly history: History; readonly daily: Daily }) {
  const stats = outlook(history, daily)
  const view = yearAhead(daily)
  if (stats.length === 0) return null
  return (
    <Section title="On track for">
      <Stats stats={stats} />
      {view !== undefined && (
        <ChartPanel
          title="The year ahead at API prices"
          legend={
            <Legend
              items={[
                { ink: "activity", title: "So far" },
                { ink: "fees", title: "At this pace" },
              ]}
            />
          }
        >
          <Growth
            steps={view.steps}
            labels={view.labels}
            tips={view.tips}
            tick={moneyAxis}
            series={[
              { ink: "activity", look: "area", values: view.soFar },
              { ink: "fees", look: "dashed", values: view.ahead },
            ]}
          />
        </ChartPanel>
      )}
    </Section>
  )
}

/** The averages and estimates by day, week, month and year. */
function Rates({ daily }: { readonly daily: Daily }) {
  const table = rates(daily)
  if (table === undefined) return null
  return (
    <ChartPanel title="Averages and estimates">
      <div className={table.groups.length > 1 ? "grid gap-x-8 gap-y-6 @3xl:grid-cols-2" : "grid"}>
        {table.groups.map((group, g) => (
          <Table key={group} aria-label={group}>
            <TableHeader>
              <TableRow>
                <TableHead className="w-full whitespace-normal">{group}</TableHead>
                <TableHead className="text-right">Tokens</TableHead>
                <TableHead className="hidden text-right @md:table-cell">Requests</TableHead>
                <TableHead className="text-right">API value</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {table.rows.map((row) => (
                <TableRow key={row.title}>
                  <TableCell>
                    Per {row.title.toLowerCase()}
                    {row.note !== undefined && <span className="text-xs text-muted-foreground"> · {row.note}</span>}
                  </TableCell>
                  <TableCell>
                    <TableNumber>{row.cells[g]?.tokens}</TableNumber>
                  </TableCell>
                  <TableCell className="hidden @md:table-cell">
                    <TableNumber muted>{row.cells[g]?.requests}</TableNumber>
                  </TableCell>
                  <TableCell>
                    <TableNumber>{row.cells[g]?.value}</TableNumber>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        ))}
      </div>
      <p className="mt-3 text-xs text-muted-foreground">Whole days only: today is not over.</p>
    </ChartPanel>
  )
}

/** The records, and every day as a contribution graph. */
function Records({
  history,
  daily,
  metric,
}: {
  readonly history: History
  readonly daily: Daily
  readonly metric: UsageMetric
}) {
  const by = metric === "tokens" ? "tokens" : metric === "requests" ? "answered requests" : "API value"
  return (
    <ChartPanel title="Every day" legend={<span className="text-xs text-muted-foreground">By {by}</span>}>
      <div className="flex flex-col gap-6">
        <Calendar view={calendar(daily, metric)} label={`Each day since the first, by ${by}`} />
        <dl className="grid grid-cols-2 gap-x-6 gap-y-5 @3xl:grid-cols-3">
          {records(history, daily).map((record) => (
            <div key={record.title} className="flex min-w-0 flex-col gap-1">
              <dt className="text-xs text-muted-foreground">{record.title}</dt>
              <dd className="text-lg font-medium tabular-nums">{record.value}</dd>
              <dd className="text-xs text-muted-foreground">{record.note}</dd>
            </div>
          ))}
        </dl>
      </div>
    </ChartPanel>
  )
}

const hasCostSeries = (history: History) =>
  history.providers.length > 0 && history.buckets.every((b) => b.costs?.length === history.providers.length)
function UsagePlot({ history, metric }: { readonly history: History; readonly metric: UsageMetric }) {
  if (metric === "requests") return <RequestColumns history={history} size="lg" />
  if (metric === "value") {
    if (history.total.requests > 0 && history.total.unpriced === history.total.requests)
      return (
        <p className="py-8 text-sm text-muted-foreground">
          No prices for these models. Switch to Tokens to see volume.
        </p>
      )
    const split = hasCostSeries(history)
    const most = Math.max(0, ...history.buckets.map((bucket) => bucket.cost))
    return (
      <Columns
        size="lg"
        every={labelEvery(history.range, history.buckets.length)}
        scale={zeroAxis(most, 0.01)}
        tick={moneyTick}
        buckets={history.buckets.map((bucket) => ({
          label: bucket.label,
          tip: usageTip(history, bucket, true),
          parts:
            split && bucket.costs
              ? bucket.costs.map((value, i) => ({ value, ink: providerInk(history.providers[i]) }))
              : [{ value: bucket.cost, ink: valueInk }],
        }))}
      />
    )
  }
  const most = Math.max(0, ...history.buckets.map((bucket) => bucket.tokens.reduce((sum, n) => sum + n, 0)))
  if (history.range === "today") {
    return (
      <Lines
        size="lg"
        stacked
        labels={history.buckets.map((bucket) => bucket.label)}
        tips={history.buckets.map((bucket) => usageTip(history, bucket, false))}
        series={history.providers.map((provider, i) => ({
          ink: providerInk(provider),
          values: history.buckets.map((bucket) => bucket.tokens[i] ?? 0),
        }))}
        scale={zeroAxis(most, 1)}
        tick={tokensTick}
        every={labelEvery(history.range, history.buckets.length)}
      />
    )
  }
  return (
    <Columns
      size="lg"
      every={labelEvery(history.range, history.buckets.length)}
      scale={zeroAxis(most, 1)}
      tick={tokensTick}
      buckets={history.buckets.map((bucket) => ({
        label: bucket.label,
        tip: usageTip(history, bucket, false),
        parts: bucket.tokens.map((value, i) => ({
          value,
          ink: providerInk(history.providers[i]),
        })),
      }))}
    />
  )
}

function UsageBody({
  history,
  range,
  metric,
  select,
}: {
  readonly history: History
  readonly range: HistoryRange
  readonly metric: UsageMetric
  readonly select: (metric: UsageMetric) => void
}) {
  return (
    <>
      <UsageTrend history={history} range={range} metric={metric} select={select} />
      {history.daily !== undefined && (
        <>
          <FeesReturned history={history} daily={history.daily} />
          <Outlook history={history} daily={history.daily} />
          <Rates daily={history.daily} />
          <Records history={history} daily={history.daily} metric={metric} />
        </>
      )}
      <RouteValues history={history} />
      <PlanComparison history={history} />
      <Distribution title="Models" rows={modelRows(history, metric)} metric={metric} />
      <ChartPanel title="Token mix">
        <TokenMix history={history} />
      </ChartPanel>
      <Distribution title="Agents" rows={agentRows(history, metric)} metric={metric} />
      <Machines range={range} />
      {range !== "today" && (
        <ChartPanel title="Answered client requests by weekday">
          <Heatmap activity={history.activity} />
        </ChartPanel>
      )}
      <Section title="Accounts">
        <AccountsTable history={history} />
      </Section>
    </>
  )
}

export function QuotaHistoryPage() {
  return (
    <WithHistory allowEmpty>
      {(history) => (
        <Section title="Unused subscription quota">
          <LeftOnTheTable history={history} />
        </Section>
      )}
    </WithHistory>
  )
}

function PerformanceBody({ history, range }: { readonly history: History; readonly range: HistoryRange }) {
  const every = labelEvery(range, history.buckets.length)
  const labels = history.buckets.map((b) => b.label)
  const cached = history.buckets.map((b) => (b.cached === undefined ? undefined : b.cached * 100))
  const slowest = Math.max(0, ...history.buckets.map((b) => (b.firstByte?.[1] ?? 0) / 1000))
  const byteAxis = zeroAxis(slowest, 0.1)
  const step = (byteAxis.top - byteAxis.bottom) / (byteAxis.ticks - 1)
  const speeds = speedRows(history)
  const reliabilityMost = Math.max(0, ...history.buckets.map((b) => Math.max(b.rescued, b.failed)))
  return (
    <>
      <Stats stats={performanceStats(history)} />
      {history.unplaced > 0 && (
        <p className="text-sm text-warning">
          {history.unplaced.toLocaleString()} of {history.total.failed.toLocaleString()} failures never reached an
          account.
        </p>
      )}
      <Pair>
        <ChartPanel
          title="Reliability"
          legend={
            <Legend
              items={[
                { ink: "activity", title: "Saved by failover" },
                { ink: requestInks.failed, title: "Failed" },
              ]}
            />
          }
        >
          <p className="mb-2 text-right text-xs text-muted-foreground">{inProgress(history)}</p>
          <Columns
            size="sm"
            grouped
            every={every}
            scale={zeroAxis(reliabilityMost, 1)}
            tick={countTick}
            buckets={history.buckets.map((bucket) => ({
              label: bucket.label,
              tip: reliabilityTip(bucket),
              parts: [
                { value: bucket.rescued, ink: "activity" },
                { value: bucket.failed, ink: "bad" },
              ],
            }))}
          />
        </ChartPanel>
        <ChartPanel title="Input from cache">
          <Lines
            labels={labels}
            every={every}
            scale={cacheAxis(cached.flatMap((v) => (v === undefined ? [] : [v])))}
            tick={percentTick}
            tips={history.buckets.map(cacheTip)}
            series={[{ ink: "chart-4", values: cached }]}
          />
        </ChartPanel>
      </Pair>
      <Pair>
        <ChartPanel title="Output speed">
          {speeds.length === 0 ? (
            <span className="text-xs text-muted-foreground">No answers long enough to time yet.</span>
          ) : (
            <div className="@container flex flex-col gap-2.5">
              {speeds.map((row) => (
                <div key={`${row.providerId}:${row.model}`} className="flex items-center gap-3 text-xs">
                  <ProviderMark provider={row.providerId} />
                  <span className="w-28 shrink-0 @sm:w-40">
                    <span className="block truncate font-mono">{row.model}</span>
                    <span className="block truncate text-muted-foreground">{row.provider}</span>
                  </span>
                  <span className="min-w-0 flex-1">
                    <Share fraction={row.fraction} ink={providerInk(row.providerId)} />
                  </span>
                  <span className="w-16 shrink-0 text-right tabular-nums">{row.speed}</span>
                </div>
              ))}
            </div>
          )}
        </ChartPanel>
        <ChartPanel
          title="Time to first response"
          legend={
            <Legend
              items={[
                { ink: "meter", title: "Median" },
                { ink: "chart-3", title: "Slowest 5%" },
              ]}
            />
          }
        >
          <Lines
            labels={labels}
            every={every}
            scale={byteAxis}
            tick={secondsTick(step)}
            tips={history.buckets.map(firstByteTip)}
            series={[
              {
                ink: "chart-3",
                values: history.buckets.map((b) => (b.firstByte === undefined ? undefined : b.firstByte[1] / 1000)),
              },
              {
                ink: "meter",
                values: history.buckets.map((b) => (b.firstByte === undefined ? undefined : b.firstByte[0] / 1000)),
              },
            ]}
          />
        </ChartPanel>
      </Pair>
    </>
  )
}

function PerformanceHealth() {
  const groups = useAtomValue(groupsAtom).filter((group) => group.subscription)
  return (
    <Section title="Request health">
      <Pair>
        {groups.length > 0 && <HealthCard groups={groups} />}
        <RecentFailures />
      </Pair>
    </Section>
  )
}

export function AnalyticsPage({ performance }: { readonly performance: boolean }) {
  const [metric, select] = useState<UsageMetric>("tokens")
  return (
    <>
      <WithHistory allowEmpty={!performance}>
        {(history, range) =>
          performance ? (
            <PerformanceBody history={history} range={range} />
          ) : isQuiet(history) ? (
            <>
              <Quiet title="No requests recorded in this range" />
              <PlanComparison history={history} />
            </>
          ) : (
            <UsageBody history={history} range={range} metric={metric} select={select} />
          )
        }
      </WithHistory>
      {performance && <PerformanceHealth />}
    </>
  )
}
