//! Performance advisor endpoints (feature D, read-only): `GET /instances/{id}/performance` and
//! the downloadable report `GET /instances/{id}/performance/report?format=md|json`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Actor, ApiResult, access, bad, internal};
use crate::advisor;
use crate::app::App;
use crate::rbac::Perm;

async fn build(app: &Arc<App>, inst: &Arc<crate::instance::Instance>) -> Value {
    let inp = advisor::collect(app, inst).await;
    let analysis = advisor::analyze(&inp);
    json!({
        "instance": inst.id(),
        "kind": inst.cfg.read().kind,
        "running": inp.running,
        "generated_at": crate::db::now_ms(),
        "analysis": analysis,
        "perf": inp.perf,
        "perf_error": inp.perf_error,
        "sample": inp.sample,
        "host": {
            "cpu_measured": inp.host.measured, "busy_pct": inp.host.busy_pct, "steal_pct": inp.host.steal_pct,
            "iowait_pct": inp.host.iowait_pct, "cores": inp.cores,
            "mem_total_bytes": inp.mem_total_bytes, "mem_available_bytes": inp.mem_available_bytes,
        },
        "memory_limit": {"bytes": inp.mem_limit_bytes, "source": inp.mem_limit_source},
        "java_tick": inp.java_tick.map(|(t, m, p)| json!({"tps": t, "mspt_avg": m, "mspt_p95": p})),
        "history_samples": inp.history.len(),
    })
}

pub async fn overview(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    Ok(Json(build(&app, &inst).await))
}

#[derive(Deserialize)]
pub struct ReportQuery {
    format: Option<String>,
}

pub async fn report(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<ReportQuery>,
) -> ApiResult<Response> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let fmt = q.format.as_deref().unwrap_or("md");
    if fmt != "md" && fmt != "json" {
        return Err(bad("format must be md or json"));
    }
    let v = build(&app, &inst).await;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let (body, ctype, ext) = if fmt == "json" {
        (serde_json::to_string_pretty(&v).map_err(internal)?, "application/json", "json")
    } else {
        let name = inst.cfg.read().name.clone();
        let at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S %Z").to_string();
        (
            advisor::markdown(&name, &at, &v["analysis"], v["perf"].as_object().map(|_| &v["perf"]), &v["sample"]),
            "text/markdown; charset=utf-8",
            "md",
        )
    };
    let mut r = body.into_response();
    r.headers_mut().insert(header::CONTENT_TYPE, ctype.parse().map_err(internal)?);
    r.headers_mut()
        .insert(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{id}-performance-{stamp}.{ext}\"").parse().map_err(internal)?);
    Ok(r)
}
