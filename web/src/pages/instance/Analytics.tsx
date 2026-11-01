import { useState } from "react";
import { fmtBytes, fmtNum, fmtTime, get } from "../../api";
import { PALETTE, TimeChart, type SeriesDef } from "../../components/Chart";
import { Button, Card, Empty, Seg, useLoad } from "../../components/ui";
import { useInst } from "../Instance";

const RANGES = [
  { value: "3600", label: "1h" },
  { value: "21600", label: "6h" },
  { value: "86400", label: "24h" },
  { value: "604800", label: "7d" },
  { value: "2592000", label: "30d" },
  { value: "31536000", label: "1y" },
];

export function AnalyticsTab() {
  const { id, d } = useInst();
  const [range, setRange] = useState("21600");
  const [zoom, setZoom] = useState<[number, number] | null>(null);
  const q = zoom ? `from=${zoom[0]}&to=${zoom[1]}` : `range=${range}`;
  const [data] = useLoad<any>(() => get(`/instances/${id}/metrics?${q}&points=1200`), [id, q], zoom ? undefined : 30000);
  const s = data?.series ?? {};
  const mb = (k: string) => (s[k] ?? []).map((v: number | null) => (v == null ? null : v / 1048576));
  const charts: { title: string; series: SeriesDef[]; data: Record<string, (number | null)[]>; yMax?: number; fmt?: (v: number) => string; note?: string }[] = [
    { title: "TPS", series: [{ key: "tps", label: "TPS", color: PALETTE.ok, fill: true }], data: s, yMax: 21 },
    {
      title: "Tick time (MSPT)",
      series: [
        { key: "mspt_avg", label: "avg", color: PALETTE.accent },
        { key: "mspt_p95", label: "p95", color: PALETTE.warn },
        { key: "mspt_p99", label: "p99", color: PALETTE.bad },
      ],
      data: s,
      fmt: (v) => `${+v.toFixed(1)}ms`,
    },
    { title: "Players", series: [{ key: "players", label: "players", color: PALETTE.info, fill: true }], data: s },
    { title: "CPU", series: [{ key: "cpu_pct", label: "CPU %", color: PALETTE.accent, fill: true }], data: s, fmt: (v) => `${+v.toFixed(0)}%`, note: "100% = one core" },
    { title: "Memory (RSS)", series: [{ key: "rss", label: "MiB", color: PALETTE.violet, fill: true }], data: { rss: mb("rss_bytes") }, fmt: (v) => `${fmtNum(v, 0)}M` },
    { title: "Disk I/O", series: [{ key: "w", label: "write MiB/s", color: PALETTE.bad }, { key: "r", label: "read MiB/s", color: PALETTE.teal }], data: { w: mb("io_write_bps"), r: mb("io_read_bps") } },
  ];
  if (d.kind === "rust") {
    charts.push(
      { title: "Loaded chunks", series: [{ key: "chunks", label: "chunks", color: PALETTE.teal, fill: true }], data: s, note: "mcrs:metrics" },
      { title: "Entities", series: [{ key: "entities", label: "entities", color: PALETTE.warn }], data: s, note: "mcrs:metrics" },
      { title: "Chunk generation", series: [{ key: "chunk_gen_per_sec", label: "chunks/s", color: PALETTE.ok }], data: s, note: "mcrs:metrics" },
      { title: "Network", series: [{ key: "i", label: "in KiB/s", color: PALETTE.info }, { key: "o", label: "out KiB/s", color: PALETTE.accent }], data: { i: (s.net_in_bps ?? []).map((v: any) => (v == null ? null : v / 1024)), o: (s.net_out_bps ?? []).map((v: any) => (v == null ? null : v / 1024)) }, note: "mcrs:metrics" },
    );
  }
  const avg = (k: string) => {
    const v = (s[k] ?? []).filter((x: any) => x != null);
    return v.length ? v.reduce((a: number, b: number) => a + b, 0) / v.length : null;
  };
  return (
    <div className="stack">
      <div className="row">
        <Seg value={range} onChange={(v) => (setZoom(null), setRange(v))} options={RANGES} label="Time range" />
        {zoom ? (
          <>
            <span className="muted small">
              {fmtTime(zoom[0])} – {fmtTime(zoom[1])}
            </span>
            <Button size="sm" variant="ghost" onClick={() => setZoom(null)}>
              Reset zoom
            </Button>
          </>
        ) : (
          <span className="muted small">Drag across a chart to zoom; resolution: {data ? `${data.resolution_secs}s` : "…"} (raw 5s for 6h, 1-min means for 8d, 15-min means for 400d)</span>
        )}
        <span className="spacer" />
        <span className="muted small">
          avg TPS {fmtNum(avg("tps"), 2)} · avg MSPT {fmtNum(avg("mspt_avg"), 1)} · avg RSS {fmtBytes(avg("rss_bytes"))}
        </span>
      </div>
      {!data?.ts?.length ? (
        <Card>
          <Empty title="No data in this range">Metrics are recorded every few seconds while the server runs.</Empty>
        </Card>
      ) : (
        <div className="grid cols-2">
          {charts.map((c) => (
            <Card key={c.title} pad={false}>
              <div className="chart-card">
                <div className="chart-head">
                  <span className="title">{c.title}</span>
                  {c.note ? <span className="muted small">{c.note}</span> : null}
                </div>
                <TimeChart ts={data.ts} series={c.series} data={c.data} yMin={0} yMax={c.yMax} fmt={c.fmt} onZoom={(a, b) => setZoom([a, b])} height={170} />
              </div>
            </Card>
          ))}
        </div>
      )}
      {d.kind === "java" ? <div className="muted small">Chunks, entities, chunk-generation rate and per-server network are not supported by the official server.</div> : null}
    </div>
  );
}
