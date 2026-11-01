import { useEffect, useRef } from "react";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";

export type SeriesDef = { key: string; label: string; color: string; fill?: boolean; scale?: string; fmt?: (v: number) => string };

function cssVar(name: string) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** Time-series chart (drag to zoom, double-click to reset). `ts` in unix seconds. */
export function TimeChart({
  ts,
  series,
  data,
  height = 180,
  yMin,
  yMax,
  fmt,
  onZoom,
}: {
  ts: number[];
  series: SeriesDef[];
  data: Record<string, (number | null)[]>;
  height?: number;
  yMin?: number;
  yMax?: number;
  fmt?: (v: number) => string;
  onZoom?: (from: number, to: number) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const plot = useRef<uPlot | null>(null);
  const zoomRef = useRef(onZoom);
  zoomRef.current = onZoom;
  const key = series.map((s) => s.key).join(",") + `|${yMin}|${yMax}|${height}`;

  useEffect(() => {
    if (!box.current) return;
    const axisColor = cssVar("--muted");
    const grid = cssVar("--line");
    const fmtv = fmt ?? ((v: number) => (Math.abs(v) >= 1000 ? `${(v / 1000).toFixed(1)}k` : `${+v.toFixed(2)}`));
    const opts: uPlot.Options = {
      width: box.current.clientWidth || 600,
      height,
      cursor: { drag: { x: true, y: false, setScale: true }, points: { size: 6 } },
      legend: { show: true, live: true },
      scales: { x: { time: true }, y: { range: (_u, lo, hi) => [yMin ?? Math.min(0, lo), yMax ?? (hi <= 0 ? 1 : hi * 1.1)] } },
      axes: [
        { stroke: axisColor, grid: { stroke: grid, width: 1 }, ticks: { stroke: grid } },
        { stroke: axisColor, grid: { stroke: grid, width: 1 }, ticks: { stroke: grid }, values: (_u, vals) => vals.map((v) => fmtv(v)), size: 52 },
      ],
      series: [
        {},
        ...series.map((s) => ({
          label: s.label,
          stroke: s.color,
          width: 1.6,
          fill: s.fill ? s.color + "22" : undefined,
          spanGaps: false,
          points: { show: false },
          value: (_u: uPlot, v: number | null) => (v == null ? "—" : (s.fmt ?? fmtv)(v)),
        })),
      ],
      hooks: {
        setSelect: [
          (u) => {
            if (u.select.width > 10 && zoomRef.current) {
              const from = u.posToVal(u.select.left, "x");
              const to = u.posToVal(u.select.left + u.select.width, "x");
              zoomRef.current(Math.floor(from), Math.ceil(to));
            }
          },
        ],
      },
    };
    const u = new uPlot(opts, [ts, ...series.map((s) => data[s.key] ?? ts.map(() => null))] as uPlot.AlignedData, box.current);
    plot.current = u;
    const ro = new ResizeObserver(() => box.current && u.setSize({ width: box.current.clientWidth, height }));
    ro.observe(box.current);
    const reset = () => zoomRef.current && u.setScale("x", { min: ts[0], max: ts[ts.length - 1] });
    u.over.addEventListener("dblclick", reset);
    return () => {
      ro.disconnect();
      u.destroy();
      plot.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  useEffect(() => {
    plot.current?.setData([ts, ...series.map((s) => data[s.key] ?? ts.map(() => null))] as uPlot.AlignedData);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ts, data]);

  return <div className="chart-box" ref={box} />;
}

export const PALETTE = {
  accent: "#e8893a",
  ok: "#4cc38a",
  info: "#6aa8ff",
  warn: "#e7b84a",
  bad: "#ef5d5d",
  violet: "#a78bfa",
  teal: "#2dd4bf",
};
