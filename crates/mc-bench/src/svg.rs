//! Small hand-written SVG charts (grouped bars with min–max whiskers, line charts).

use std::fmt::Write as _;

pub const JAVA: &str = "#C2570C";
pub const RUST: &str = "#2563B0";
const INK: &str = "#1F2937";
const MUTED: &str = "#6B7280";
const GRID: &str = "#E5E7EB";

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// "Nice" upper bound and tick step for an axis starting at 0.
fn nice_max(v: f64) -> (f64, f64) {
    if !(v.is_finite() && v > 0.0) {
        return (1.0, 0.25);
    }
    let raw = v / 5.0;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| s * 5.0 >= v).unwrap_or(10.0 * mag);
    ((v / step).ceil() * step, step)
}

pub fn fmt_num(v: f64) -> String {
    let a = v.abs();
    if a >= 1000.0 {
        format!("{v:.0}")
    } else if a >= 100.0 {
        format!("{v:.1}")
    } else if a >= 10.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

#[derive(Clone, Debug)]
pub struct Bar {
    pub value: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// Grouped bar chart: one group per category, two bars (Java, Rust). Missing values say "N/A".
pub fn grouped_bars(title: &str, unit: &str, cats: &[String], java: &[Bar], rust: &[Bar], subtitle: &str) -> String {
    let w = (140 + cats.len() * 120).max(520) as f64;
    let h = 380.0;
    let (l, r, t, b) = (70.0, 20.0, 64.0, 92.0);
    let pw = w - l - r;
    let ph = h - t - b;
    let maxv = java.iter().chain(rust).filter_map(|x| x.max.or(x.value)).fold(0.0, f64::max);
    let (ymax, step) = nice_max(maxv);
    let y = |v: f64| t + ph - v / ymax * ph;
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="12">"#
    );
    let _ = write!(s, r#"<rect width="100%" height="100%" fill="white"/>"#);
    let _ = write!(s, r#"<text x="{l}" y="24" font-size="15" font-weight="600" fill="{INK}">{}</text>"#, esc(title));
    let _ = write!(s, r#"<text x="{l}" y="42" fill="{MUTED}">{}</text>"#, esc(subtitle));
    let mut v = 0.0;
    while v <= ymax + 1e-9 {
        let yy = y(v);
        let _ = write!(s, r#"<line x1="{l}" x2="{}" y1="{yy:.1}" y2="{yy:.1}" stroke="{GRID}"/>"#, l + pw);
        let _ = write!(s, r#"<text x="{}" y="{:.1}" text-anchor="end" fill="{MUTED}">{}</text>"#, l - 6.0, yy + 4.0, fmt_num(v));
        v += step;
    }
    let _ = write!(
        s,
        r#"<text transform="translate(16,{}) rotate(-90)" text-anchor="middle" fill="{MUTED}">{}</text>"#,
        t + ph / 2.0,
        esc(unit)
    );
    let gw = pw / cats.len().max(1) as f64;
    let bw = (gw * 0.32).min(44.0);
    for (i, c) in cats.iter().enumerate() {
        let cx = l + gw * (i as f64 + 0.5);
        for (k, (bar, color)) in [(&java[i], JAVA), (&rust[i], RUST)].into_iter().enumerate() {
            let x = cx + if k == 0 { -bw - 2.0 } else { 2.0 };
            match bar.value {
                Some(val) => {
                    let _ = write!(
                        s,
                        r#"<rect x="{x:.1}" y="{:.1}" width="{bw:.1}" height="{:.1}" fill="{color}" rx="2"><title>{}</title></rect>"#,
                        y(val),
                        (t + ph - y(val)).max(0.0),
                        fmt_num(val)
                    );
                    if let (Some(lo), Some(hi)) = (bar.min, bar.max)
                        && hi > lo
                    {
                        let mx = x + bw / 2.0;
                        let _ = write!(
                            s,
                            r#"<line x1="{mx:.1}" x2="{mx:.1}" y1="{:.1}" y2="{:.1}" stroke="{INK}" stroke-width="1.2"/>"#,
                            y(lo),
                            y(hi)
                        );
                        for yy in [y(lo), y(hi)] {
                            let _ = write!(
                                s,
                                r#"<line x1="{:.1}" x2="{:.1}" y1="{yy:.1}" y2="{yy:.1}" stroke="{INK}" stroke-width="1.2"/>"#,
                                mx - 4.0,
                                mx + 4.0
                            );
                        }
                    }
                    let _ = write!(
                        s,
                        r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="10" fill="{INK}">{}</text>"#,
                        x + bw / 2.0,
                        y(val) - 4.0,
                        fmt_num(val)
                    );
                }
                None => {
                    let _ = write!(
                        s,
                        r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="10" fill="{MUTED}">N/A</text>"#,
                        x + bw / 2.0,
                        t + ph - 4.0
                    );
                }
            }
        }
        // category label, wrapped on " · "
        for (j, part) in c.split(" · ").enumerate() {
            let _ = write!(
                s,
                r#"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="{INK}">{}</text>"#,
                t + ph + 18.0 + j as f64 * 14.0,
                esc(part)
            );
        }
    }
    legend(&mut s, l, h - 22.0);
    s.push_str("</svg>\n");
    s
}

fn legend(s: &mut String, x: f64, y: f64) {
    let _ = write!(
        s,
        r#"<rect x="{x}" y="{}" width="12" height="12" fill="{JAVA}"/><text x="{}" y="{}" fill="{INK}">Original Java (26.3 server.jar)</text>"#,
        y - 10.0,
        x + 18.0,
        y
    );
    let _ = write!(
        s,
        r#"<rect x="{}" y="{}" width="12" height="12" fill="{RUST}"/><text x="{}" y="{}" fill="{INK}">Rust rewrite (mcrs)</text>"#,
        x + 230.0,
        y - 10.0,
        x + 248.0,
        y
    );
}

/// One line: (label, colour, dashed, points (x, mean, min, max)).
pub type LineSeries<'a> = (String, &'a str, bool, Vec<(f64, f64, f64, f64)>);

/// Line chart; whiskers show min–max.
pub fn lines(title: &str, x_label: &str, y_label: &str, subtitle: &str, series: &[LineSeries<'_>]) -> String {
    let (w, h) = (640.0, 420.0);
    let (l, r, t, b) = (70.0, 24.0, 64.0, 100.0);
    let (pw, ph) = (w - l - r, h - t - b);
    let xs: Vec<f64> = series.iter().flat_map(|s| s.3.iter().map(|p| p.0)).collect();
    let (xmin, xmax) = (xs.iter().copied().fold(f64::INFINITY, f64::min), xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    let (xmin, xmax) = if xmin.is_finite() && xmax > xmin { (xmin, xmax) } else { (0.0, 1.0) };
    let ymaxv = series.iter().flat_map(|s| s.3.iter().map(|p| p.3.max(p.1))).fold(0.0, f64::max);
    let (ymax, step) = nice_max(ymaxv);
    let px = |x: f64| l + (x - xmin) / (xmax - xmin) * pw;
    let py = |v: f64| t + ph - v / ymax * ph;
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="12">"#
    );
    let _ = write!(s, r#"<rect width="100%" height="100%" fill="white"/>"#);
    let _ = write!(s, r#"<text x="{l}" y="24" font-size="15" font-weight="600" fill="{INK}">{}</text>"#, esc(title));
    let _ = write!(s, r#"<text x="{l}" y="42" fill="{MUTED}">{}</text>"#, esc(subtitle));
    let mut v = 0.0;
    while v <= ymax + 1e-9 {
        let yy = py(v);
        let _ = write!(s, r#"<line x1="{l}" x2="{}" y1="{yy:.1}" y2="{yy:.1}" stroke="{GRID}"/>"#, l + pw);
        let _ = write!(s, r#"<text x="{}" y="{:.1}" text-anchor="end" fill="{MUTED}">{}</text>"#, l - 6.0, yy + 4.0, fmt_num(v));
        v += step;
    }
    let mut xt: Vec<f64> = xs.clone();
    xt.sort_by(f64::total_cmp);
    xt.dedup();
    for x in xt {
        let label = if x.fract() == 0.0 { format!("{x:.0}") } else { fmt_num(x) };
        let _ = write!(s, r#"<text x="{:.1}" y="{}" text-anchor="middle" fill="{MUTED}">{label}</text>"#, px(x), t + ph + 16.0);
    }
    let _ = write!(s, r#"<text x="{}" y="{}" text-anchor="middle" fill="{MUTED}">{}</text>"#, l + pw / 2.0, t + ph + 34.0, esc(x_label));
    let _ = write!(
        s,
        r#"<text transform="translate(16,{}) rotate(-90)" text-anchor="middle" fill="{MUTED}">{}</text>"#,
        t + ph / 2.0,
        esc(y_label)
    );
    for (i, (name, color, dashed, pts)) in series.iter().enumerate() {
        let dash = if *dashed { r#" stroke-dasharray="6 4""# } else { "" };
        let path: Vec<String> = pts.iter().map(|p| format!("{:.1},{:.1}", px(p.0), py(p.1))).collect();
        if path.len() > 1 {
            let _ = write!(s, r#"<polyline points="{}" fill="none" stroke="{color}" stroke-width="2"{dash}/>"#, path.join(" "));
        }
        for p in pts {
            if p.3 > p.2 {
                let _ = write!(
                    s,
                    r#"<line x1="{0:.1}" x2="{0:.1}" y1="{1:.1}" y2="{2:.1}" stroke="{color}" stroke-width="1"/>"#,
                    px(p.0),
                    py(p.2),
                    py(p.3)
                );
            }
            let _ = write!(
                s,
                r#"<circle cx="{:.1}" cy="{:.1}" r="3.5" fill="{color}"><title>{}: {}</title></circle>"#,
                px(p.0),
                py(p.1),
                esc(name),
                fmt_num(p.1)
            );
        }
        let lx = l + (i % 2) as f64 * 290.0;
        let ly = h - 30.0 + (i / 2) as f64 * 18.0;
        let _ = write!(
            s,
            r#"<line x1="{lx}" x2="{}" y1="{}" y2="{}" stroke="{color}" stroke-width="2"{dash}/><text x="{}" y="{ly}" fill="{INK}">{}</text>"#,
            lx + 22.0,
            ly - 4.0,
            ly - 4.0,
            lx + 28.0,
            esc(name)
        );
    }
    s.push_str("</svg>\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_axis() {
        assert_eq!(nice_max(47.0), (50.0, 10.0));
        assert_eq!(nice_max(0.0), (1.0, 0.25));
        let (m, st) = nice_max(1234.0);
        assert!(m >= 1234.0 && st > 0.0);
    }

    #[test]
    fn charts_are_wellformed_svg() {
        let b = |v| Bar { value: v, min: v, max: v.map(|x: f64| x * 1.1) };
        let s = grouped_bars("t", "u", &["a".into(), "b · c".into()], &[b(Some(1.0)), b(None)], &[b(Some(2.0)), b(Some(3.0))], "s");
        assert!(s.starts_with("<svg") && s.trim_end().ends_with("</svg>"));
        assert!(s.contains("N/A"));
        let l = lines("t", "x", "y", "s", &[("J".into(), JAVA, false, vec![(1.0, 2.0, 1.5, 2.5), (10.0, 3.0, 3.0, 3.0)])]);
        assert!(l.contains("polyline"));
    }
}
