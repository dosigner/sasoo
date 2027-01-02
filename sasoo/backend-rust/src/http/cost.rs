//! Historical estimates from persisted analysis rows and dispatched requests.
use super::{analysis::error_response, library::LibraryReader};
use crate::{
    analysis::pricing::{frozen_request_estimate, reported_usage},
    error::{Result, SasooError},
    storage::db::db_sql_error,
};
use axum::{
    Json,
    extract::Request,
    http::Method,
    response::{IntoResponse, Response},
};
use rusqlite::Connection;
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Group {
    calls: usize,
    known: Decimal,
    unknown: usize,
    input: u64,
    output: u64,
    missing_tokens: usize,
    papers: BTreeSet<i64>,
    breakdown: BTreeMap<String, Decimal>,
    missing: BTreeMap<String, usize>,
}

struct Entry {
    paper: Option<i64>,
    month: String,
    provider: String,
    model: String,
    phase: String,
    cost: Option<Decimal>,
    tokens: Option<(u64, u64)>,
}

fn overflow() -> SasooError {
    SasooError::Incomplete("Cost ledger exceeds numeric limits".into())
}

impl Group {
    fn add(&mut self, row: &Entry, key: Option<&str>) -> Result<()> {
        self.calls += 1;
        self.papers.extend(row.paper);
        if let Some(cost) = row.cost {
            self.known = self.known.checked_add(cost).ok_or_else(overflow)?;
            if let Some(k) = key {
                let n = self.breakdown.entry(k.into()).or_default();
                *n = n.checked_add(cost).ok_or_else(overflow)?;
            }
        } else {
            self.unknown += 1;
            if let Some(k) = key {
                *self.missing.entry(k.into()).or_default() += 1;
            }
        }
        if let Some((input, output)) = row.tokens {
            self.input = self.input.checked_add(input).ok_or_else(overflow)?;
            self.output = self.output.checked_add(output).ok_or_else(overflow)?;
        } else {
            self.missing_tokens += 1;
        }
        Ok(())
    }

    fn values(&self) -> BTreeMap<&str, f64> {
        self.breakdown
            .iter()
            .map(|(k, v)| (k.as_str(), usd(*v)))
            .collect()
    }

    fn total(&self) -> Option<f64> {
        (self.unknown == 0).then(|| usd(self.known))
    }

    fn stats(&self) -> Value {
        json!({"calls":self.calls,"known_cost_usd":usd(self.known),"unknown_cost_count":self.unknown,
               "cost_usd":self.total(),"tokens_in":(self.missing_tokens==0).then_some(self.input),
               "tokens_out":(self.missing_tokens==0).then_some(self.output),
               "known_tokens_in":self.input,"known_tokens_out":self.output,"unknown_token_count":self.missing_tokens,
               "papers_analyzed":self.papers.len()})
    }
}

fn usd(v: Decimal) -> f64 {
    v.to_f64().expect("decimal range fits f64")
}

#[derive(Default)]
struct Summary {
    all: Group,
    months: BTreeMap<String, Group>,
    papers: BTreeMap<i64, Group>,
    models: BTreeMap<(String, String), Group>,
    providers: BTreeMap<String, Group>,
}

impl Summary {
    fn record(&mut self, row: Entry) -> Result<()> {
        self.all.add(&row, None)?;
        self.months
            .entry(row.month.clone())
            .or_default()
            .add(&row, Some(&row.model))?;
        if let Some(id) = row.paper {
            self.papers
                .entry(id)
                .or_default()
                .add(&row, Some(&row.phase))?;
        }
        self.models
            .entry((row.provider.clone(), row.model.clone()))
            .or_default()
            .add(&row, None)?;
        self.providers
            .entry(row.provider.clone())
            .or_default()
            .add(&row, None)
    }

    fn render(mut self, titles: BTreeMap<i64, String>, month: String) -> Value {
        let mut current = self.months.entry(month.clone()).or_default().stats();
        current["month"] = json!(month);
        let months:Vec<_>=self.months.iter().map(|(k,g)|json!({"month":k,"total_usd":g.total(),
            "known_cost_usd":usd(g.known),"unknown_cost_count":g.unknown,"papers_analyzed":g.papers.len(),
            "tokens_in":g.input,"tokens_out":g.output,"unknown_token_count":g.missing_tokens,
            "by_model":g.values(),"by_model_unknown":g.missing})).collect();
        let mut papers: Vec<_> = self.papers.iter().collect();
        papers.sort_by_key(|(_, g)| std::cmp::Reverse(g.known));
        let papers: Vec<_> = papers
            .into_iter()
            .map(|(id, g)| {
                json!({"paper_id":id,
            "title":titles.get(id).map_or("Deleted paper",String::as_str),
            "total_usd":usd(g.known),"known_cost_usd":usd(g.known),"complete_cost_usd":g.total(),
            "unknown_cost_count":g.unknown,"tokens_in":g.input,"tokens_out":g.output,
            "unknown_token_count":g.missing_tokens,"phases":g.values(),"phases_unknown":g.missing})
            })
            .collect();
        let models:Vec<_>=self.models.iter().map(|((provider,model),g)|json!({"model":model,"provider":provider,
            "calls":g.calls,"cost_usd":usd(g.known),"known_cost_usd":usd(g.known),"complete_cost_usd":g.total(),
            "unknown_cost_count":g.unknown,"tokens_in":g.input,"tokens_out":g.output,"unknown_token_count":g.missing_tokens})).collect();
        let providers: Vec<_> = self
            .providers
            .iter()
            .map(|(provider, g)| {
                let mut v = g.stats();
                v["provider"] = json!(provider);
                v
            })
            .collect();
        let all = &self.all;
        let state = if all.calls == 0 {
            "known_empty"
        } else if all.unknown == all.calls {
            "unknown"
        } else if all.unknown > 0 {
            "partial"
        } else {
            "known"
        };
        json!({"accounting_state":state,"cost_basis":"recorded_cost_or_dispatch_rate_estimate",
            "monthly_costs":months,"per_paper_costs":papers,"by_model":models,"by_provider":providers,
            "current_month":current,"totals":{"total_papers":titles.len(),"papers_analyzed":papers.len(),
            "calls":all.calls,"total_cost_usd":all.total(),"known_cost_usd":usd(all.known),"unknown_cost_count":all.unknown,
            "avg_cost_per_paper":all.total().map(|v|v/titles.len().max(1) as f64),
            "total_tokens_in":(all.missing_tokens==0).then_some(all.input),
            "total_tokens_out":(all.missing_tokens==0).then_some(all.output),
            "known_tokens_in":all.input,"known_tokens_out":all.output,"unknown_token_count":all.missing_tokens},
            "efficiency":null})
    }
}

#[derive(Default)]
struct Period {
    month: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

impl Period {
    fn parse(raw: &str) -> Result<Self> {
        let invalid = || {
            SasooError::InvalidInput("Expected a valid UTC month (YYYY-MM) and from <= to".into())
        };
        let mut p = Period::default();
        for pair in raw.split('&').filter(|v| !v.is_empty()) {
            let (key, value) = pair.split_once('=').ok_or_else(invalid)?;
            let slot = match key {
                "month" => &mut p.month,
                "from" => &mut p.from,
                "to" => &mut p.to,
                _ => return Err(invalid()),
            };
            let value = percent_encoding::percent_decode_str(value)
                .decode_utf8()
                .map_err(|_| invalid())?;
            let (year, m) = value.split_once('-').ok_or_else(invalid)?;
            if year.len() != 4
                || !year.bytes().all(|c| c.is_ascii_digit())
                || year == "0000"
                || m.len() > 2
                || !m.bytes().all(|c| c.is_ascii_digit())
                || slot.is_some()
            {
                return Err(invalid());
            }
            let n = m
                .parse::<u8>()
                .ok()
                .filter(|x| (1..=12).contains(x))
                .ok_or_else(invalid)?;
            *slot = Some(format!("{year}-{n:02}"));
        }
        if p.from
            .as_ref()
            .zip(p.to.as_ref())
            .is_some_and(|(a, b)| a > b)
            || p.month.as_ref().is_some_and(|m| !p.includes(m))
        {
            return Err(invalid());
        }
        Ok(p)
    }

    fn includes(&self, m: &str) -> bool {
        if m.is_empty() {
            return self.from.is_none() && self.to.is_none();
        }
        self.from.as_deref().is_none_or(|v| m >= v) && self.to.as_deref().is_none_or(|v| m <= v)
    }
}

fn legacy_provider(model: &str) -> &'static str {
    if model.starts_with("gpt-") {
        "openai"
    } else if model.starts_with("gemini-") {
        "gemini"
    } else if model.starts_with("claude-") {
        "anthropic"
    } else if model.starts_with("local-") {
        "local"
    } else {
        "unknown"
    }
}

fn request_rows(conn: &Connection, summary: &mut Summary, period: &Period) -> Result<()> {
    // A conflicting event is one unresolved request. Never count the join twice.
    let mut stmt=conn.prepare("
        WITH events AS (
          SELECT request_id,COUNT(*) AS n,MIN(event_id) AS event FROM runtime_usage_events GROUP BY request_id
        )
        SELECT r.paper_id,COALESCE(strftime('%Y-%m',COALESCE(r.dispatched_at_ms,r.created_at_ms)/1000.0,'unixepoch'),''),
          CASE WHEN json_valid(r.spec_json) THEN json_object(
            'provider',json_extract(r.spec_json,'$.spec.provider'),
            'model',json_extract(r.spec_json,'$.spec.model'),
            'purpose',json_extract(r.spec_json,'$.purpose'),
            'cached_input_usd_per_million',json_extract(r.spec_json,'$.cached_input_usd_per_million'),
            'input_usd_per_million',json_extract(r.spec_json,'$.input_usd_per_million'),
            'output_usd_per_million',json_extract(r.spec_json,'$.output_usd_per_million')) END,
          CASE WHEN (r.state='settled' OR (r.state='recovery_unknown' AND EXISTS (
            SELECT 1 FROM runtime_permits p WHERE p.request_id=r.request_id
              AND p.class IN ('interactive','live_validation') AND p.state IN ('settled_known','over_budget')
          ))) AND e.n=1 AND u.usage_state='reported' AND json_valid(u.payload_json)
            THEN json_extract(u.payload_json,'$.usage') END,
          CASE WHEN json_valid(u.payload_json) THEN u.payload_json -> '$.content.cost_usd' END,
          CASE WHEN r.state='settled' AND r.terminal='complete' AND e.n=1
            AND json_valid(r.spec_json)
            AND json_extract(r.spec_json,'$.spec.instructions') IN ('gemini_files_upload','gemini_files_poll')
            AND json_extract(r.spec_json,'$.spec.max_output_tokens')=1
            AND EXISTS (
              SELECT 1 FROM runtime_permits p WHERE p.request_id=r.request_id
                AND p.provider='gemini' AND p.state='settled_usage_unknown'
            ) THEN 1 ELSE 0 END
        FROM runtime_requests r LEFT JOIN events e ON e.request_id=r.request_id
        LEFT JOIN runtime_usage_events u ON u.event_id=e.event
        WHERE r.state!='prepared'").map_err(db_sql_error)?;
    let rows = stmt
        .query_map([], |r| {
            let is_free_gemini_files_op = r.get::<_, i64>(5)? == 1;
            if is_free_gemini_files_op {
                return Ok(None);
            }
            let parse = |i| {
                r.get::<_, Option<String>>(i)
                    .ok()
                    .flatten()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    .unwrap_or_default()
            };
            let spec = parse(2);
            let usage = parse(3);
            let provider = match spec["provider"].as_str() {
                Some("OpenAi" | "openai") => "openai",
                Some("Gemini" | "gemini") => "gemini",
                Some("Anthropic" | "anthropic") => "anthropic",
                _ => "unknown",
            };
            let usage = (usage["state"] == "reported")
                .then(|| reported_usage(&usage).ok())
                .flatten();
            let recorded = r.get::<_, Option<String>>(4)?;
            let cost = usage.as_ref().and_then(|u| {
                // Interactive settlement includes cache, long-context and image pricing.
                // An explicit null is an unresolved amount, even if the permit has rates.
                if spec["purpose"].is_string() && recorded.is_some() {
                    return amount(&parse(4));
                }
                frozen_request_estimate(&spec, u)
            });
            // Replayed requests without a rate snapshot are not live token evidence.
            let tokens = usage
                .filter(|_| {
                    spec["input_usd_per_million"].is_string()
                        || spec["input_usd_per_million"].is_number()
                        || spec["purpose"].is_string()
                })
                .map(|u| (u.tokens_in, u.tokens_out));
            Ok(Some(Entry {
                paper: r.get(0)?,
                month: r.get(1)?,
                provider: provider.into(),
                model: spec["model"].as_str().unwrap_or("unknown").into(),
                phase: spec["purpose"].as_str().unwrap_or("analysis").into(),
                cost,
                tokens,
            }))
        })
        .map_err(db_sql_error)?;
    for row in rows {
        let Some(row) = row.map_err(db_sql_error)? else {
            continue;
        };
        if period.includes(&row.month) {
            summary.record(row)?
        }
    }
    Ok(())
}

fn amount(value: &Value) -> Option<Decimal> {
    match value {
        Value::Number(n) => Decimal::from_str_exact(&n.to_string()).ok(),
        Value::String(s) => Decimal::from_str_exact(s).ok(),
        _ => None,
    }
    .filter(|v| *v >= Decimal::ZERO)
}

fn saved_rows(conn: &Connection, summary: &mut Summary, period: &Period) -> Result<()> {
    let mut stmt=conn.prepare("SELECT paper_id,COALESCE(strftime('%Y-%m',created_at),''),phase,model_used,cost_usd,tokens_in,tokens_out,
        CASE WHEN phase='visualization' THEN result END FROM analysis_results WHERE phase!='error' AND COALESCE(input_hash,'') NOT GLOB 'rust-export:*'").map_err(db_sql_error)?;
    let rows = stmt
        .query_map([], |r| {
            let model = r
                .get::<_, Option<String>>(3)?
                .unwrap_or_else(|| "unknown".into());
            let cost = r
                .get::<_, f64>(4)
                .ok()
                .filter(|v| *v >= 0.)
                .and_then(|v| Decimal::from_str_exact(&v.to_string()).ok());
            let token = |index: usize| {
                r.get::<_, i64>(index)
                    .ok()
                    .and_then(|v| u64::try_from(v).ok())
            };
            let tokens = token(5).zip(token(6));
            Ok((
                Entry {
                    paper: r.get(0)?,
                    month: r.get(1)?,
                    phase: r.get(2)?,
                    provider: legacy_provider(&model).into(),
                    model,
                    cost,
                    tokens,
                },
                r.get::<_, Option<String>>(7)?,
            ))
        })
        .map_err(db_sql_error)?;
    for row in rows {
        let (row, raw) = row.map_err(db_sql_error)?;
        if let Some(data) = raw
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(|v| v.get("cost_unknown_count").is_some())
        {
            let records = visual_requests(&data);
            if !records.is_empty() {
                for (i, request) in records.into_iter().enumerate() {
                    let month = request["at"]
                        .as_str()
                        .and_then(|s| s.get(..7))
                        .unwrap_or(&row.month);
                    if !period.includes(month) {
                        continue;
                    }
                    let model = request["model"].as_str().unwrap_or("unknown");
                    let cost = amount(&request["cost_usd"]);
                    summary.record(Entry {
                        paper: row.paper,
                        month: month.into(),
                        phase: row.phase.clone(),
                        model: model.into(),
                        provider: legacy_provider(model).into(),
                        cost,
                        tokens: if i == 0 { row.tokens } else { Some((0, 0)) },
                    })?;
                }
                continue;
            }
        }
        if period.includes(&row.month) {
            summary.record(row)?
        }
    }
    Ok(())
}

fn visual_requests(data: &Value) -> Vec<Value> {
    let mut records = Vec::<Value>::new();
    let mut seen = BTreeMap::<String, usize>::new();
    let mut add = |v: &Value| {
        if !v.is_object() {
            return;
        }
        if let Some(id) = v["id"].as_str().filter(|s| !s.is_empty()) {
            if let Some(i) = seen.get(id) {
                if amount(&records[*i]["cost_usd"]) != amount(&v["cost_usd"]) {
                    records[*i]["cost_usd"] = Value::Null
                }
                return;
            }
            seen.insert(id.into(), records.len());
        }
        records.push(v.clone())
    };
    for item in data["items"].as_array().into_iter().flatten() {
        if let Some(list) = item["requests"].as_array() {
            list.iter().for_each(&mut add);
        } else if !item["cost_usd"].is_null()
            || (item["status"] == "completed"
                && matches!(item["tool"].as_str(), Some("paperbanana" | "html")))
        {
            let id = item["id"]
                .as_str()
                .map(|id| format!("legacy-{id}-{}", item["tool"].as_str().unwrap_or("unknown")));
            add(&json!({"id":id,"model":item["model_used"],"cost_usd":item["cost_usd"]}));
        }
    }
    data["prior_requests"]
        .as_array()
        .into_iter()
        .flatten()
        .for_each(add);
    records
}

// Count saved phases, not provider retries. These are the same records Python reads.
fn legacy_efficiency(conn: &Connection) -> Result<Value> {
    let phases = conn
        .prepare(
            "SELECT phase, COUNT(*) FROM analysis_results WHERE phase != 'error' GROUP BY phase",
        )
        .map_err(db_sql_error)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db_sql_error)?
        .collect::<rusqlite::Result<BTreeMap<String, i64>>>()
        .map_err(db_sql_error)?;
    let (saved, estimated): (i64, f64) = conn
        .query_row(
            "SELECT COUNT(*), ROUND(TOTAL(estimated_cost_usd), 4) FROM analysis_cache_events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db_sql_error)?;
    let (repairs, reviews): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*) FILTER (WHERE repair_attempted = 1),
                COUNT(*) FILTER (WHERE review_required = 1) FROM tables",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db_sql_error)?;
    Ok(json!({
        "phase_call_counts": phases,
        "estimated_cached_calls_saved": saved,
        "estimated_cached_cost_usd_saved": estimated,
        "uncertain_table_repair_calls": repairs,
        "review_required_tables": reviews,
    }))
}

fn summary(conn: &mut Connection, period: Period, library_metrics: bool) -> Result<Value> {
    let tx = conn.transaction().map_err(db_sql_error)?;
    let titles = tx
        .prepare("SELECT id,title FROM papers")
        .map_err(db_sql_error)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db_sql_error)?
        .collect::<rusqlite::Result<BTreeMap<i64, String>>>()
        .map_err(db_sql_error)?;
    let mut summary = Summary::default();
    request_rows(&tx, &mut summary, &period)?;
    saved_rows(&tx, &mut summary, &period)?;
    let now: String = tx
        .query_row("SELECT strftime('%Y-%m','now')", [], |r| r.get(0))
        .map_err(db_sql_error)?;
    // Table review flags have no timestamps. Avoid all-time counts on a filtered dashboard.
    let efficiency = if library_metrics && period.from.is_none() && period.to.is_none() {
        legacy_efficiency(&tx)?
    } else {
        Value::Null
    };
    let month = period
        .month
        .or(period.to)
        .unwrap_or_else(|| period.from.map_or(now.clone(), |start| start.max(now)));
    tx.commit().map_err(db_sql_error)?;
    let mut report = summary.render(titles, month);
    report["efficiency"] = efficiency;
    Ok(report)
}

pub(crate) async fn dispatch(
    reader: &LibraryReader,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    if path != "/api/settings/cost" || req.method() != Method::GET || reader.runtime.is_none() {
        return None;
    }
    let library_metrics = reader.supports_mutation();
    let result = match Period::parse(req.uri().query().unwrap_or("")) {
        Ok(period) => {
            reader
                .db
                .call(move |conn| summary(conn, period, library_metrics))
                .await
        }
        Err(error) => Err(error),
    };
    Some(match result {
        Ok(value) => Json(value).into_response(),
        Err(e) => error_response(e),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(conn: &mut Connection, period: Period) -> Result<Value> {
        super::summary(conn, period, true)
    }

    #[test]
    fn library_efficiency_counts_only_saved_non_error_phases_and_cache_events() {
        let mut db = database();
        db.execute_batch(
            "INSERT INTO analysis_results(paper_id,phase,result) VALUES
          (1,'screening','{}'), (2,'screening','{}'), (1,'error','{}');
          INSERT INTO analysis_cache_events(paper_id,phase,estimated_cost_usd)
          VALUES(1,'screening',0.00324),(2,'screening',NULL);
          INSERT INTO tables(paper_id,repair_attempted,review_required)
          VALUES (1,1,0),(1,1,1),(2,0,0);",
        )
        .unwrap();
        let report = summary(&mut db, Period::default()).unwrap();
        assert_eq!(
            report["efficiency"],
            json!({
                "phase_call_counts":{"screening":2},
                "estimated_cached_calls_saved":2,
                "estimated_cached_cost_usd_saved":0.0032,
                "uncertain_table_repair_calls":2,
                "review_required_tables":1
            })
        );
        assert!(super::summary(&mut db, Period::default(), false).unwrap()["efficiency"].is_null());
        assert!(
            summary(&mut db, Period::parse("from=2026-01").unwrap()).unwrap()["efficiency"]
                .is_null()
        );
    }

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../tests/fixtures/legacy/schema.sql"))
            .unwrap();
        db.execute_batch(include_str!("../../migrations/0001_runtime.sql"))
            .unwrap();
        db.execute_batch("INSERT INTO papers(id,title,folder_name) VALUES(1,'A','a'),(2,'B','b');")
            .unwrap();
        db
    }

    fn add(db: &Connection, id: &str, state: &str, input: Value, provider: &str) {
        let spec = json!({"spec":{"provider":provider,"model":"same-model","input":{"secret_marker":"private"}},"purpose":"chat","input_usd_per_million":input,"output_usd_per_million":"5","reservation_usd":"99"});
        db.execute("INSERT INTO runtime_requests(request_id,paper_id,state,spec_json,created_at_ms) VALUES(?1,1,?2,?3,unixepoch('2026-11-30 23:59:59')*1000)",rusqlite::params![id,state,spec.to_string()]).unwrap();
        if state == "settled" {
            let payload = json!({"usage":{"state":"reported","tokens_in":1000,"tokens_out":100}});
            db.execute(
                "INSERT INTO runtime_usage_events VALUES(?1,?1,'hash',?2,'reported',0)",
                rusqlite::params![id, payload.to_string()],
            )
            .unwrap();
        }
    }

    #[test]
    fn frozen_rates_and_recorded_amounts_survive_month_boundaries() {
        let mut db = database();
        add(&db, "a", "settled", json!("1.5"), "OpenAi");
        add(&db, "b", "settled", json!("2.5"), "OpenAi");
        db.execute_batch("INSERT INTO analysis_results(paper_id,phase,result,model_used,tokens_in,tokens_out,cost_usd,created_at) VALUES(2,'recipe','{}','gemini-3.8-flash',1000,50,7.123,'2026-12-01');").unwrap();
        let result = summary(&mut db, Period::parse("from=2026-11&to=2026-12").unwrap()).unwrap();
        assert_eq!(result["totals"]["total_cost_usd"], 7.128);
        assert_eq!(result["current_month"]["cost_usd"], 7.123);
        assert_eq!(result["monthly_costs"][0]["total_usd"], 0.005);
        assert_eq!(result["per_paper_costs"][0]["paper_id"], 2);
        assert_eq!(result["totals"]["total_tokens_in"], 3000);
        assert!(!result.to_string().contains("private"));
        let filtered = summary(&mut db, Period::parse("to=2026-11").unwrap()).unwrap();
        assert_eq!(filtered["totals"]["total_cost_usd"], 0.005);
        assert_eq!(filtered["totals"]["avg_cost_per_paper"], 0.0025);
        assert_eq!(filtered["by_model"][0]["calls"], 2);
    }

    #[test]
    fn recovery_preserves_unknown_execution_but_counts_verified_late_usage_once() {
        let mut db = database();
        add(&db, "late", "settled", json!("1.5"), "OpenAi");
        db.execute_batch(
            "UPDATE runtime_requests SET state='recovery_unknown';
            INSERT INTO runtime_permits(request_id,class,policy_version,state,created_at_ms)
            VALUES('late','interactive','v1','remote_unknown',1);",
        )
        .unwrap();
        let pending = summary(&mut db, Period::default()).unwrap();
        assert_eq!(pending["totals"]["unknown_cost_count"], 1);
        db.execute_batch("UPDATE runtime_permits SET state='settled_known';")
            .unwrap();
        let report = summary(&mut db, Period::default()).unwrap();
        assert_eq!(report["totals"]["calls"], 1);
        assert_eq!(report["totals"]["total_cost_usd"], 0.002);
        assert_eq!(report["totals"]["total_tokens_in"], 1000);
    }

    #[test]
    fn unknown_pending_and_conflicts_never_turn_into_zero() {
        let mut db = database();
        add(&db, "never-sent", "prepared", json!(1), "OpenAi");
        assert_eq!(
            summary(&mut db, Period::default()).unwrap()["accounting_state"],
            "known_empty"
        );
        add(&db, "a", "settled", Value::Null, "Gemini");
        add(&db, "b", "dispatched", json!(1), "OpenAi");
        add(&db, "c", "settled", json!(1), "OpenAi");
        db.execute_batch(
            "INSERT INTO runtime_usage_events VALUES('other','c','hash2','{}','conflicting',1);",
        )
        .unwrap();
        let report = summary(&mut db, Period::parse("month=2026-11").unwrap()).unwrap();
        assert_eq!(report["accounting_state"], "unknown");
        assert_eq!(report["totals"]["unknown_cost_count"], 3);
        assert_eq!(report["totals"]["unknown_token_count"], 2);
        assert_eq!(report["by_model"].as_array().unwrap().len(), 2);
        assert_eq!(report["by_provider"][0]["tokens_in"], 1000);
        assert!(report["current_month"]["cost_usd"].is_null());
        assert!(report["totals"]["avg_cost_per_paper"].is_null());
        assert!(report["totals"]["total_cost_usd"].is_null());
        assert!(report["totals"]["total_tokens_in"].is_null());
        db.execute_batch("INSERT INTO analysis_results(paper_id,phase,result,model_used,tokens_in,tokens_out,cost_usd,created_at) VALUES(2,'recipe','{}','local-test',0,0,0.0,'2026-12-01');").unwrap();
        let report = summary(&mut db, Period::parse("month=2026-12").unwrap()).unwrap();
        assert_eq!(report["accounting_state"], "partial");
        assert_eq!(report["current_month"]["cost_usd"], 0.0);
        assert_eq!(report["current_month"]["unknown_cost_count"], 0);
    }

    #[test]
    fn visualization_request_history_counts_each_id_once() {
        let mut db = database();
        let record = json!({"id":"1","model":"gemini-image","at":"2026-12-01","cost_usd":0.75});
        let data = json!({"cost_unknown_count":1,"items":[{"requests":[record]}],"prior_requests":[record,{"id":"2","model":"gpt-6-luna","cost_usd":null}]});
        db.execute("INSERT INTO analysis_results(paper_id,phase,result,model_used,tokens_in,tokens_out,cost_usd,created_at) VALUES(2,'visualization',?1,'planner',100,10,0.75,'2026-11-30')",[data.to_string()]).unwrap();
        let report = summary(&mut db, Period::parse("month=2026-12").unwrap()).unwrap();
        assert_eq!(report["totals"]["calls"], 2);
        assert_eq!(report["totals"]["unknown_cost_count"], 1);
        assert_eq!(report["totals"]["known_cost_usd"], 0.75);
        assert_eq!(report["current_month"]["cost_usd"], 0.75);
    }

    #[test]
    fn settled_interactive_amount_overrides_estimates_including_explicit_null() {
        let mut db = database();
        for id in ["image", "cache", "unpriced", "free"] {
            add(&db, id, "settled", json!("8"), "OpenAi");
        }
        db.execute_batch(r#"UPDATE runtime_usage_events SET payload_json=json_set(payload_json,'$.content.cost_usd',
           CASE request_id WHEN 'image' THEN '0.027' WHEN 'cache' THEN 0.001 WHEN 'free' THEN '0.0' ELSE NULL END);"#).unwrap();
        let report = summary(&mut db, Period::default()).unwrap();
        assert_eq!(report["totals"]["known_cost_usd"], 0.028);
        assert_eq!(report["totals"]["unknown_cost_count"], 1);
        assert_eq!(report["totals"]["total_tokens_in"], 4000);
    }

    #[test]
    fn settled_gemini_files_operations_do_not_poison_cost_totals() {
        let mut db = database();
        add(&db, "inference", "settled", json!("1.5"), "Gemini");
        for (id, op) in [
            ("upload", "gemini_files_upload"),
            ("poll", "gemini_files_poll"),
        ] {
            let spec = json!({"spec":{"provider":"Gemini","model":"gemini-helium","instructions":op,"max_output_tokens":1}});
            db.execute(
                "INSERT INTO runtime_requests(request_id,paper_id,state,terminal,spec_json,created_at_ms) VALUES(?1,1,'settled','complete',?2,unixepoch('2026-12-01 00:00:00')*1000)",
                rusqlite::params![id, spec.to_string()],
            )
            .unwrap();
            db.execute(
                "INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms) VALUES(?1,'gemini','live_validation','0','v1','settled_usage_unknown',1)",
                [id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO runtime_usage_events VALUES(?1,?1,'hash','{\"usage\":{\"state\":\"unknown\"}}','unknown',1)",
                [id],
            )
            .unwrap();
        }
        let report = summary(&mut db, Period::default()).unwrap();
        assert_eq!(report["accounting_state"], "known");
        assert_eq!(report["totals"]["unknown_cost_count"], 0);
        assert_eq!(report["totals"]["calls"], 1);
        assert_eq!(report["totals"]["total_cost_usd"], 0.002);

        // Fail closed when a Gemini files operation is not cleanly complete.
        let bad_spec = json!({"spec":{"provider":"Gemini","model":"gemini-helium","instructions":"gemini_files_upload","max_output_tokens":1}});
        db.execute(
            "INSERT INTO runtime_requests(request_id,paper_id,state,terminal,spec_json,created_at_ms) VALUES('bad-upload',1,'settled','failed',?1,unixepoch('2026-12-01 00:00:00')*1000)",
            [bad_spec.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms) VALUES('bad-upload','gemini','live_validation','0','v1','settled_usage_unknown',1)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO runtime_usage_events VALUES('bad-upload','bad-upload','hash','{\"usage\":{\"state\":\"unknown\"}}','unknown',1)",
            [],
        )
        .unwrap();
        let report = summary(&mut db, Period::default()).unwrap();
        assert_eq!(report["totals"]["unknown_cost_count"], 1);
        assert!(report["totals"]["total_cost_usd"].is_null());

        // An inference request that carries the same instruction string stays counted.
        let inference = json!({"spec":{"provider":"Gemini","model":"gemini-helium","instructions":"gemini_files_poll","max_output_tokens":24000}});
        db.execute(
            "INSERT INTO runtime_requests(request_id,paper_id,state,terminal,spec_json,created_at_ms) VALUES('look-alike',1,'settled','complete',?1,unixepoch('2026-12-01 00:00:00')*1000)",
            [inference.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms) VALUES('look-alike','gemini','live_validation','1.75','v1','settled_usage_unknown',1)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO runtime_usage_events VALUES('look-alike','look-alike','hash','{\"usage\":{\"state\":\"unknown\"}}','unknown',1)",
            [],
        )
        .unwrap();
        let report = summary(&mut db, Period::default()).unwrap();
        assert_eq!(report["totals"]["unknown_cost_count"], 2);
    }

    #[test]
    fn invalid_or_inverted_months_are_rejected() {
        for raw in [
            "from=2026-12&to=2025-01",
            "month=2026-13",
            "month=2026-00",
            "month=2026-01&month=2026-02",
            "month=2026-02&from=2026-03",
        ] {
            assert!(Period::parse(raw).is_err());
        }
        assert_eq!(
            Period::parse("month=2026-1").unwrap().month.unwrap(),
            "2026-01"
        );
    }
}
