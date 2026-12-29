// The geometry of an outcome's trend (TrendChart.tsx): one line over time, a dashed line for
// the target, a few quiet ticks. Pure, so one point, flat data and ninety points can be tested
// without a browser.

import { metBy, outcomeValue, type HiveOutcome, type OutcomePoint } from "../../../lib/model/hive-outcome";

export interface TrendBox {
  width: number;
  height: number;
}
/** Room around the plot: ticks on the left, dates below, half a dot elsewhere. */
export const TREND_PAD = { top: 10, right: 8, bottom: 20, left: 8 } as const;

export interface Trend {
  dots: { x: number; y: number; point: OutcomePoint }[];
  /** The polyline's `points`; "" with fewer than two. */
  line: string;
  targetY?: number;
  ticks: { y: number; value: number }[];
  /** The values at the plot's bottom and top. */
  range: [low: number, high: number];
}

/** 1, 2, 2.5 or 5 times a power of ten, at least `raw`. */
function niceStep(raw: number): number {
  const power = 10 ** Math.floor(Math.log10(raw));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * power >= raw) return m * power;
  return 10 * power;
}

/** The values the plot spans: every point and the target, with air, and flat data in the middle. */
export function valueRange(values: readonly number[]): [number, number] {
  const low = Math.min(...values);
  const high = Math.max(...values);
  const span = high - low;
  // Flat data has no height of its own: a tenth of its size, or 1 around zero.
  const air = span > 0 ? span * 0.12 : Math.max(Math.abs(high) * 0.1, low === 0 ? 1 : 0);
  // Numbers that are never negative don't get an axis below zero.
  return [low >= 0 ? Math.max(0, low - air) : low - air, high + air];
}

export function trendOf(o: Pick<HiveOutcome, "points" | "target">, box: TrendBox, left: number = TREND_PAD.left): Trend | undefined {
  const { points, target } = o;
  if (points.length === 0) return undefined;
  const [low, high] = valueRange([...points.map((p) => p.value), ...(target !== undefined ? [target] : [])]);
  const plotW = Math.max(1, box.width - left - TREND_PAD.right);
  const plotH = Math.max(1, box.height - TREND_PAD.top - TREND_PAD.bottom);
  const first = Math.min(...points.map((p) => p.at));
  const last = Math.max(...points.map((p) => p.at));
  const round = (n: number) => Math.round(n * 10) / 10;
  // One moment, or all at one: in the middle.
  const x = (at: number) => round(left + (last > first ? ((at - first) / (last - first)) * plotW : plotW / 2));
  const y = (value: number) => round(TREND_PAD.top + (high > low ? (1 - (value - low) / (high - low)) * plotH : plotH / 2));
  const dots = points.map((point) => ({ x: x(point.at), y: y(point.value), point }));
  const ticks: Trend["ticks"] = [];
  const step = niceStep((high - low) / 3);
  if (Number.isFinite(step) && step > 0) {
    for (let n = Math.ceil(low / step), guard = 0; n * step <= high && guard < 6; n++, guard++) ticks.push({ y: y(n * step), value: n * step });
  }
  return {
    dots,
    line: dots.length > 1 ? dots.map((d) => `${d.x},${d.y}`).join(" ") : "",
    ...(target !== undefined ? { targetY: y(target) } : {}),
    ticks,
    range: [low, high],
  };
}

export interface LabelSpot {
  x: number;
  y: number;
  end: "start" | "end";
}

/** Where the target's words stand: over or under its line, at the right or the left, the first
 *  place the trend doesn't run through. `wide` is the words' width. */
export function targetLabel(trend: Trend, wide: number, left: number, right: number, height: number): LabelSpot | undefined {
  const at = trend.targetY;
  if (at === undefined) return undefined;
  const over = at - 5;
  const under = at + 13;
  const spots: LabelSpot[] = [];
  for (const end of ["end", "start"] as const) {
    if (over >= 11) spots.push({ x: end === "end" ? right : left, y: over, end });
    if (under <= height - TREND_PAD.bottom) spots.push({ x: end === "end" ? right : left, y: under, end });
  }
  const clear = (s: LabelSpot) => {
    const x0 = (s.end === "end" ? s.x - wide : s.x) - 4;
    const x1 = x0 + wide + 8;
    const hit = (y: number) => y > s.y - 12 && y < s.y + 10;
    if (trend.dots.some((d) => d.x >= x0 && d.x <= x1 && hit(d.y))) return false;
    // The line between two dots, looked at every couple of pixels.
    return !trend.dots.some((b, ix) => {
      const a = trend.dots[ix - 1];
      if (!a || b.x < x0 || a.x > x1 || b.x === a.x) return false;
      for (let x = Math.max(a.x, x0); x <= Math.min(b.x, x1); x += 2) if (hit(a.y + ((x - a.x) / (b.x - a.x)) * (b.y - a.y))) return true;
      return false;
    });
  };
  return spots.find(clear) ?? spots[0];
}

/** The dot nearest to `x`. */
export function nearestDot(trend: Trend, x: number): number {
  let best = 0;
  trend.dots.forEach((d, ix) => {
    if (Math.abs(d.x - x) < Math.abs((trend.dots[best]?.x ?? Infinity) - x)) best = ix;
  });
  return best;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"] as const;
export const shortDay = (at: number): string => `${MONTHS[new Date(at).getMonth()]} ${new Date(at).getDate()}`;

/** When a point was measured: its day, with the hour when it is measured more than once a day. */
export function pointTime(at: number, every: HiveOutcome["every"]): string {
  if (every !== "hour") return shortDay(at);
  const d = new Date(at);
  return `${shortDay(at)}, ${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`;
}

/** The chart in words, for a screen reader. */
export function trendWords(o: Pick<HiveOutcome, "title" | "points" | "target" | "better" | "unit" | "every">): string {
  const n = o.points.length;
  const first = o.points[0];
  const last = o.points[n - 1];
  if (!first || !last) return `${o.title}: not measured yet.`;
  const say = (v: number) => outcomeValue(o, v);
  const target = o.target === undefined ? "No target yet." : `Target ${say(o.target)} ${o.better === "lower" ? "or less" : "or more"}, ${metBy(o, last.value) ? "met" : "not met yet"}.`;
  if (n === 1) return `${o.title}: one measurement, ${say(last.value)} on ${pointTime(last.at, o.every)}. ${target}`;
  const values = o.points.map((p) => p.value);
  return `${o.title}: ${n} measurements, from ${say(first.value)} on ${pointTime(first.at, o.every)} to ${say(last.value)} on ${pointTime(last.at, o.every)}. Lowest ${say(Math.min(...values))}, highest ${say(Math.max(...values))}. ${target}`;
}
