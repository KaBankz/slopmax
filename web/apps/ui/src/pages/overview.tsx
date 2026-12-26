// Reset opportunities, account readiness, and subscription limits.
import { useAtomSet, useAtomValue } from "@effect/atom-react"
import { conditionTone, type Report, SubscriptionId } from "@slopmax/client"
import { conditionText } from "@slopmax/client/format"
import { DateTime, Duration, Option, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"
import { ArrowDown, ArrowUpCircle, ChevronRight, Gauge, Plus, Radio, Users } from "lucide-react"
import {
  askNotifications,
  attentionAtom,
  canChangeAtom,
  copy,
  go,
  groupsAtom,
  nowAtom,
  openCreditsAtom,
  openExternal,
  permissionAtom,
  pollOffAtom,
  settingsAtom,
  shownReportAtom,
  signIn,
  zone,
} from "../atoms.ts"
import { Dot, Empty, Label, Panel, PoolBalance, RemainingMeter, Section } from "../components/parts.tsx"
import { CreditPool } from "../components/credit-pool.tsx"
import { ProviderMark } from "../components/provider-mark.tsx"
import { QuotaBoard } from "../components/quota-board.tsx"
import { Alert, AlertTitle } from "../components/ui/alert.tsx"
import { Badge } from "../components/ui/badge.tsx"
import { Button, ButtonLink } from "../components/ui/button.tsx"
import { Item, ItemActions, ItemContent, ItemMedia } from "../components/ui/item.tsx"
import { type Attention, standing } from "../view/attention.ts"
import { type Group, type Row, nextAccountBack, resetsLeft } from "../view/groups.ts"
import { pageHash, Pages } from "../view/pages.ts"
import { quotaLeft } from "../view/quota.ts"
import { limitsNotRead, releaseNotes, resetCount, strategyTitle, updated } from "../view/words.ts"

/** A newer slopmax, with the command that updates this install and its release notes. */
function UpdateBanner({ report }: { readonly report: Report }) {
  const copyText = useAtomSet(copy)
  const open = useAtomSet(openExternal)
  const update = report.update
  if (update === undefined) return null
  return (
    <Alert>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <AlertTitle>
            <span className="flex items-center gap-2">
              <ArrowUpCircle aria-hidden className="size-4 shrink-0" />
              slopmax {update.version} is out
            </span>
          </AlertTitle>
          <code className="text-xs text-muted-foreground wrap-anywhere select-text">{update.command}</code>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button variant="ghost" size="sm" onClick={() => open(releaseNotes(update.version))}>
            What's new
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() =>
              copyText({
                text: update.command,
                said: "Copied the update command.",
              })
            }
          >
            Copy command
          </Button>
        </div>
      </div>
    </Alert>
  )
}

function Standing({ report }: { readonly report: Report }) {
  const now = useAtomValue(nowAtom)
  const settings = useAtomValue(settingsAtom)
  const stand = standing(report)
  const strategy = strategyTitle(
    Option.match(AsyncResult.value(settings), {
      onNone: () => report.strategy,
      onSome: (view) => view.settings.strategy,
    }),
  )
  const age = Duration.toSeconds(DateTime.distance(report.generatedAt, now))
  const back = nextAccountBack(report.accounts, now, zone)
  const banked = report.accounts.reduce((sum, account) => sum + resetsLeft(account, now), 0)
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 text-xs text-muted-foreground tabular-nums">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
        <span className="flex items-center gap-2 text-sm font-semibold text-foreground">
          <Dot tone={stand.tone} />
          {stand.headline}
        </span>
        {stand.detail !== undefined && <span>{stand.detail}</span>}
        {back !== undefined && <span>Next account back in {back.countdown}</span>}
        {banked > 0 && <span>{resetCount(banked)} held</span>}
      </div>
      <div className="flex items-center gap-4">
        <span>{updated(age)}</span>
        <ButtonLink
          variant="link"
          size="xs"
          href={pageHash(Pages.settings)}
          aria-label={`Routing / ${strategy}, open settings`}
        >
          {strategy}
          <ChevronRight aria-hidden data-icon="inline-end" />
        </ButtonLink>
      </div>
    </div>
  )
}

export function AlertJump() {
  const items = useAtomValue(attentionAtom)
  if (items.length === 0) return null
  return (
    <Button
      size="sm"
      variant="ghost"
      onClick={() => {
        const heading = document.getElementById("quota-attention")
        heading?.scrollIntoView({ block: "start" })
        heading?.focus({ preventScroll: true })
      }}
    >
      <Dot tone={items.some((i) => i.tone === "bad") ? "bad" : "warn"} />
      {items.length} {items.length === 1 ? "alert" : "alerts"}
      <ArrowDown aria-hidden data-icon="inline-end" />
    </Button>
  )
}

function NotifyMe({ report }: { readonly report: Report }) {
  const permission = useAtomValue(permissionAtom)
  const ask = useAtomSet(askNotifications)
  const undecided = AsyncResult.getOrElse(permission, () => "unsupported") === "default"
  if (!undecided || report.nudges.length === 0) return null
  return (
    <Button variant="outline" size="sm" onClick={() => ask()}>
      Notify me
    </Button>
  )
}

const isSubscription = Schema.is(SubscriptionId)

/** A row of Needs attention, with what can be done about it. */
function AttentionRow({ item }: { readonly item: Attention }) {
  const start = useAtomSet(signIn)
  const openCredits = useAtomSet(openCreditsAtom)
  const canChange = useAtomValue(canChangeAtom)
  const show = () => go(Pages.provider(item.provider, item.account))
  const provider = item.provider
  const report = Option.getOrUndefined(useAtomValue(shownReportAtom))
  const name = report?.accounts.find((account) => account.id === item.account)?.name
  return (
    <div className="border-t first:border-t-0">
      <Item className="items-start">
        <ItemMedia className="mt-2">
          <Dot tone={item.tone} />
        </ItemMedia>
        <ItemContent className="min-w-0 basis-44">
          <p>{item.text}</p>
        </ItemContent>
        <ItemActions>
          {item.remedy === "sign-in" && isSubscription(provider) ? (
            <Button
              variant="outline"
              size="sm"
              disabled={!canChange}
              aria-label={name === undefined ? undefined : `Sign in again to ${name}`}
              onClick={() => start({ provider })}
            >
              Sign in again
            </Button>
          ) : item.remedy === "redeem" ? (
            <Button
              variant="outline"
              size="sm"
              aria-label={name === undefined ? undefined : `Redeem reset for ${name}`}
              onClick={() => {
                openCredits(Option.some(item.account))
                show()
              }}
            >
              Redeem reset
            </Button>
          ) : (
            <ButtonLink variant="outline" size="sm" href={pageHash(Pages.provider(item.provider, item.account))}>
              View account
            </ButtonLink>
          )}
        </ItemActions>
      </Item>
    </div>
  )
}

function AccountBalance({ row, group, index }: { readonly row: Row; readonly group: Group; readonly index: number }) {
  const gauge = row.gauges[index]
  const title = group.columns[index]
  const balance = gauge && quotaLeft(gauge.fraction)
  return (
    <div className="quota-cell min-w-0 text-xs text-muted-foreground tabular-nums">
      <span className="window-name">{title}</span>
      {gauge === undefined || balance === undefined || row.disabled || row.signedOut ? (
        <span className="flex items-center gap-2">
          —<span className="sr-only">No current reading</span>
        </span>
      ) : (
        <div className="flex min-w-0 flex-1 flex-col gap-1.5">
          <div className="flex flex-wrap items-center justify-between gap-x-2">
            <span
              data-tone={gauge.tone}
              className="font-semibold text-foreground data-[tone=bad]:text-destructive data-[tone=warn]:text-warning"
            >
              {balance} left
            </span>
            {gauge.resetsIn !== undefined ? (
              <span title={gauge.resetsAt}>Resets in {gauge.resetsIn}</span>
            ) : gauge.fraction > 0 ? (
              <span>Reset time unavailable</span>
            ) : null}
          </div>
          <div data-faded={row.faded[index] || undefined} className="data-faded:opacity-50">
            <RemainingMeter used={gauge.fraction} tone={gauge.tone} />
          </div>
        </div>
      )}
    </div>
  )
}

function AccountIdentity({ row }: { readonly row: Row }) {
  const now = useAtomValue(nowAtom)
  return (
    <div className="min-w-0">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-sm font-semibold wrap-anywhere">
        {row.name}
        {row.next && (
          <span className="inline-flex items-center gap-1 text-xs font-medium text-primary">
            <span aria-hidden>→</span> Next
          </span>
        )}
      </div>
      <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
        <Label tone={conditionTone(row.account.condition)} text={conditionText(row.account.condition, now)} wrap />
        {row.account.pinned && !row.disabled && <span>Pinned</span>}
        {row.plan !== "" && <span>{row.plan}</span>}
      </div>
    </div>
  )
}

function PoolBlock({ group }: { readonly group: Group }) {
  const pollOff = useAtomValue(pollOffAtom)
  const held = group.working - group.ready
  // A provider's own windows determine its layout. The full model list is on its account page.
  const columns = group.slots
    .slice(0, 3)
    .map((slot) => group.overview.find((w) => w.slot.span === slot.span && w.slot.model === slot.model))
  // One account usually is the whole pool. Preserve the comparison when
  // the proxy reports a different balance or a reset is still pending.
  const only = group.rows.length === 1 && group.working === 1 ? group.rows[0] : undefined
  const single =
    only !== undefined &&
    columns.every(
      (entry, index) =>
        entry !== undefined &&
        !entry.pending &&
        entry.gauge.fraction === only.gauges[index]?.fraction &&
        entry.gauge.resetsAt === only.gauges[index]?.resetsAt,
    )
      ? only
      : undefined
  const scoped = group.slots.some((slot) => slot.model !== undefined)
  const link = pageHash(Pages.provider(group.provider))
  return (
    <section aria-label={`${group.title} quota`} className="quota-group" data-windows={columns.length}>
      <div className="quota-grid quota-pool">
        <div className="quota-identity min-w-0">
          <h3>
            <a
              href={link}
              aria-label={`Accounts for ${group.title}`}
              className="inline-flex items-center gap-2 rounded-sm text-xl font-semibold tracking-tight hover:text-primary focus-visible:outline-2 focus-visible:outline-ring"
            >
              <ProviderMark provider={group.provider} />
              {group.title}
              <ChevronRight aria-hidden className="size-4 text-muted-foreground" />
            </a>
          </h3>
          {single !== undefined ? (
            <a
              href={pageHash(Pages.provider(group.provider, single.id))}
              className="quota-account rounded-sm hover:text-primary focus-visible:outline-2 focus-visible:outline-ring"
            >
              <AccountIdentity row={single} />
            </a>
          ) : (
            <>
              <span className="text-sm font-medium">
                {group.enabled === 0
                  ? "All turned off"
                  : group.ready === 0
                    ? "None ready"
                    : `${group.ready} of ${group.enabled} ready`}
              </span>
              {group.working < 2 && (
                <p className="text-xs text-muted-foreground">
                  {group.working === 0 ? "No accounts in rotation" : "One account in pool"}
                </p>
              )}
              {held > 0 && <span className="text-xs text-warning">Includes {held} limited</span>}
            </>
          )}
        </div>
        {columns.map((entry, index) => {
          const title = group.columns[index]
          return entry === undefined ? (
            <div key={title} className="flex flex-col gap-2 text-xs text-muted-foreground">
              {title}
              <span>—</span>
            </div>
          ) : (
            <PoolBalance key={title} window={entry} />
          )
        })}
      </div>
      {group.unread && <p className="px-4 py-3 text-xs text-muted-foreground">{limitsNotRead(pollOff)}</p>}
      <CreditPool group={group} />
      {single === undefined &&
        group.rows.map((row) => (
          <a
            key={row.id}
            href={pageHash(Pages.provider(group.provider, row.id))}
            className="quota-grid quota-account group min-w-0 border-t hover:bg-accent/50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
          >
            <AccountIdentity row={row} />
            {columns.map((_, index) => (
              <AccountBalance key={group.columns[index]} row={row} group={group} index={index} />
            ))}
            <ChevronRight aria-hidden className="quota-chevron size-4 text-muted-foreground group-hover:text-primary" />
          </a>
        ))}
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-t px-4 py-2.5 text-xs text-muted-foreground">
        <Label tone={group.next.tone} text={group.next.text} raw wrap />
        {scoped && (
          <ButtonLink variant="link" size="xs" href={link}>
            Model limits
            <ChevronRight aria-hidden data-icon="inline-end" />
          </ButtonLink>
        )}
      </div>
    </section>
  )
}

export function OverviewPage() {
  const shown = useAtomValue(shownReportAtom)
  const items = useAtomValue(attentionAtom)
  const all = useAtomValue(groupsAtom)
  if (Option.isNone(shown)) {
    return (
      <Empty icon={Radio} title="Looking for the proxy…" detail="slopmax shows your accounts as soon as it answers." />
    )
  }
  const report = shown.value
  if (report.accounts.length === 0) {
    return (
      <Empty
        icon={Users}
        title="No accounts yet"
        detail="Sign in, import an agent login, or add an API key to get started."
      >
        <ButtonLink href={pageHash(Pages.addAccount)}>
          <Plus />
          Add account
        </ButtonLink>
      </Empty>
    )
  }
  // A subscription shows even before its limits are read, so a new sign-in appears at once.
  const pools = all.filter((group) => group.subscription)
  const keys = all.filter((group) => !group.subscription).reduce((sum, group) => sum + group.rows.length, 0)
  return (
    <>
      <div className="flex min-w-0 flex-col gap-4">
        <Standing report={report} />
        {pools.length > 0 ? (
          <div className="flex min-w-0 flex-col gap-5">
            <h2 className="sr-only">Subscription limits</h2>
            {pools.map((group) => (
              <PoolBlock key={group.provider} group={group} />
            ))}
            {keys > 0 && (
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                <span>Subscription quota is separate from metered usage.</span>
                <ButtonLink variant="link" size="sm" href={pageHash(Pages.accounts)}>
                  API keys and endpoints ({keys})<ChevronRight aria-hidden data-icon="inline-end" />
                </ButtonLink>
              </div>
            )}
          </div>
        ) : (
          <Empty
            icon={Gauge}
            title="No subscription quota to track"
            detail="Quota windows appear when you connect a subscription. Usage for API keys and compatible endpoints appears in Analytics."
          >
            <div className="flex flex-wrap justify-center gap-2">
              <ButtonLink variant="outline" href={pageHash(Pages.accounts)}>
                View accounts
              </ButtonLink>
              <ButtonLink href={pageHash(Pages.usage)}>View usage</ButtonLink>
            </div>
          </Empty>
        )}
      </div>
      <div className="grid min-w-0 items-start gap-6 @4xl:grid-cols-[minmax(0,2.5fr)_minmax(17rem,1fr)] @4xl:gap-8">
        {pools.length > 0 && <QuotaBoard report={report} />}
        {items.length > 0 && (
          <Section
            title="Needs attention"
            headingId="quota-attention"
            trailing={
              <span className="flex items-center gap-2">
                <Badge variant="secondary">{items.length}</Badge>
                <NotifyMe report={report} />
              </span>
            }
          >
            <Panel>
              {items.map((item, i) => (
                <AttentionRow key={`${item.account}-${item.remedy}-${i}`} item={item} />
              ))}
            </Panel>
          </Section>
        )}
      </div>
      <UpdateBanner report={report} />
    </>
  )
}
