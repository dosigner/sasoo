//! Local experiment plans copy recipe evidence without a new provider request.
use super::analysis::{AnalysisService, error_response};
use crate::{
    error::{Result, SasooError},
    storage::db::{Db, DbAccess, db_sql_error},
    types::PaperId,
};
use axum::{
    Json,
    extract::Request,
    http::Method,
    response::{IntoResponse, Response},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

const MODEL: &str = "local-recipe-v1";

fn missing_recipe() -> SasooError {
    SasooError::InvalidInput("Recipe not found. Run analysis first (Phase 3 required).".into())
}

fn texts(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn plan(recipe: &Value, title: &str, source: Value) -> Result<Value> {
    if recipe["skipped"] == true || recipe.get("_parse_error").is_some() {
        return Err(missing_recipe());
    }
    let steps: Vec<_> = texts(&recipe["steps"]).enumerate().map(|(i, text)| {
        json!({"step":i+1,"title":format!("단계 {}",i+1),"description":text,"duration":"","critical_params":[]})
    }).collect();
    if steps.is_empty()
        || recipe["steps"]
            .as_array()
            .is_none_or(|rows| rows.len() != steps.len())
    {
        return Err(SasooError::InvalidInput(
            "Recipe requires a nonempty list of procedure steps.".into(),
        ));
    }
    // Recipe lists contain names only. Leave unknown strings empty and do not
    // label equipment or materials as either required or optional.
    let equipment: Vec<_> = texts(&recipe["equipment"])
        .map(|name| json!({"name":name,"specification":""}))
        .collect();
    let materials: Vec<_> = texts(&recipe["materials"])
        .map(|name| json!({"name":name,"purity":"","supplier":"","quantity":""}))
        .collect();
    let difficulty = recipe["estimated_difficulty"]
        .as_str()
        .filter(|value| matches!(*value, "easy" | "moderate" | "hard"))
        .unwrap_or("");
    let mut warnings: Vec<_> = texts(&recipe["missing_info"])
        .map(|message| json!({"type":"missing_param","severity":"medium","message":message}))
        .collect();
    if let Some(note) = recipe["safety_notes"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        warnings.push(json!({"type":"safety","severity":"high","message":note}));
    }
    // Keep paper-wide parameters separate from individual steps. The recipe
    // does not say which step uses which value.
    let mut comments =
        vec!["저장된 Recipe를 정리한 초안이야. 각 조건은 논문 원문과 대조해 줘.".to_owned()];
    comments.extend(texts(&recipe["critical_notes"]).map(str::to_owned));
    for parameter in recipe["parameters"].as_array().into_iter().flatten() {
        if let (Some(name), Some(value)) = (parameter["name"].as_str(), parameter["value"].as_str())
        {
            let tag = match parameter["source_tag"].as_str() {
                Some("explicit") => "원문 기재",
                Some("inferred") => "추정",
                _ => "출처 미확인",
            };
            let unit = parameter["unit"].as_str().unwrap_or("");
            comments.push(
                format!("[{tag}] {name} = {value} {unit}")
                    .trim_end()
                    .to_owned(),
            );
        }
    }
    Ok(json!({
        "title":recipe["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(title),
        "objective":recipe["objective"].as_str().unwrap_or(""),
        "equipment_checklist":equipment, "materials_checklist":materials,
        "estimated_total_time":recipe["estimated_total_time"].as_str().unwrap_or(""),
        "estimated_difficulty":difficulty,
        "procedure_steps":steps,"warnings":warnings,"mentor_comments":comments,
        "provenance":{"generator":MODEL,"source":source,"recipe_sha256":crate::analysis::stage::sha256_hex(recipe.to_string().as_bytes())}
    }))
}

async fn generate(service: &AnalysisService, paper: PaperId) -> Result<Value> {
    let db = service.db();
    if db.access() != DbAccess::ServerOwner {
        return Err(SasooError::Forbidden(
            "Experiment plan generation requires a writable library".into(),
        ));
    }
    let results = service.results(paper)?;
    let execution = results["status"]["execution_id"]
        .as_str()
        .map(str::to_owned);
    if execution.is_some()
        && !matches!(
            results["status"]["runtime_state"].as_str(),
            Some("completed" | "partial")
        )
    {
        return Err(SasooError::Conflict("Analysis is not settled".into()));
    }
    if execution.is_some()
        && !results["status"]["phases"]
            .as_array()
            .is_some_and(|phases| {
                phases
                    .iter()
                    .any(|p| p["phase"] == "recipe" && p["status"] == "completed")
            })
    {
        return Err(missing_recipe());
    }
    db.call(move |conn| {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let title: String = tx.query_row("SELECT title FROM papers WHERE id=?1", [paper.0], |r| r.get(0))
            .optional().map_err(db_sql_error)?.ok_or_else(|| SasooError::NotFound(format!("Paper {} not found.",paper.0)))?;
        let (recipe, source) = if let Some(execution) = execution {
            let valid: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_paper_epochs p JOIN runtime_executions e
                 ON p.current_execution_id=e.execution_id AND p.paper_id=e.paper_id
                 AND e.paper_epoch=p.paper_epoch AND e.source_sha256=p.source_sha256
                 WHERE p.paper_id=?1 AND e.execution_id=?2 AND e.state IN ('completed','partial'))",
                params![paper.0, execution], |r| r.get(0)).map_err(db_sql_error)?;
            if !valid {
                return Err(SasooError::Conflict("Analysis changed or is not settled".into()));
            }
            (results["current_results"]["recipe"].clone(),json!({"execution_id":execution}))
        } else {
            // Legacy rows are valid only before the first Rust execution.
            let active: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_paper_epochs WHERE paper_id=?1 AND current_execution_id IS NOT NULL)",[paper.0], |r| r.get(0)).map_err(db_sql_error)?;
            if active {
                return Err(SasooError::Conflict("Analysis changed".into()));
            }
            let (row, raw): (i64,String) = tx.query_row(
                "SELECT id,result FROM analysis_results WHERE paper_id=?1 AND phase='recipe' ORDER BY created_at DESC,id DESC LIMIT 1",
                [paper.0], |r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(db_sql_error)?.ok_or_else(missing_recipe)?;
            (serde_json::from_str(&raw).map_err(|_| missing_recipe())?,json!({"analysis_result_id":row}))
        };
        let content = plan(&recipe, &title, source)?;
        let id: i64 = tx.query_row(
            "INSERT INTO experiment_plans(paper_id,content,model_used,tokens_in,tokens_out,cost_usd)
             VALUES(?1,?2,?3,0,0,0.0) RETURNING id",params![paper.0,content.to_string(),MODEL],|r| r.get(0)).map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(json!({"id":id,"paper_id":paper.0,"content":content,"model_used":MODEL,"tokens_in":0,"tokens_out":0,"cost_usd":0.0}))
    }).await
}

async fn latest(db: &Db, paper: PaperId) -> Result<Value> {
    db.call(move |conn| {
        conn.query_row(
            "SELECT id,content,model_used,tokens_in,tokens_out,cost_usd,created_at FROM experiment_plans
             WHERE paper_id=?1 ORDER BY created_at DESC,id DESC LIMIT 1", [paper.0], |row| {
                let raw: String = row.get(1)?;
                let content = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_|json!({"raw":raw}));
                Ok(json!({"id":row.get::<_,i64>(0)?,"paper_id":paper.0,"content":content,
                    "model_used":row.get::<_,Option<String>>(2)?,"tokens_in":row.get::<_,Option<i64>>(3)?,
                    "tokens_out":row.get::<_,Option<i64>>(4)?,"cost_usd":row.get::<_,Option<f64>>(5)?,
                    "created_at":row.get::<_,Option<String>>(6)?}))
            }).optional().map_err(db_sql_error)?.ok_or_else(||SasooError::NotFound(format!("No experiment plan found for paper {}. Generate one first.",paper.0)))
    }).await
}

pub(crate) async fn dispatch(
    service: &AnalysisService,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    let id = path
        .strip_prefix("/api/analysis/")?
        .strip_suffix("/experiment-plan")?;
    let Ok(id) = id.parse::<i64>() else {
        return Some(error_response(SasooError::InvalidInput(
            "Invalid paper ID".into(),
        )));
    };
    let result = match *req.method() {
        Method::GET => match latest(service.db(), PaperId(id)).await {
            Err(SasooError::NotFound(_)) if req.uri().query() == Some("optional=true") => {
                Ok(Value::Null)
            }
            result => result,
        },
        Method::POST => generate(service, PaperId(id)).await,
        _ => return None,
    };
    Some(
        result
            .map(|value| Json(value).into_response())
            .unwrap_or_else(error_response),
    )
}
