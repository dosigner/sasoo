//! Reconcile a single analysis execution in the same snapshot as its stage rows.
use crate::{
    analysis::pricing::{frozen_request_estimate, reported_usage},
    error::Result,
    storage::db::db_sql_error,
    types::PaperId,
};
use rusqlite::{Connection, params};
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde_json::Value;

#[derive(Debug, PartialEq)]
pub(super) enum Usage {
    Stages,
    Replay(i64, i64),
    Live(i64, i64, Decimal),
    Unknown,
}

impl Usage {
    pub(super) fn reconcile(self, stages: Option<(i64, i64, f64)>) -> Option<(i64, i64, f64)> {
        match self {
            Self::Stages => stages,
            Self::Replay(input, output) => stages.filter(|&(i, o, _)| (i, o) == (input, output)),
            Self::Live(input, output, cost) => Some((input, output, cost.to_f64()?)),
            Self::Unknown => None,
        }
    }
}

pub(super) fn read(conn: &Connection, paper: PaperId, execution: &str) -> Result<Usage> {
    // Extract only accounting fields. Payloads can contain the full model output.
    let mut stmt=conn.prepare("
        SELECT r.state,r.terminal,p.state,
          CASE WHEN json_valid(r.spec_json) THEN json_object(
            'model',json_extract(r.spec_json,'$.spec.model'),
            'operation',json_extract(r.spec_json,'$.spec.instructions') IN ('gemini_files_upload','gemini_files_poll')
              AND json_extract(r.spec_json,'$.spec.max_output_tokens')=1,
            'cached_input_usd_per_million',json_extract(r.spec_json,'$.cached_input_usd_per_million'),
            'input_usd_per_million',json_extract(r.spec_json,'$.input_usd_per_million'),
            'output_usd_per_million',json_extract(r.spec_json,'$.output_usd_per_million')) END,
          CASE WHEN u.usage_state='reported' AND json_valid(u.payload_json)
            THEN CASE WHEN json_extract(u.payload_json,'$.request_id')=r.request_id
              AND json_extract(u.payload_json,'$.terminal')=r.terminal
              THEN u.payload_json -> '$.usage' END END,
          p.provider, (SELECT COUNT(*) FROM runtime_usage_events e WHERE e.request_id=r.request_id)
        FROM runtime_requests r
        LEFT JOIN runtime_usage_events u ON u.request_id=r.request_id
        LEFT JOIN runtime_permits p ON p.request_id=r.request_id
        WHERE r.paper_id=?1 AND r.execution_id=?2").map_err(db_sql_error)?;
    let mut rows = stmt
        .query(params![paper.0, execution])
        .map_err(db_sql_error)?;
    let mut total = Usage::Stages;
    while let Some(row) = rows.next().map_err(db_sql_error)? {
        let text = |col: usize| row.get_ref(col).ok()?.as_str().ok();
        let parse = |col| {
            text(col)
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or_default()
        };
        if text(0) != Some("settled")
            || text(1) != Some("complete")
            || row.get::<_, i64>(6).map_err(db_sql_error)? != 1
        {
            return Ok(Usage::Unknown);
        }
        let spec = parse(3);
        if text(2) == Some("settled_usage_unknown")
            && text(5) == Some("gemini")
            && spec["operation"] == 1
        {
            continue;
        }
        let event = parse(4);
        let Ok(usage) = reported_usage(&event) else {
            return Ok(Usage::Unknown);
        };
        if event["state"] != "reported" || !spec["model"].is_string() {
            return Ok(Usage::Unknown);
        }
        let (i, o) = match &total {
            Usage::Stages => (0, 0),
            Usage::Replay(i, o) | Usage::Live(i, o, _) => (*i, *o),
            Usage::Unknown => return Ok(Usage::Unknown),
        };
        let add = |a: i64, b: u64| a.checked_add(i64::try_from(b).ok()?);
        let (Some(i), Some(o)) = (add(i, usage.tokens_in), add(o, usage.tokens_out)) else {
            return Ok(Usage::Unknown);
        };
        total = match (text(2), total) {
            // Offline requests have no paid permit. Only use the stored stage estimate
            // when all request token totals agree with the published stages.
            (None, Usage::Stages | Usage::Replay(..))
                if spec["input_usd_per_million"].is_null()
                    && spec["output_usd_per_million"].is_null() =>
            {
                Usage::Replay(i, o)
            }
            (Some("settled_known" | "over_budget"), prior @ (Usage::Stages | Usage::Live(..))) => {
                let prior = if let Usage::Live(_, _, cost) = prior {
                    cost
                } else {
                    Decimal::ZERO
                };
                let Some(cost) =
                    frozen_request_estimate(&spec, &usage).and_then(|c| prior.checked_add(c))
                else {
                    return Ok(Usage::Unknown);
                };
                Usage::Live(i, o, cost)
            }
            _ => return Ok(Usage::Unknown),
        };
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../migrations/0001_runtime.sql"))
            .unwrap();
        db.execute_batch(r#"
            INSERT INTO runtime_requests(request_id,paper_id,execution_id,state,terminal,spec_json)
              VALUES ('a',1,'run','settled','complete','{"spec":{"model":"test"},"input_usd_per_million":"1","output_usd_per_million":"2"}'),
                     ('b',1,'other','outcome_unknown',NULL,'{}');
            INSERT INTO runtime_usage_events VALUES('event','a','hash','{"request_id":"a","terminal":"complete","usage":{"state":"reported","tokens_in":1000,"tokens_out":200}}','reported',0);
            INSERT INTO runtime_permits VALUES('a','openai','live_validation','99','test','settled_known',0);
        "#).unwrap();
        db
    }

    #[test]
    fn helium_cache_discount_uses_the_rate_saved_at_dispatch() {
        let db = fixture();
        db.execute_batch("UPDATE runtime_requests SET spec_json=json_set(spec_json,'$.spec.model','gemini-helium','$.cached_input_usd_per_million','0.075','$.input_usd_per_million','1.5','$.output_usd_per_million','7.5');
        UPDATE runtime_usage_events SET payload_json=json_set(payload_json,'$.usage.tokens_cached',800)").unwrap();
        let total = || {
            read(&db, PaperId(1), "run")
                .unwrap()
                .reconcile(Some((1000, 200, 99.)))
        };
        assert_eq!(total(), Some((1000, 200, 0.00186)));
        db.execute_batch("UPDATE runtime_requests SET spec_json=json_remove(spec_json,'$.cached_input_usd_per_million')").unwrap();
        assert_eq!(total(), None);
    }

    #[test]
    fn live_requests_use_frozen_rates_once_and_preserve_zero() {
        let db = fixture();
        let totals = || {
            read(&db, PaperId(1), "run")
                .unwrap()
                .reconcile(Some((1000, 200, 99.)))
        };
        assert_eq!(totals(), Some((1000, 200, 0.0014)));
        db.execute_batch("UPDATE runtime_usage_events SET payload_json=json_set(payload_json,'$.usage.tokens_in',0,'$.usage.tokens_out',0)").unwrap();
        assert_eq!(totals(), Some((0, 0, 0.)));
        db.execute_batch("UPDATE runtime_requests SET spec_json=json_remove(spec_json,'$.input_usd_per_million')").unwrap();
        assert_eq!(totals(), None);
    }

    #[test]
    fn unresolved_or_inconsistent_requests_do_not_fall_back_to_stages() {
        for sql in [
            "DELETE FROM runtime_usage_events",
            "UPDATE runtime_requests SET state='dispatched'",
            "UPDATE runtime_usage_events SET payload_json='{'",
            "UPDATE runtime_usage_events SET payload_json=json_set(payload_json,'$.request_id','other')",
            "UPDATE runtime_usage_events SET usage_state='conflicting'",
            "INSERT INTO runtime_usage_events SELECT 'another',request_id,'other',payload_json,usage_state,1 FROM runtime_usage_events",
            "UPDATE runtime_permits SET state='reserved'",
        ] {
            let db = fixture();
            db.execute_batch(sql).unwrap();
            assert_eq!(
                read(&db, PaperId(1), "run").unwrap(),
                Usage::Unknown,
                "{sql}"
            );
        }
        assert_eq!(Usage::Replay(12, 5).reconcile(Some((12, 4, 1.))), None);
        assert_eq!(Usage::Replay(0, 0).reconcile(None), None);
    }
}
