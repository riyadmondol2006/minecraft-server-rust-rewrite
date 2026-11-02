//! Markdown report + SVG charts from `mcrs-bench/1` result files.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde_json::Value;

use crate::results::{Metric, ResultFile, SCHEMA, Side};
use crate::stats::improvement;
use crate::svg::{self, Bar, JAVA, RUST, fmt_num};

pub const GROUPS: &[(&str, &str)] = &[
    ("generation-kernel", "World generation — stage-equivalent kernel (biomes + noise + surface)"),
    ("generation-server", "World generation — through the server (NOT stage-equivalent)"),
    ("correctness", "World generation correctness"),
    ("join", "Chunk loading for a joining player"),
    ("tick-idle", "Idle tick performance"),
    ("players", "Player scaling (walking bots)"),
    ("network", "Network"),
    ("lifecycle", "Startup, save and shutdown"),
    ("realistic-v10", "Realistic survival personas — view & simulation distance 10"),
    ("realistic-v32", "Realistic survival personas — view & simulation distance 32"),
    ("realistic-v8", "Realistic survival personas — view & simulation distance 8"),
    ("realistic-v12", "Realistic survival personas — view & simulation distance 12"),
    ("realistic-v16", "Realistic survival personas — view & simulation distance 16"),
    ("realistic-lifecycle", "Realistic runs — startup, save and stop"),
];

pub fn load_results(dir: &Path, prefix: &str) -> Result<Vec<ResultFile>> {
    let mut out = Vec::new();
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|x| x.to_str()) == Some("json")
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&format!("{prefix}-")))
        })
        .collect();
    names.sort();
    for p in names {
        let v: ResultFile = serde_json::from_slice(&std::fs::read(&p)?).with_context(|| format!("parsing {}", p.display()))?;
        if v.schema == SCHEMA {
            out.push(v);
        }
    }
    if out.is_empty() {
        bail!("no {SCHEMA} result files named {prefix}-*.json in {}", dir.display());
    }
    Ok(out)
}

fn cell(s: &Option<Side>, unit: &str) -> String {
    match s {
        Some(Side { value: Some(v), stddev, min, max, n, .. }) => {
            let mut c = format!("**{}** {unit}", fmt_num(*v));
            if let Some(sd) = stddev {
                let _ = write!(c, " ± {}", fmt_num(*sd));
            }
            if let (Some(lo), Some(hi), Some(n)) = (min, max, n)
                && *n > 1
            {
                let _ = write!(c, " [{}–{}, n={n}]", fmt_num(*lo), fmt_num(*hi));
            } else if let Some(n) = n {
                let _ = write!(c, " (n={n})");
            }
            c
        }
        Some(Side { na: Some(r), .. }) => format!("N/A¹ ({})", short(r)),
        _ => "N/A (not measured)".into(),
    }
}

fn short(s: &str) -> String {
    let s = s.replace('|', "/").replace('\n', " ");
    if s.chars().count() > 90 { format!("{}…", s.chars().take(90).collect::<String>()) } else { s }
}

fn improvement_cell(m: &Metric) -> String {
    let (Some(j), Some(r)) = (m.java.as_ref().and_then(|s| s.value), m.rust.as_ref().and_then(|s| s.value)) else {
        return "N/A".into();
    };
    match improvement(j, r, m.better == "higher") {
        Some(x) if x.abs() < 0.0005 => "0.0 %".into(),
        Some(x) if x < 0.0 => format!("**{:+.1} %** (regression)", x * 100.0),
        Some(x) => format!("{:+.1} %", x * 100.0),
        None => "N/A (Java value 0)".into(),
    }
}

fn bar(s: &Option<Side>) -> Bar {
    match s {
        Some(s) => Bar { value: s.value, min: s.min, max: s.max },
        None => Bar { value: None, min: None, max: None },
    }
}

fn pts(m: &Option<Side>, x: f64) -> Option<(f64, f64, f64, f64)> {
    let s = m.as_ref()?;
    let v = s.value?;
    Some((x, v, s.min.unwrap_or(v), s.max.unwrap_or(v)))
}

/// Bars for metrics whose names match `re`; category label from captures via `label`.
fn bars_for(ms: &[&Metric], re: &Regex, label: impl Fn(&regex::Captures) -> String) -> (Vec<String>, Vec<Bar>, Vec<Bar>) {
    let (mut c, mut j, mut r) = (vec![], vec![], vec![]);
    for m in ms {
        if let Some(cap) = re.captures(&m.name) {
            c.push(label(&cap));
            j.push(bar(&m.java));
            r.push(bar(&m.rust));
        }
    }
    (c, j, r)
}

pub fn generate(dir: &Path, prefix: &str) -> Result<PathBuf> {
    let files = load_results(dir, prefix)?;
    let metrics: Vec<&Metric> = files.iter().flat_map(|f| f.metrics.iter()).collect();
    let cond = files.iter().map(|f| &f.conditions).find(|c| c.is_object()).cloned().unwrap_or(Value::Null);
    let charts_dir = dir.join("charts");
    std::fs::create_dir_all(&charts_dir)?;
    let mut charts: Vec<(String, String)> = Vec::new();
    let label = cond["label"].as_str().unwrap_or("").to_owned();
    let sub = format!("{label} · mean of repetitions, whiskers = min–max");
    let mut chart = |file: &str, title: &str, svg_text: String| -> Result<()> {
        let name = format!("{prefix}-{file}.svg");
        std::fs::write(charts_dir.join(&name), svg_text)?;
        charts.push((title.to_owned(), format!("charts/{name}")));
        Ok(())
    };
    let rx = |s: &str| Regex::new(s).expect("static regex");

    // generation kernel
    let (c, j, r) = bars_for(&metrics, &rx(r"^kernel_(\d+)_t(\d+)_chunks_per_s$"), |k| format!("{} chunks · {} thread(s)", &k[1], &k[2]));
    if !c.is_empty() {
        chart(
            "generation-kernel",
            "Generation kernel throughput (stage-equivalent)",
            svg::grouped_bars("Generation throughput — stage-equivalent kernel", "chunks/s (higher is better)", &c, &j, &r, &sub),
        )?;
    }
    // generation through the server
    let (mut c, mut j, mut r) =
        bars_for(&metrics, &rx(r"^explore_(\d+)_chunks_per_s$"), |k| format!("explore ≈{} · Java full / mcrs terrain", &k[1]));
    let (c2, j2, r2) =
        bars_for(&metrics, &rx(r"^pregen_(\d+)_t(\d+)_chunks_per_s$"), |k| format!("mcrs pregen {} · {} thread(s)", &k[1], &k[2]));
    c.extend(c2);
    j.extend(j2);
    r.extend(r2);
    if !c.is_empty() {
        chart(
            "generation-server",
            "Generation through the server (not stage-equivalent)",
            svg::grouped_bars(
                "Chunk generation through the server",
                "chunks/s (higher is better)",
                &c,
                &j,
                &r,
                "NOT like-for-like: Java runs its full pipeline, mcrs terrain only",
            ),
        )?;
    }
    // CPU
    let (mut c, mut j, mut r) = bars_for(&metrics, &rx(r"^idle_cpu_cores$"), |_| "idle".into());
    let (c2, j2, r2) = bars_for(&metrics, &rx(r"^players_(\d+)_cpu_cores$"), |k| format!("{} players", &k[1]));
    c.extend(c2);
    j.extend(j2);
    r.extend(r2);
    if !c.is_empty() {
        chart("cpu", "Server CPU usage", svg::grouped_bars("Server CPU usage", "average cores (lower is better)", &c, &j, &r, &sub))?;
    }
    // RAM
    let (mut c, mut j, mut r) = bars_for(&metrics, &rx(r"^idle_rss_mb$"), |_| "idle (avg)".into());
    for (re_s, f) in [(r"^players_(\d+)_rss_mb$", "{} players (avg)"), (r"^explore_(\d+)_peak_rss_mb$", "explore ≈{} (peak)")] {
        let (c2, j2, r2) = bars_for(&metrics, &rx(re_s), |k| f.replace("{}", &k[1]));
        c.extend(c2);
        j.extend(j2);
        r.extend(r2);
    }
    if !c.is_empty() {
        chart("ram", "Server memory (RSS)", svg::grouped_bars("Server memory (RSS)", "MiB (lower is better)", &c, &j, &r, &sub))?;
    }
    // TPS
    let (mut c, mut j, mut r) = bars_for(&metrics, &rx(r"^idle_tps$"), |_| "idle".into());
    let (c2, j2, r2) = bars_for(&metrics, &rx(r"^players_(\d+)_tps$"), |k| format!("{} players", &k[1]));
    c.extend(c2);
    j.extend(j2);
    r.extend(r2);
    if !c.is_empty() {
        chart("tps", "Ticks per second", svg::grouped_bars("Ticks per second", "TPS (higher is better, 20 = target)", &c, &j, &r, &sub))?;
    }
    // MSPT
    let (mut c, mut j, mut r) = bars_for(&metrics, &rx(r"^idle_mspt_avg$"), |_| "idle".into());
    let (c2, j2, r2) = bars_for(&metrics, &rx(r"^players_(\d+)_mspt_avg$"), |k| format!("{} players", &k[1]));
    c.extend(c2);
    j.extend(j2);
    r.extend(r2);
    if !c.is_empty() {
        chart(
            "mspt",
            "Milliseconds per tick (average)",
            svg::grouped_bars(
                "Milliseconds per tick (average)",
                "ms (lower is better)",
                &c,
                &j,
                &r,
                "Java simulates mobs/redstone/light; mcrs does not — not like-for-like",
            ),
        )?;
    }
    // player scaling lines
    let mut series: Vec<svg::LineSeries<'_>> = Vec::new();
    for (stat, dashed) in [("mspt_avg", false), ("mspt_p95", true)] {
        let re = rx(&format!(r"^players_(\d+)_{stat}$"));
        let (mut jp, mut rp) = (vec![], vec![]);
        for m in &metrics {
            if let Some(k) = re.captures(&m.name) {
                let x: f64 = k[1].parse().unwrap_or(0.0);
                jp.extend(pts(&m.java, x));
                rp.extend(pts(&m.rust, x));
            }
        }
        series.push((format!("Java {stat}"), JAVA, dashed, jp));
        series.push((format!("mcrs {stat}"), RUST, dashed, rp));
    }
    if series.iter().any(|s| !s.3.is_empty()) {
        chart(
            "players-scaling",
            "Player scaling",
            svg::lines("MSPT vs. number of walking players", "players", "ms per tick (lower is better)", &sub, &series),
        )?;
    }
    // view distance lines
    let mut series: Vec<svg::LineSeries<'_>> = Vec::new();
    for (stat, dashed, nm) in [("full_view_s", false, "cold (new world)"), ("full_view_warm_s", true, "warm rejoin")] {
        let re = rx(&format!(r"^join_v(\d+)_{stat}$"));
        let (mut jp, mut rp) = (vec![], vec![]);
        for m in &metrics {
            if let Some(k) = re.captures(&m.name) {
                let x: f64 = k[1].parse().unwrap_or(0.0);
                jp.extend(pts(&m.java, x));
                rp.extend(pts(&m.rust, x));
            }
        }
        series.push((format!("Java {nm}"), JAVA, dashed, jp));
        series.push((format!("mcrs {nm}"), RUST, dashed, rp));
    }
    if series.iter().any(|s| !s.3.is_empty()) {
        chart(
            "view-distance",
            "View-distance scaling",
            svg::lines(
                "Time to receive the full view after connecting",
                "requested view distance (Java clamps to 32)",
                "seconds (lower is better)",
                &sub,
                &series,
            ),
        )?;
    }
    // network
    let (c, j, r) = bars_for(&metrics, &rx(r"^players_(\d+)_kib_s_per_player$"), |k| format!("{} players", &k[1]));
    if !c.is_empty() {
        chart(
            "network",
            "Network bandwidth per player",
            svg::grouped_bars("Downstream bandwidth per walking player", "KiB/s per player", &c, &j, &r, &sub),
        )?;
    }

    // ------------------------------------------------------------- markdown
    // realistic personas: X vs players per view distance, and resource use over time
    let views: std::collections::BTreeSet<u32> =
        metrics.iter().filter_map(|m| rx(r"^real_v(\d+)_p\d+_").captures(&m.name).and_then(|k| k[1].parse().ok())).collect();
    for v in &views {
        for (stat, title, unit, file) in [
            ("mspt_avg", "MSPT vs players", "ms per tick (lower is better)", "mspt-vs-players"),
            ("cpu_cores", "Server CPU vs players", "average cores (lower is better)", "cpu-vs-players"),
            ("rss_avg_mb", "Server RAM vs players", "RSS MiB (lower is better)", "ram-vs-players"),
            ("tps", "TPS vs players", "ticks/s (higher is better, 20 = target)", "tps-vs-players"),
        ] {
            let re = rx(&format!(r"^real_v{v}_p(\d+)_{stat}$"));
            let (mut jp, mut rp) = (vec![], vec![]);
            for m in &metrics {
                if let Some(k) = re.captures(&m.name) {
                    let x: f64 = k[1].parse().unwrap_or(0.0);
                    jp.extend(pts(&m.java, x));
                    rp.extend(pts(&m.rust, x));
                }
            }
            jp.sort_by(|a, b| a.0.total_cmp(&b.0));
            rp.sort_by(|a, b| a.0.total_cmp(&b.0));
            if jp.is_empty() && rp.is_empty() {
                continue;
            }
            let series: Vec<svg::LineSeries<'_>> = vec![("Java".into(), JAVA, false, jp), ("mcrs".into(), RUST, false, rp)];
            chart(
                &format!("{file}-v{v}"),
                &format!("{title} (view {v})"),
                svg::lines(&format!("{title} — realistic personas, view/simulation {v}"), "players", unit, &sub, &series),
            )?;
        }
        // over time: the largest player count for which both sides have a first-repetition series
        let all_series: Vec<&crate::results::Series> = files.iter().flat_map(|f| f.series.iter()).collect();
        for (metric, title, unit, file) in [
            ("rss_over_time", "RAM over time", "RSS MiB", "ram-over-time"),
            ("cpu_over_time", "CPU over time", "cores (0.5 s samples, 2 s steps)", "cpu-over-time"),
        ] {
            let re = rx(&format!(r"^{metric}_v{v}_p(\d+)$"));
            let best = all_series
                .iter()
                .filter_map(|s| re.captures(&s.name).and_then(|k| k[1].parse::<usize>().ok()).map(|n| (n, *s)))
                .filter(|(_, s)| !s.java.is_empty() && !s.rust.is_empty())
                .max_by_key(|(n, _)| *n);
            if let Some((n, s)) = best {
                let pj: Vec<(f64, f64, f64, f64)> = s.java.iter().map(|p| (p[0], p[1], p[1], p[1])).collect();
                let pr: Vec<(f64, f64, f64, f64)> = s.rust.iter().map(|p| (p[0], p[1], p[1], p[1])).collect();
                let series: Vec<svg::LineSeries<'_>> = vec![("Java".into(), JAVA, false, pj), ("mcrs".into(), RUST, false, pr)];
                let subt = format!(
                    "{label} · first repetition, {n} players, view {v}; x = seconds since the server process started (startup, joins, warm-up, window, save)"
                );
                chart(
                    &format!("{file}-v{v}"),
                    &format!("{title} ({n} players, view {v})"),
                    svg::lines(&format!("{title} — {n} players, view {v}"), "seconds since server start", unit, &subt, &series),
                )?;
            }
        }
    }

    let mut md = String::new();
    let _ = writeln!(md, "# mcrs vs. official Minecraft 26.3 server — benchmark report\n");
    if !label.is_empty() {
        let _ = writeln!(md, "> **{label}**\n");
    }
    let git = &cond["hardware"]["git"];
    let _ = writeln!(
        md,
        "Run `{}` · started {} · finished {} · {:.0} min · commit `{}` ({} uncommitted paths in the shared checkout) · scenario `{}`\n",
        cond["run_id"].as_str().unwrap_or("?"),
        cond["started"].as_str().unwrap_or("?"),
        cond["finished"].as_str().unwrap_or("?"),
        cond["duration_s"].as_f64().unwrap_or(0.0) / 60.0,
        git["commit"].as_str().unwrap_or("?"),
        git["uncommitted_paths"],
        cond["scenario"].as_str().unwrap_or("?"),
    );
    let _ = writeln!(md, "## How to read this\n");
    let _ = writeln!(
        md,
        "- Every number below comes from a run recorded under `bench-results/raw/{}/` (console logs, /proc samples, bot reports). Nothing is extrapolated.",
        cond["run_id"].as_str().unwrap_or("?")
    );
    let _ = writeln!(
        md,
        "- **Improvement**: higher-is-better metrics `(rust − java) / java`; lower-is-better metrics `(java − rust) / java`. Positive = mcrs better, **negative = regression**."
    );
    let _ = writeln!(
        md,
        "- Cells: **mean** unit ± sample standard deviation [min–max, n = repetitions]. Java and mcrs runs alternate (J,R / R,J …) and never overlap."
    );
    let _ = writeln!(md, "- **N/A¹**: that side cannot perform the workload (reason given) or every attempt failed.");
    let _ = writeln!(
        md,
        "- mcrs may not implement the whole game at the measured source (see *mcrs source* below, the Caveats section and docs/STATUS.md for that commit). Only the *stage-equivalent kernel* rows compare identical work (the correctness rows compare against vanilla's full `terrain` status). Server-level generation, tick, memory and network numbers compare a complete vanilla server against a partial one and must not be read as like-for-like speedups.\n"
    );
    if let Some(noisy) = cond["noisy_workloads"].as_array().filter(|a| !a.is_empty()) {
        let _ = writeln!(
            md,
            "> ⚠️ **Noisy measurements**: background load above {} busy cores was detected during: {}. These numbers are indicative only.\n",
            cond["noisy_threshold_cores"],
            noisy.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
        );
    }
    let _ = writeln!(md, "## Conditions\n");
    let hw = &cond["hardware"];
    let _ = writeln!(md, "| | |\n|---|---|");
    let row = |md: &mut String, k: &str, v: String| {
        let _ = writeln!(md, "| {k} | {} |", v.replace('|', "/").replace('\n', "<br>"));
    };
    row(
        &mut md,
        "CPU",
        format!(
            "{} ({} logical CPUs, {} threads/core, max {} MHz)",
            hw["cpu"].as_str().unwrap_or("?"),
            hw["cpus_online"],
            hw["threads_per_core"].as_str().unwrap_or("?"),
            hw["cpu_max_mhz"].as_str().unwrap_or("?")
        ),
    );
    row(&mut md, "RAM", format!("{} GiB", hw["ram_gib"]));
    row(&mut md, "OS / kernel", format!("{} / {}", hw["os"].as_str().unwrap_or("?"), hw["kernel"].as_str().unwrap_or("?")));
    row(&mut md, "Disk", hw["disk_df"].as_str().unwrap_or("?").to_owned());
    row(
        &mut md,
        "Java",
        format!(
            "{} · args `{}`",
            hw["java_version"].as_str().unwrap_or("?"),
            cond["java_args"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default()
        ),
    );
    row(&mut md, "Official server", cond["server_jar"].as_str().unwrap_or("?").to_owned());
    row(&mut md, "mcrs source", cond["mcrs_source"].as_str().unwrap_or("?").to_owned());
    row(&mut md, "mcrs binary", format!("{} · {}", cond["mcrs_binary"].as_str().unwrap_or("?"), hw["rustc"].as_str().unwrap_or("?")));
    row(&mut md, "mcrs.toml", format!("`{}`", cond["mcrs_toml"].as_str().unwrap_or("?").replace('\n', " ")));
    row(&mut md, "Bots", cond["bot_behaviour"].as_str().unwrap_or("?").to_owned());
    row(
        &mut md,
        "CPU pinning",
        format!(
            "servers + generation kernels: `taskset -c {}`; bench/bots: {}",
            cond["server_cpus"].as_str().unwrap_or("none"),
            cond["bench_cpus"].as_str().unwrap_or("not pinned")
        ),
    );
    row(&mut md, "Memory limit", cond["memory_limit"].as_str().unwrap_or("?").to_owned());
    row(
        &mut md,
        "World",
        format!(
            "seed {}, `minecraft:normal`, fresh world per run unless stated; identical server.properties (see raw)",
            cond["seed"].as_str().unwrap_or("?")
        ),
    );
    row(&mut md, "Repetitions", format!("{}", cond["repeats"]));
    row(&mut md, "Machine load", cond["load_summary"].as_str().unwrap_or("?").to_owned());
    let _ = writeln!(md);

    let mut footnotes: Vec<String> = Vec::new();
    for (g, title) in GROUPS {
        let ms: Vec<&&Metric> = metrics.iter().filter(|m| m.group.as_deref() == Some(*g)).collect();
        if ms.is_empty() {
            continue;
        }
        let _ = writeln!(md, "## {title}\n");
        let _ = writeln!(md, "| Metric | Original Java | Rust Rewrite | Improvement |\n|---|---|---|---|");
        for m in &ms {
            let unit = m.unit.clone().unwrap_or_default();
            let mut lab = m.label.clone().unwrap_or_else(|| m.name.clone());
            if let Some(n) = &m.note {
                let idx = match footnotes.iter().position(|f| f == n) {
                    Some(i) => i,
                    None => {
                        footnotes.push(n.clone());
                        footnotes.len() - 1
                    }
                };
                let _ = write!(lab, " [n{}]", idx + 1);
            }
            let dir = if m.better == "higher" { "↑" } else { "↓" };
            let _ = writeln!(md, "| {lab} {dir} | {} | {} | {} |", cell(&m.java, &unit), cell(&m.rust, &unit), improvement_cell(m));
        }
        let _ = writeln!(md);
    }
    if !footnotes.is_empty() {
        let _ = writeln!(md, "### Notes\n");
        for (i, f) in footnotes.iter().enumerate() {
            let _ = writeln!(md, "- **n{}**: {f}", i + 1);
        }
        let _ = writeln!(md);
    }
    let na: BTreeMap<String, String> = metrics
        .iter()
        .flat_map(|m| {
            [("Java", &m.java), ("mcrs", &m.rust)]
                .into_iter()
                .filter_map(move |(who, s)| s.as_ref().and_then(|s| s.na.clone()).map(|r| (format!("{} — {who}", m.name), r)))
        })
        .collect();
    if !na.is_empty() {
        let _ = writeln!(md, "### ¹ N/A details\n");
        for (k, v) in &na {
            let _ = writeln!(md, "- `{k}`: {}", v.replace('\n', " "));
        }
        let _ = writeln!(md);
    }
    let _ = writeln!(md, "## Charts\n");
    for (t, p) in &charts {
        let _ = writeln!(md, "### {t}\n\n![{t}]({p})\n");
    }
    let _ = writeln!(md, "## Repeatability\n");
    let _ = writeln!(md, "Coefficient of variation (stddev / mean) per side; > 10 % is flagged ⚠️.\n");
    let _ = writeln!(md, "| Metric | Java samples | Java CV | mcrs samples | mcrs CV |\n|---|---|---|---|---|");
    for m in &metrics {
        let f = |s: &Option<Side>| -> (String, String) {
            match s {
                Some(s) if !s.samples.is_empty() => {
                    let cv = match (s.stddev, s.value) {
                        (Some(sd), Some(v)) if v != 0.0 => {
                            let c = sd / v.abs() * 100.0;
                            format!("{c:.1} %{}", if c > 10.0 { " ⚠️" } else { "" })
                        }
                        _ => "–".into(),
                    };
                    (s.samples.iter().map(|x| fmt_num(*x)).collect::<Vec<_>>().join(", "), cv)
                }
                _ => ("–".into(), "–".into()),
            }
        };
        let (js, jc) = f(&m.java);
        let (rs, rc) = f(&m.rust);
        let _ = writeln!(md, "| `{}` | {js} | {jc} | {rs} | {rc} |", m.name);
    }
    let _ = writeln!(md);
    if let Some(cmds) = cond["command_lines"].as_array() {
        let _ = writeln!(md, "## Exact command lines (first of each kind; all in raw/commands.txt)\n\n```");
        let mut seen = std::collections::BTreeSet::new();
        for c in cmds.iter().filter_map(Value::as_str) {
            let key: String = c.split("] ").nth(1).unwrap_or(c).chars().take(60).collect::<String>()
                + c.split('[').nth(1).unwrap_or("").split('-').nth(1).unwrap_or("");
            if seen.insert(key) {
                let _ = writeln!(md, "{c}");
            }
        }
        let _ = writeln!(md, "```\n");
    }
    if let Some(n) = files.iter().find_map(|f| f.notes.clone()) {
        let _ = writeln!(md, "## Caveats\n\n{n}\n");
    }
    let path = dir.join(format!("{prefix}-REPORT.md"));
    std::fs::write(&path, md)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn improvement_cells() {
        let side = |v| Some(Side { value: Some(v), ..Default::default() });
        let mut m = Metric {
            name: "x".into(),
            label: None,
            unit: None,
            better: "lower".into(),
            group: None,
            note: None,
            java: side(100.0),
            rust: side(150.0),
        };
        assert!(improvement_cell(&m).contains("-50.0 %"));
        assert!(improvement_cell(&m).contains("regression"));
        m.better = "higher".into();
        assert_eq!(improvement_cell(&m), "+50.0 %");
        m.rust = Some(Side { na: Some("cannot".into()), ..Default::default() });
        assert_eq!(improvement_cell(&m), "N/A");
        assert!(cell(&m.rust, "x").starts_with("N/A"));
    }
}
