// The hand-drawn charts in a browser: a frame lays out its plot from its
// measured size, draws a column per part and a line per series, and shows
// the tooltip of the bucket under the pointer or picked with the arrow keys.
import { browser, useBrowser } from "./support/dom.ts"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { act } from "react"
import { createRoot, type Root } from "react-dom/client"
import { Columns, Lines } from "../src/components/charts.tsx"
import { countTick, zeroAxis } from "../src/view/charts.ts"

useBrowser()

const size = { width: 400, height: 200 }
const box = () => ({ x: 0, y: 0, top: 0, left: 0, right: size.width, bottom: size.height, ...size })
let measure: typeof HTMLElement.prototype.getBoundingClientRect
let measureSvg: typeof SVGElement.prototype.getBoundingClientRect
let container: HTMLElement
let root: Root | undefined

beforeEach(() => {
  // happy-dom lays nothing out, so every box measures 400×200 at the page's corner.
  measure = HTMLElement.prototype.getBoundingClientRect
  measureSvg = SVGElement.prototype.getBoundingClientRect
  HTMLElement.prototype.getBoundingClientRect = () => ({ ...box(), toJSON: box })
  SVGElement.prototype.getBoundingClientRect = () => ({ ...box(), toJSON: box })
  container = browser.document.createElement("div")
  browser.document.body.append(container)
})

afterEach(async () => {
  await act(async () => root?.unmount())
  root = undefined
  container.remove()
  HTMLElement.prototype.getBoundingClientRect = measure
  SVGElement.prototype.getBoundingClientRect = measureSvg
})

const render = async (node: React.ReactNode) => {
  await act(async () => {
    root = createRoot(container)
    root.render(node)
  })
  const svg = container.querySelector("svg")
  if (svg === null) throw new Error("no chart drawn")
  return svg
}

const buckets = ["Mon", "Tue", "Wed"].map((label, i) => ({
  label,
  tip: `${label}\n${i + 1} answered`,
  parts: [
    { value: i + 1, ink: "activity" as const },
    { value: i, ink: "bad" as const },
  ],
}))

const tip = () => container.querySelector(".whitespace-pre-line")?.textContent ?? null

describe("charts", () => {
  test("columns stack their parts, label their axes, and show the tooltip under the pointer", async () => {
    const svg = await render(<Columns buckets={buckets} scale={zeroAxis(5, 1)} tick={countTick} every={1} />)
    const labels = [...svg.querySelectorAll("text")].map((text) => text.textContent)
    for (const label of ["Mon", "Tue", "Wed", "0", "5"]) expect(labels).toContain(label)
    // Mon's failed part is zero, so five parts draw (one series' patterns are in <defs>).
    expect(svg.querySelectorAll(":scope > g > g").length).toBe(5)
    expect(tip()).toBeNull()

    // The plot runs from x 44 to 380; the last bucket's middle is near 324.
    await act(async () => {
      svg.dispatchEvent(new PointerEvent("pointermove", { clientX: 330, clientY: 80, bubbles: true }))
    })
    expect(tip()).toBe("Wed\n3 answered")
    await act(async () => {
      // React hears a pointer leaving as it moving out to something outside.
      svg.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: browser.document.body }))
    })
    expect(tip()).toBeNull()
  })

  test("the arrow keys step the tooltip through the buckets", async () => {
    const svg = await render(<Columns buckets={buckets} scale={zeroAxis(5, 1)} tick={countTick} every={1} />)
    const key = (name: string) =>
      act(async () => {
        svg.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true }))
      })
    await key("ArrowRight")
    expect(tip()).toBe("Mon\n1 answered")
    await key("ArrowRight")
    await key("ArrowRight")
    await key("ArrowRight")
    expect(tip()).toBe("Wed\n3 answered")
    await key("ArrowLeft")
    expect(tip()).toBe("Tue\n2 answered")
  })

  test("a tap shows its bucket's tooltip, which stays when the finger lifts, and new data drops it", async () => {
    const svg = await render(<Columns buckets={buckets} scale={zeroAxis(5, 1)} tick={countTick} every={1} />)
    await act(async () => {
      svg.dispatchEvent(
        new PointerEvent("pointerdown", { clientX: 330, clientY: 80, bubbles: true, pointerType: "touch" }),
      )
    })
    expect(tip()).toBe("Wed\n3 answered")
    await act(async () => {
      svg.dispatchEvent(
        new PointerEvent("pointerout", { bubbles: true, pointerType: "touch", relatedTarget: browser.document.body }),
      )
    })
    expect(tip()).toBe("Wed\n3 answered")
    await act(async () => {
      root?.render(<Columns buckets={buckets.slice(0, 2)} scale={zeroAxis(5, 1)} tick={countTick} every={1} />)
    })
    expect(tip()).toBeNull()
  })

  test("a chart with no buckets is no tab stop", async () => {
    const svg = await render(<Columns buckets={[]} scale={zeroAxis(5, 1)} tick={countTick} every={1} />)
    expect(svg.getAttribute("tabindex")).toBe("-1")
  })

  test("a line breaks at a gap and marks a lone value with a dot", async () => {
    const svg = await render(
      <Lines
        labels={["a", "b", "c", "d", "e"]}
        tips={["a", "b", "c", "d", "e"]}
        series={[{ ink: "chart-1", values: [1, 2, undefined, 3, undefined] }]}
        scale={zeroAxis(3, 1)}
        tick={countTick}
        every={1}
      />,
    )
    // One run of two values draws a line and its fill; the lone 3 is a dot.
    expect(svg.querySelectorAll("path[stroke]").length).toBe(1)
    expect(svg.querySelectorAll("path[fill^='url']").length).toBe(1)
    expect(svg.querySelectorAll("circle").length).toBe(1)
  })
})
