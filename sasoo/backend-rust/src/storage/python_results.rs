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
                        v.artifact_sha256, v.created_at_ms, v.execution_id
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
