//! Publish verified Rust results to legacy readers without reissuing model requests.
use super::db::{Db, db_sql_error};
use crate::{
    error::{Result, SasooError},
    runtime::publish::read_checked_file,
    types::VersionId,
};
use rusqlite::{TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn invalid() -> SasooError {
    SasooError::Incomplete("Cannot verify the published result for Python".into())
}

pub(super) fn publish_for_python(db: &Db) -> Result<()> {
    db.owner_id()?;
    let root = db
        .path()
        .parent()
        .ok_or_else(invalid)?
        .join("analysis-artifacts");
    db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        {
            let mut select = tx.prepare(
                "SELECT l.paper_id, substr(l.resource_key,10), l.version_id, v.relative_path,
                        v.artifact_sha256, v.created_at_ms, v.execution_id, p.folder_name
                 FROM runtime_latest l JOIN papers p ON p.id=l.paper_id
                 LEFT JOIN runtime_artifact_versions v ON v.version_id=l.version_id AND
                    v.paper_id=l.paper_id AND v.resource_key=l.resource_key AND v.state='ready'
                 WHERE l.resource_key GLOB 'analysis/*' AND l.resource_key!='analysis/core_completion'
                   AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=l.paper_id)"
            ).map_err(db_sql_error)?;
            let mut rows = select.query([]).map_err(db_sql_error)?;
            while let Some(record) = rows.next().map_err(db_sql_error)? {
                let paper: i64 = record.get(0).map_err(db_sql_error)?;
                let phase: String = record.get(1).map_err(db_sql_error)?;
                let id: String = record.get(2).map_err(db_sql_error)?;
                let version = VersionId(Uuid::parse_str(&id).map_err(|_| invalid())?);
                let relative: String = record.get(3).map_err(db_sql_error)?;
                let hash: String = record.get(4).map_err(db_sql_error)?;
                let created: i64 = record.get(5).map_err(db_sql_error)?;
                if !root.symlink_metadata()?.is_dir() || root.canonicalize()? != root {
                    return Err(invalid());
                }
                let bytes = read_checked_file(&root, version, &relative, &hash)?;
                let row: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
                if row["phase"] != phase { return Err(invalid()); }
                let original = row["result"].as_str().ok_or_else(invalid)?;
                let value: Value = serde_json::from_str(original).map_err(|_| invalid())?;
                if !value.is_object() { return Err(invalid()); }
                #[cfg(feature="pdf-xberg-native")]
                let value = if phase == "visualization" {
                    let mut value = value;
                    let token: String = record.get(6).map_err(db_sql_error)?;
                    crate::http::visuals::apply_edits(&tx, crate::types::PaperId(paper), &token, &mut value)?;
                    let folder: String = record.get(7).map_err(db_sql_error)?;
                    export_visuals(root.parent().ok_or_else(invalid)?, &folder, &token, &mut value)?;
                    value
                } else { value };
                let result = value.to_string();
                let source = format!("rust-export:{id}:{:x}", Sha256::digest(&result));
                // Preserve existing Python history and never use a projection as a provider cache hit.
                tx.execute(
                    "INSERT INTO analysis_results(paper_id,phase,result,model_used,tokens_in,tokens_out,cost_usd,input_hash,created_at)
                     SELECT ?1,?2,?3,?4,?5,?6,?7,?8,datetime(?9/1000.0,'unixepoch')
                     WHERE NOT EXISTS(SELECT 1 FROM analysis_results WHERE paper_id=?1 AND phase=?2 AND input_hash=?8)",
                    params![paper,phase,result,row["model_used"].as_str(),row["tokens_in"].as_i64(),
                        row["tokens_out"].as_i64(),row["cost_usd"].as_f64(),source,created]
                ).map_err(db_sql_error)?;
            }
        }
        tx.commit().map_err(db_sql_error)
    })
}

#[cfg(feature = "pdf-xberg-native")]
fn export_visuals(
    root: &std::path::Path,
    folder: &str,
    token: &str,
    plan: &mut Value,
) -> Result<()> {
    use crate::{pdf::artifacts, runtime::synthetic_server::child_dir};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;
    use std::fs;

    artifacts::component(folder)?;
    let items = plan["items"].as_array_mut().ok_or_else(invalid)?;
    let mut planned = Vec::with_capacity(items.len());
    for item in items {
        let id = item["id"].as_i64().ok_or_else(invalid)?;
        let tool = item["tool"].as_str().ok_or_else(invalid)?;
        planned.push(json!({"id":id,"tool":tool}));
        if tool != "paperbanana" || item["status"] != "completed" {
            continue;
        }
        let encoded = item["image_url"]
            .as_str()
            .and_then(|url| url.strip_prefix("data:image/png;base64,"))
            .ok_or_else(invalid)?;
        crate::analysis::visualization::validate_png(encoded)?;
        let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
        let library = child_dir(root, "library", false)?;
        let paper = child_dir(&library, folder, false)?;
        let images = child_dir(&paper, "paperbanana", true)?;
        let name = format!("rust-{:x}.png", Sha256::digest(&bytes));
        let path = images.join(&name);
        if path.try_exists()? {
            if artifacts::read_bounded(&path, bytes.len() as u64)? != bytes {
                return Err(invalid());
            }
        } else {
            // A crash can leave a private staging file, never a partially written public PNG.
            let tmp = images.join(format!(".{}.tmp", Uuid::new_v4()));
            artifacts::write_new(&tmp, &bytes)?;
            fs::rename(tmp, &path)?;
            super::durability::sync_directory(&images)?;
        }
        item["image_path"] = json!(path);
        item["image_url"] = json!(format!("/static/library/{folder}/paperbanana/{name}"));
    }
    plan["planned_items"] = json!(planned);
    plan["run_token"] = json!(token);
    Ok(())
}
