//! Results files in the `mcrs-bench/1` schema (docs/bench-results-schema.md), plus the additive
//! fields documented there (`min`, `max`, `n`, `na` per side; `group`, `note` per metric).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::stats::summarize;

pub const SCHEMA: &str = "mcrs-bench/1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Impl {
    Java,
    Rust,
}

impl Impl {
    pub fn name(self) -> &'static str {
        match self {
            Impl::Java => "java",
            Impl::Rust => "rust",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Side {
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<f64>,
    #[serde(default)]
    pub stddev: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<usize>,
    /// Why there is no value (side cannot run the workload, or every attempt failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub na: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Metric {
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    pub better: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub java: Option<Side>,
    pub rust: Option<Side>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Series {
    pub name: String,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub x_unit: Option<String>,
    #[serde(default)]
    pub java: Vec<[f64; 2]>,
    #[serde(default)]
    pub rust: Vec<[f64; 2]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResultFile {
    pub schema: String,
    pub suite: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub timestamp: Option<String>,
    #[serde(default)]
    pub conditions: Value,
    pub metrics: Vec<Metric>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub series: Vec<Series>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Metric definition registered before samples are added.
#[derive(Clone, Debug)]
pub struct MetricDef {
    pub label: String,
    pub unit: String,
    pub higher_is_better: bool,
    pub group: String,
    pub note: Option<String>,
}

#[derive(Default)]
struct Acc {
    samples: Vec<f64>,
    na: Option<String>,
    failures: Vec<String>,
}

/// Collects samples per (metric, implementation) during a run, preserving metric order.
#[derive(Default)]
pub struct Recorder {
    order: Vec<String>,
    defs: BTreeMap<String, MetricDef>,
    data: BTreeMap<(String, Impl), Acc>,
}

impl Recorder {
    pub fn def(&mut self, name: &str, label: &str, unit: &str, higher_is_better: bool, group: &str, note: Option<&str>) {
        if !self.defs.contains_key(name) {
            self.order.push(name.to_owned());
        }
        self.defs.insert(
            name.to_owned(),
            MetricDef {
                label: label.to_owned(),
                unit: unit.to_owned(),
                higher_is_better,
                group: group.to_owned(),
                note: note.map(str::to_owned),
            },
        );
    }

    pub fn add(&mut self, name: &str, imp: Impl, v: f64) {
        debug_assert!(self.defs.contains_key(name), "metric {name} not defined");
        self.data.entry((name.to_owned(), imp)).or_default().samples.push(v);
    }

    pub fn add_opt(&mut self, name: &str, imp: Impl, v: Option<f64>) {
        if let Some(v) = v {
            self.add(name, imp, v);
        }
    }

    /// Mark one side as not applicable (it cannot run this workload).
    pub fn na(&mut self, name: &str, imp: Impl, reason: &str) {
        self.data.entry((name.to_owned(), imp)).or_default().na = Some(reason.to_owned());
    }

    /// Record a failed attempt (kept as a note on the side when no sample exists).
    pub fn fail(&mut self, name: &str, imp: Impl, reason: &str) {
        self.data.entry((name.to_owned(), imp)).or_default().failures.push(reason.to_owned());
    }

    pub fn metrics(&self) -> Vec<Metric> {
        self.order
            .iter()
            .map(|name| {
                let d = &self.defs[name];
                let side = |imp: Impl| -> Option<Side> {
                    let acc = self.data.get(&(name.clone(), imp))?;
                    let s = summarize(&acc.samples);
                    let na = acc.na.clone().or_else(|| {
                        (s.is_none() && !acc.failures.is_empty()).then(|| format!("all attempts failed: {}", acc.failures.join("; ")))
                    });
                    Some(Side {
                        value: s.as_ref().map(|s| s.mean),
                        samples: acc.samples.clone(),
                        stddev: s.as_ref().and_then(|s| s.stddev),
                        min: s.as_ref().map(|s| s.min),
                        max: s.as_ref().map(|s| s.max),
                        n: s.as_ref().map(|s| s.n),
                        na,
                    })
                };
                Metric {
                    name: name.clone(),
                    label: Some(d.label.clone()),
                    unit: Some(d.unit.clone()),
                    better: if d.higher_is_better { "higher" } else { "lower" }.into(),
                    group: Some(d.group.clone()),
                    note: d.note.clone(),
                    java: side(Impl::Java),
                    rust: side(Impl::Rust),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorder_builds_schema_metrics() {
        let mut r = Recorder::default();
        r.def("tps", "TPS", "ticks/s", true, "tick", None);
        r.add("tps", Impl::Java, 19.0);
        r.add("tps", Impl::Java, 21.0);
        r.na("tps", Impl::Rust, "cannot");
        let m = r.metrics();
        assert_eq!(m.len(), 1);
        let j = m[0].java.as_ref().unwrap();
        assert_eq!(j.value, Some(20.0));
        assert_eq!(j.n, Some(2));
        let rs = m[0].rust.as_ref().unwrap();
        assert_eq!(rs.value, None);
        assert_eq!(rs.na.as_deref(), Some("cannot"));
        let v = serde_json::to_value(ResultFile {
            schema: SCHEMA.into(),
            suite: "s".into(),
            title: None,
            description: None,
            timestamp: None,
            conditions: Value::Null,
            metrics: m,
            series: vec![],
            notes: None,
        })
        .unwrap();
        assert_eq!(v["metrics"][0]["better"], "higher");
        assert!(v["metrics"][0]["rust"]["value"].is_null());
    }
}
