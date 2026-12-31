# Design

The slopmax UI is built on [shadcn/ui](https://ui.shadcn.com): its design
system, its components, and its conventions, with shared Slopmax variants for quota, chart texture, spacing, and focus. It is the web dashboard, served by the daemon at `/slopmax/`;
`src/host.ts` holds what it needs from the browser.

The stack is React 19, Tailwind CSS 4 and shadcn/ui's `base-nova` style, whose
components sit on [Base UI](https://base-ui.com). Run `mise run check` from
`web/` before you call a UI change done.

## Navigation

The sidebar shows Quota and Accounts under Workspace, Analytics and Requests
under Activity, and Connections and Settings under Proxy. It opens as a drawer
on small screens. Desktop width and visibility are saved in UI preferences.
The live status in the footer opens Diagnostics.

Quota opens on current balances by provider, followed by upcoming resets and alerts. Past resets shows the estimated unused
share of subscription fees. Accounts groups providers by billing type and
owns the add-account flow. Analytics shares a date range across Usage and
Performance. In Usage, tokens, answered requests and value at API prices
control the chart and the order of model and agent rows. Paired bars show
each row’s share of tokens and known API value across the whole range. Each
bar uses the same zero to 100% scale. The 30-day view compares usage on
current subscriptions with their monthly fees, including idle accounts.
Monthly pace stays separate as a projection. The 90-day and all-time views
add the subscriptions' API value against their fees so far, averages and
estimates by day, week, month and year, and a calendar of every day with the
records under it. All time alone looks ahead, with the estimate dashed. Connections brings coding agents, client keys, and other machines
onto one page with jump links to each section. Requests keeps the date range
and outcome visible. Account, model, and agent filters open together, and
the request detail sheet leads with the outcome.

Provider and account bookmarks retain their existing addresses. The older
Agents and Access links jump to the relevant section in Connections. Route
changes focus the destination heading, section, or linked account.

## The layers

1. **The theme**, `src/index.css`: built on shadcn's `base-nova` tokens. Tokens in `:root` and `.dark`, mapped to colors in
   `@theme inline`, on Tailwind's default type, spacing and radius scales, with
   `tw-animate-css` and `shadcn/tailwind.css` imported.
2. **shadcn's components**, `src/components/ui/`: added with the CLI and kept
   as close to upstream as possible. A change here is a customization of
   shadcn's component and says so in a comment at the top of the file.
3. **Our compositions**, `src/components/`: small components built only from
   layer 2 (and plain layout elements), for patterns the pages repeat.
4. **Pages**, `src/pages/`: built from layers 2 and 3. A page reaches for a
   shadcn component first, a composition second, and a plain `div` only for
   layout.

## Theme

shadcn's tokens, by shadcn's names: `background`, `foreground`, `card`,
`popover`, `primary`, `secondary`, `muted`, `accent`, `destructive`, `border`,
`input`, `ring`, and `chart-1` … `chart-4`, each with its
`-foreground` where shadcn has one. The colors are slopmax.sh's, by day and at dusk: navy
ink and cobalt on warm paper in light mode, cream ink and peach on midnight
blue in dark. `primary` marks what you can act on and where you are: actions,
links, active navigation. Measurements are blue in both themes, so at dusk
peach never reads as a reading. The larger pool
meters have fine diagonal stripes and the smaller account meters are solid.
Amber (yellow at dusk, clear of the peach) marks low balances and red marks critical ones. The numbers and
labels carry the same information in monochrome.
The main workspace uses open edges and thin rules to group related data.
Controls have a 7 px base radius. Raised surfaces are reserved for standalone
flows and overlays.

Slopmax adds `success` and `warning` tokens for green and amber status colors.
Dedicated provider colors give the token series copper, lime, pink, teal,
cyan, and violet, with deeper shades in light mode. Provider icons and provider-owned
rows use the same inks across date ranges. The blue `activity` token marks
aggregate traffic and single measured series. The neutral `fees` token marks plan fees and estimates drawn against it. Token types use slate. Today shows
stacked hourly areas and longer ranges show stacked daily bars. The totals
beside the token chart sum its plotted buckets.

Charts are drawn as SVG by hand, with no chart library: `ChartFrame` in
`components/ui/chart.tsx` lays out the axes, grid and tooltip, and every
chart draws its series with `ChartArea`, `ChartLine` and `ChartBars` from the
same file. So a change to how charts look is made there once. Both bars and the fills under curves are an
ordered (Bayer) dither in the series' color, after Dither Kit's: 2px cells
lit where the density beats the matrix, solid at the foot and thinning to a
scatter at the top, the unlit cells a faint tint. A bar fades from its
column's top under a soft rounded cap (a stack fades as one column), and the
columns not under the pointer step back. Bars narrower than two dither tiles
use a solid fill, with a small cap for a nonzero top segment below one pixel.
A curve is smooth and 2px over
its fill. A list row's bar is `ChartMeter`, the same dither on its side over
a dotted track, fading over the track's length so short bars stay solid. Dither marks historical
measurements and usage breakdowns, with matching legend swatches. The token
mix uses solid gray shades with text shares. Status dots and the activity
heatmap also use solid fills.

Instrument Sans handles headings, figures, tables and controls.
Use semibold for pool balances. Label the percentage left once per meter. Use regular IBM Plex Mono for literal text
such as model IDs, commands, addresses, and file paths at every width.
The Latin subsets and their OFL licenses ship with the app. Other scripts fall
back to system fonts. Body text is 14 px, supporting text is 13 px, and ledger
columns use tabular figures.

The header and main pane share the same responsive gutters. Charts and
ledger tables use the full workspace. Setup, Connections, Settings and
Diagnostics place section headings beside their controls on wide screens
and stack them on narrow ones.

Change shared colors in the theme and component behavior in the relevant shadcn primitive.
Check both themes for contrast and focus when changing a token.

### Quota

Overview leads with account readiness, then a group per provider. Compare the
5-hour, weekly and 30-day windows in separate columns. Only shared windows
belong here. The provider page adds the model-specific limits. Keep missing
readings empty, show the reported pool alongside its plan weighting, and
identify temporarily limited accounts that still contribute to that pool.
An expired first reset needs a fresh pool reading. A single reset restores
only the affected accounts.

The reset schedule below the balances combines weekly and monthly windows
in the long-window selection and shows 5-hour windows separately. The pace to finish is the remaining percentage points
divided by the hours until the reported reset. The gauge marks even pace,
and matched reset reminders supply estimates of the unused plan fee. Usage shows historical subscription
value from completed resets alongside its price basis. Provider pages show
pool forecasts, model caps, account controls, and short-window constraints.

### State

State reaches the page as a `Tone` from `@slopmax/client` (`good`, `muted`,
`accent`, `warn`, `bad`). Show it with `Dot` and `Label` from
`components/parts.tsx`, meters with `RemainingMeter` (a shadcn `Progress`
with a `tone`), and never with colors picked in place.

## shadcn's components

These are in `src/components/ui/`. Use them as their docs show:

Alert, Badge, Button, ButtonGroup, Card, Collapsible, Dialog, DropdownMenu,
Empty, Field, Input, InputGroup, Item, Label, Progress, RadioGroup,
Select, Separator, Sheet, Sidebar, Skeleton, Sonner (Toaster), Switch, Table,
Textarea, Toggle, ToggleGroup, Tooltip.

Our customizations, each noted at the top of its file:

| Component      | Change                                                                                                                                                                                                                                                                                                        |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `alert`        | a `warning` variant, the destructive variant's shape in the warning color                                                                                                                                                                                                                                     |
| `progress`     | `quota` and `allowance` tones show remaining allowance. `marker` shows the allowance expected at an even pace.                                                                                                                                                                                                |
| `card`         | a hairline for sections, a `flush` size for rows, and a `raised` variant for standalone forms                                                                                                                                                                                                                 |
| `chart`        | not shadcn's Recharts chart but a hand-drawn one: `ChartFrame` (axes, grid, tooltip, arrow keys); series colors are set in its `style`, not an injected `<style>` (the CSP refuses one); `ChartArea`, `ChartLine` and `ChartBars` draw every series in the house look; `ChartMeter` is a list row's bar in it |
| `sonner`       | the theme comes from slopmax's Appearance setting, not next-themes                                                                                                                                                                                                                                            |
| `button`       | a quiet transition and visible keyboard focus                                                                                                                                                                                                                                                                 |
| `item`         | choice rows share the spacing of settings and account rows                                                                                                                                                                                                                                                    |
| `sheet`        | a full-width detail sheet on phones                                                                                                                                                                                                                                                                           |
| `sidebar`      | persisted UI preferences and a labelled navigation trigger                                                                                                                                                                                                                                                    |
| `toggle`       | a filled selection for the active choice                                                                                                                                                                                                                                                                      |
| `toggle-group` | segmented choices on a single inset track                                                                                                                                                                                                                                                                     |

### Adding one

From `web/apps/ui`:

```sh
bunx shadcn add <component>
```

`components.json` sends it to `src/components/ui/`, with `@/` meaning `src/`.
It arrives styled for our theme, since the theme is shadcn's. Don't pass
`--overwrite` for a component listed above, or its customization is lost; to
take an upstream update of one, diff it first (`bunx shadcn add <name> --diff`)
and carry the change over.

## Our compositions

In `src/components/`, each built from shadcn's components:

| File             | What                                                                                                                                                                                                                          |
| ---------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `parts.tsx`      | `Panel` (Card, flush), `Section`, `Row`, `SettingRow` (Item), `Stats` (one Card with `Spark` trends), `Empty`, `Skeleton`, `Failed` (Alert), `Loaded`, `RemainingMeter` and `SegmentedBar` (Progress), `Label`, `Dot`, `Logo` |
| `charts.tsx`     | `Columns`, `Lines`, `TrendChart`, `Growth`, `Spark` (on `ChartFrame`), `Share` (on `ChartMeter`); `Heatmap` and `Calendar` (contribution graphs) and `SplitBar`; `Legend`, `Swatch`                                           |
| `forecast.tsx`   | `PoolForecast` (Card, Segmented, TrendChart, figures in the CardFooter), `ResetLanes` (Card, account timeline and expandable reset times), `HealthStrip` (a status strip with a visible summary)                              |
| `navigation.tsx` | The sidebar, contextual page links, and the Diagnostics status link. Uses shadcn ButtonLink variants.                                                                                                                         |
| `tip.tsx`        | `Tip`, a Tooltip on one control in a line                                                                                                                                                                                     |
| `health.tsx`     | the Performance page's `HealthCard` (Card, a HealthStrip per account) and `RecentFailures` (Card, CardAction to the Requests page)                                                                                            |
| `pick.tsx`       | `Pick`, a small Select of a few choices or "any", for filters                                                                                                                                                                 |
| `segmented.tsx`  | `Segmented`, a ToggleGroup that always keeps one choice                                                                                                                                                                       |
| `choices.tsx`    | `Choices`, a RadioGroup of described choices on Item rows                                                                                                                                                                     |
| `stepper.tsx`    | `Stepper`, less and more around a value (ButtonGroup)                                                                                                                                                                         |
| `ask.tsx`        | the app's one confirm-or-prompt Dialog, opened with `ask(…)`                                                                                                                                                                  |
| `toasts.tsx`     | hands the toasts atom's entries to Sonner                                                                                                                                                                                     |
| `sign-in.tsx`    | the sign-in Card above every page while a sign-in is under way                                                                                                                                                                |

A new pattern that two pages share becomes a composition here, built the same
way. Every file opens with a comment saying what it is.

## Rules

`oxlint` with shadcn's own linter (`@shadcn/lint`) and
`eslint-plugin-better-tailwindcss` checks these in `src/**/*.tsx`:

| Rule                                        | What it means here                                                                                                                                     |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `shadcn/no-raw-colors`                      | Theme tokens only: no `bg-pink-500`, hex, `white` or `black`                                                                                           |
| `shadcn/no-restyle`                         | Outside `components/ui/`, pass a shadcn component layout classes only (`CardTitle` may also take type). Use its variants and sizes, or a plain wrapper |
| `shadcn/no-arbitrary-values`                | No `p-[13px]`; use the scale                                                                                                                           |
| `shadcn/require-static-classes`             | Static class strings on components                                                                                                                     |
| `shadcn/no-inline-styles`                   | No `style`, except setting CSS custom properties read by static classes (`style={{ "--h": … }}` with `h-(--h)`)                                        |
| `shadcn/no-unknown-classes`                 | Only classes this Tailwind can generate                                                                                                                |
| `better-tailwindcss/no-conflicting-classes` | No `p-2 p-4`                                                                                                                                           |

In `components/ui/` these are off, along with our stricter TypeScript rules,
so shadcn's code stays as upstream wrote it. Don't silence a rule elsewhere
with `oxlint-disable`; if a page needs what a component can't do, add a
variant to the component (and note it above).

**The content security policy.** The daemon allows only the page's own
scripts, styles, fonts and API, plus one inline stylesheet by its hash:
Sonner's. A library that injects `<style>` tags at run time works under
`bun dev.ts` and breaks in the real dashboard, so check before adding one.
`test/csp.test.ts` fails when a Sonner upgrade changes its stylesheet; update
the hash in `crates/slopmax-daemon/src/proxy/ui.rs` when it does.

**Size** is measured and recorded in `package.json`. Note the new figure there
when a dependency moves it.

## Words

The UI's sentences come from pure functions in `src/view/` (`words.ts` for
most), so tests read them as people will. Say what happened and what to do,
in plain words: "slopmax is not answering. Is it running? Start it with
slopmax proxy start." Never show a request's method and address. Times give both
the countdown and the clock time: "Resets in 51m46s · 02:18".

## Provider marks

Provider marks identify the corresponding service. The dashboard bundles the
original artwork and uses separate colors for chart series:

- Claude Spark and the Anthropic symbol come from the
  [Anthropic press kit](https://www.anthropic.com/press-kit).
- The ChatGPT mark comes from [ChatGPT](https://chatgpt.com/).
  The black and white OpenAI Blossom comes from the [OpenAI logo kit](https://openai.com/brand/).
- Grok uses the mark from [Grok’s site](https://grok.com/).
  The xAI API uses the mark in the [provider’s API documentation](https://docs.x.ai/overview).
  The SVGs preserve the providers’ path geometry. Monochrome marks ship with
  explicit light and dark variants that follow the dashboard setting.

The marks belong to their respective owners.
