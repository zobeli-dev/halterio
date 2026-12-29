// An outcome's trend (H20): inline SVG, no library. One series, so no legend: the card's title
// names it. The line is the app's "in progress" colour, the target a dashed line that says
// what it is; text keeps the text colours. A pointer reads any point; everyone else has the
// chart in words and the numbers under it.

import { useLayoutEffect, useRef, useState } from "react";
import { formatValue, outcomeValue, targetWords, type HiveOutcome } from "../../../lib/model/hive-outcome";
import { nearestDot, pointTime, shortDay, targetLabel, trendOf, trendWords } from "./trend";

const HEIGHT = 132;

export function TrendChart({ outcome }: { outcome: HiveOutcome }) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(320);
  const [over, setOver] = useState<number | undefined>(undefined);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const read = () => setWidth(Math.max(120, Math.floor(el.clientWidth)));
    read();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // The ticks' own width, at about 6.2px a character of 11px text.
  const draft = trendOf(outcome, { width, height: HEIGHT });
  if (!draft) return null;
  const gutter = Math.min(72, Math.max(...draft.ticks.map((t) => formatValue(t.value).length), 1) * 6.2 + 14);
  const trend = trendOf(outcome, { width, height: HEIGHT }, gutter) ?? draft;
  const { dots, line, ticks, targetY } = trend;
  const first = dots[0]!;
  const last = dots[dots.length - 1]!;
  const shown = over !== undefined ? dots[Math.min(over, dots.length - 1)] : undefined;
  const right = width - 8;
  const plotBottom = HEIGHT - 20;
  const label = targetLabel(trend, (targetWords(outcome) ?? "").length * 6.2, gutter, right, HEIGHT);
  return (
    <div className="oc-chart" ref={box}>
      <svg
        role="img"
        aria-label={trendWords(outcome)}
        width={width}
        height={HEIGHT}
        viewBox={`0 0 ${width} ${HEIGHT}`}
        onPointerMove={(e) => setOver(nearestDot(trend, e.clientX - e.currentTarget.getBoundingClientRect().left))}
        onPointerLeave={() => setOver(undefined)}
      >
        {ticks.map((t) => (
          <g key={t.value}>
            <line className="oc-grid" x1={gutter} x2={right} y1={t.y} y2={t.y} />
            <text className="oc-tick" x={gutter - 6} y={t.y + 3.5} textAnchor="end">
              {formatValue(t.value)}
            </text>
          </g>
        ))}
        {targetY !== undefined ? <line className="oc-target" x1={gutter} x2={right} y1={targetY} y2={targetY} /> : null}
        {shown ? <line className="oc-cross" x1={shown.x} x2={shown.x} y1={10} y2={plotBottom} /> : null}
        {line !== "" ? <polyline className="oc-line" points={line} /> : null}
        <circle className="oc-dot" cx={last.x} cy={last.y} r={4} />
        {shown && shown !== last ? <circle className="oc-dot" cx={shown.x} cy={shown.y} r={4} /> : null}
        {label ? (
          <text className="oc-label" x={label.x} y={label.y} textAnchor={label.end}>
            {targetWords(outcome)}
          </text>
        ) : null}
        {dots.length > 1 ? (
          <>
            <text className="oc-tick" x={gutter} y={HEIGHT - 4}>
              {shortDay(first.point.at)}
            </text>
            <text className="oc-tick" x={right} y={HEIGHT - 4} textAnchor="end">
              {shortDay(last.point.at)}
            </text>
          </>
        ) : (
          <text className="oc-tick" x={last.x} y={HEIGHT - 4} textAnchor="middle">
            {shortDay(last.point.at)}
          </text>
        )}
      </svg>
      {shown ? (
        <div className="oc-tip" aria-hidden="true" style={shown.x > width / 2 ? { right: width - shown.x + 10 } : { left: shown.x + 10 }}>
          <strong>{outcomeValue(outcome, shown.point.value)}</strong> {pointTime(shown.point.at, outcome.every)}
        </div>
      ) : null}
      <details className="oc-numbers">
        <summary>{dots.length === 1 ? "1 measurement" : `${dots.length} measurements`}</summary>
        <div className="oc-table" tabIndex={0} role="region" aria-label="Measurements">
          <table>
            <thead className="visually-hidden">
              <tr>
                <th scope="col">When</th>
                <th scope="col">{outcome.title}</th>
              </tr>
            </thead>
            <tbody>
              {[...outcome.points].reverse().map((p, ix) => (
                <tr key={ix}>
                  <td>{pointTime(p.at, outcome.every)}</td>
                  <td>{outcomeValue(outcome, p.value)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
    </div>
  );
}
