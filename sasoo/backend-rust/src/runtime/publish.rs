//! Analysis artifact staging and publication. Usage accounting is independent.
use crate::{
    analysis::{
        completion::validate_analysis_core,
        config::{ConfigInput, resolve_config},
        core_inputs::verify_core_inputs_with_authors,
        graph::{AnalysisPhase, InputCoverage, StageOutput},
        visual::VisualSnapshot,
    },
    error::{Result, SasooError},
    storage::{
        db::{Db, DbAccess, db_sql_error},
        reading_sessions::{ReadingSession, SessionId, publish_if_fenced, publish_if_fenced_conn},
    },
    types::{CommitScope, Hash256, Json, StageVerdict, VersionId},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub trait ArtifactValidator {
    fn validate(&self, value: &Json) -> StageVerdict;
}

#[derive(Clone)]
pub struct ArtifactProvenance {
    pub source_sha256: Hash256,
    pub config_sha256: Hash256,
    pub text_sha256: Hash256,
    pub input_sha256: Hash256,
}

pub struct StagedArtifact {
    scope: CommitScope,
    resource_key: String,
    path: PathBuf,
    digest: String,
    provenance: ArtifactProvenance,
    verdict: StageVerdict,
    version: VersionId,
}

pub struct AnalysisPublisher {
    db: Db,
    root: PathBuf,
    owner_id: String,
    worker_instance_id: Uuid,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    unix: (u64, u64, i64, i64),
}

fn file_stamp(path: &Path) -> Result<FileStamp> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(SasooError::Forbidden(
            "Completion input is not a regular file".into(),
        ));
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        unix: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
    })
}

fn validate(bytes: &[u8], validator: &dyn ArtifactValidator) -> Result<StageVerdict> {
    let value: Json = serde_json::from_slice(bytes)
        .map_err(|_| SasooError::Incomplete("Artifact is not valid JSON".into()))?;
    let verdict = validator.validate(&value);
    match &verdict {
        StageVerdict::Valid => Ok(verdict),
        StageVerdict::SkippedWithReason { reason } | StageVerdict::Partial { reason }
            if !reason.trim().is_empty() =>
        {
            Ok(verdict)
        }
        _ => Err(SasooError::Incomplete("Artifact failed validation".into())),
    }
}

fn durable_create(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    crate::storage::durability::sync_directory(
        path.parent()
            .ok_or_else(|| SasooError::InvalidInput("Artifact parent is missing".into()))?,
    )?;
    Ok(())
}

impl AnalysisPublisher {
    pub fn open(db: Db, root: PathBuf, owner_id: String, worker_instance_id: Uuid) -> Result<Self> {
        if db.access() != DbAccess::Worker || !root.is_absolute() || owner_id.is_empty() {
            return Err(SasooError::Forbidden(
                "A worker database, owner identity and absolute artifact root are required".into(),
            ));
        }
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        for name in ["staging", "results"] {
            let path = root.join(name);
            fs::create_dir_all(&path)?;
            if path.canonicalize()?.parent() != Some(root.as_path())
                || fs::symlink_metadata(&path)?.file_type().is_symlink()
            {
                return Err(SasooError::Forbidden(
                    "Artifact directory leaves its root".into(),
                ));
            }
        }
        Ok(Self {
            db,
            root,
            owner_id,
            worker_instance_id,
        })
    }

    pub(crate) fn paper_authors(&self, paper: crate::types::PaperId) -> Result<String> {
        self.db.blocking_call(move |conn| {
            conn.query_row(
                "SELECT COALESCE(authors,'') FROM papers WHERE id=?1",
                [paper.0],
                |row| row.get(0),
            )
            .map_err(db_sql_error)
        })
    }

    pub fn stage_artifact(
        &self,
        scope: &CommitScope,
        resource_key: &str,
        bytes: &[u8],
        provenance: ArtifactProvenance,
        validator: &dyn ArtifactValidator,
    ) -> Result<StagedArtifact> {
        if !matches!(
            resource_key,
            "analysis/screening"
                | "analysis/citation"
                | "analysis/visual"
                | "analysis/recipe"
                | "analysis/deep_dive"
                | "analysis/review_map"
                | "analysis/synthesis"
                | "analysis/visualization"
        ) {
            return Err(SasooError::InvalidInput(
                "Invalid artifact resource key".into(),
            ));
        }
        let verdict = validate(bytes, validator)?;
        let path = self
            .root
            .join("staging")
            .join(format!("{}.json", Uuid::new_v4()));
        durable_create(&path, bytes)?;
        Ok(StagedArtifact {
            scope: scope.clone(),
            resource_key: resource_key.into(),
            path,
            digest: digest(bytes),
            provenance,
            verdict,
            version: VersionId(Uuid::new_v4()),
        })
    }

    pub fn publish_checkpoint(
        &self,
        staged: &StagedArtifact,
        validator: &dyn ArtifactValidator,
    ) -> Result<VersionId> {
        self.publish(staged, validator, "checkpoint")
    }

    pub fn publish_synthesis_transport_error(
        &self,
        staged: &StagedArtifact,
        validator: &dyn ArtifactValidator,
    ) -> Result<VersionId> {
        if staged.resource_key != "analysis/synthesis" {
            return Err(SasooError::InvalidInput(
                "Transport error history requires synthesis".into(),
            ));
        }
        let bytes = fs::read(&staged.path)?;
        let row: Json = serde_json::from_slice(&bytes)
            .map_err(|_| SasooError::Incomplete("Error row is not valid JSON".into()))?;
        let detail = row
            .get("result")
            .and_then(Json::as_str)
            .and_then(|value| serde_json::from_str::<Json>(value).ok());
        if row.get("phase").and_then(Json::as_str) != Some("synthesis")
            || row.get("model_used").and_then(Json::as_str) != Some("system")
            || !["tokens_in", "tokens_out", "cost_usd", "interaction_id"]
                .iter()
                .all(|key| row.get(key) == Some(&Json::Null))
            || detail
                .as_ref()
                .and_then(|v| v.get("error"))
                .and_then(Json::as_str)
                .is_none_or(|message| message.trim().is_empty())
        {
            return Err(SasooError::Incomplete(
                "Transport error row is invalid".into(),
            ));
        }
        self.publish(staged, validator, "transport_error")
    }

    fn publish(
        &self,
        staged: &StagedArtifact,
        validator: &dyn ArtifactValidator,
        publication: &'static str,
    ) -> Result<VersionId> {
        let parent = self.root.join("staging");
        if staged.path.parent() != Some(parent.as_path())
            || fs::symlink_metadata(&staged.path)?.file_type().is_symlink()
            || !staged.path.is_file()
        {
            return Err(SasooError::Forbidden(
                "Artifact is not a staging file".into(),
            ));
        }
        let bytes = fs::read(&staged.path)?;
        if digest(&bytes) != staged.digest {
            return Err(SasooError::Incomplete(
                "Staged artifact changed after validation".into(),
            ));
        }
        if validate(&bytes, validator)? != staged.verdict {
            return Err(SasooError::Incomplete("Artifact validation changed".into()));
        }
        let version = staged.version;
        let relative = format!("results/{}.json", version.0);
        let path = self.root.join(&relative);
        match durable_create(&path, &bytes) {
            Ok(()) => {}
            Err(SasooError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if fs::symlink_metadata(&path)?.file_type().is_symlink()
            || digest(&fs::read(&path)?) != staged.digest
        {
            return Err(SasooError::Incomplete(
                "Stored artifact failed verification".into(),
            ));
        }
        crate::storage::durability::sync_file(&path)?;
        crate::storage::durability::sync_directory(&self.root.join("results"))?;
        let at = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| SasooError::Internal("Clock predates the Unix epoch".into()))?
                .as_millis(),
        )
        .map_err(|_| SasooError::Internal("Clock is outside the supported range".into()))?;
        let scope = staged.scope.clone();
        let resource = staged.resource_key.clone();
        let hash = staged.digest.clone();
        let provenance = staged.provenance.clone();
        let verdict = staged.verdict.clone();
        let owner_id = self.owner_id.clone();
        let instance_id = self.worker_instance_id.to_string();
        let pid = std::process::id();
        self.db.blocking_call(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
            // A committed version is immutable; retry must not move a newer latest pointer back.
            let existing: Option<(String, String, String)> = tx.query_row(
                "SELECT artifact_sha256,relative_path,json_extract(metadata_json,'$.publication') FROM runtime_artifact_versions WHERE version_id=?1",
                [version.0.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).optional().map_err(db_sql_error)?;
            if let Some((old_hash, old_path, old_publication)) = existing {
                if old_hash != hash || old_path != relative || old_publication != publication {
                    return Err(SasooError::Incomplete("Published version identity changed".into()));
                }
                return Ok(version);
            }
            let source: Option<Vec<u8>> = tx.query_row(
                "SELECT e.source_sha256 FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 JOIN runtime_attempts a ON a.execution_id=e.execution_id AND a.attempt_id=e.current_attempt_id AND a.paper_id=e.paper_id AND a.generation=e.generation JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN papers paper ON paper.id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.paper_id=?1 AND e.execution_id=?2 AND e.current_attempt_id=?3 AND e.generation=?4 AND e.state='running' AND e.cancel_requested=0 AND a.state='running' AND ar.status='running' AND ar.generation=e.generation AND ar.cancel_requested=0 AND s.quiescing=0 AND e.source_sha256=?5 AND e.config_hash=?6 AND CASE WHEN json_valid(a.worker_identity_json) THEN json_extract(a.worker_identity_json,'$.owner_id')=s.owner_id AND s.owner_id=?7 AND json_extract(a.worker_identity_json,'$.pid')=?8 AND ar.pid=?8 AND json_extract(a.worker_identity_json,'$.instance_id')=?9 ELSE 0 END AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id)",
                params![scope.paper_id.0, scope.execution_id.0.to_string(), scope.attempt_id.0.to_string(), scope.generation.0, provenance.source_sha256.as_slice(), provenance.config_sha256.as_slice(), owner_id, pid, instance_id], |r| r.get(0),
            ).optional().map_err(db_sql_error)?;
            let source = source.ok_or_else(|| SasooError::FenceLost("Analysis no longer has publication authority".into()))?;
            let source_hex = source.iter().map(|b| format!("{b:02x}")).collect::<String>();
            tx.execute("INSERT INTO runtime_artifact_versions(version_id,paper_id,execution_id,attempt_id,resource_key,source_sha256,artifact_sha256,relative_path,state,metadata_json,created_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'ready',?9,?10)",params![version.0.to_string(),scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),resource,source_hex,hash,relative,serde_json::json!({"generation": scope.generation.0, "source_sha256": hex(&provenance.source_sha256), "config_sha256": hex(&provenance.config_sha256), "text_sha256": hex(&provenance.text_sha256), "input_sha256": hex(&provenance.input_sha256), "verdict": verdict, "publication": publication}).to_string(),at]).map_err(db_sql_error)?;
            tx.commit().map_err(db_sql_error)?;
            Ok(version)
        })
    }

    /// Mark a validated partial execution without replacing any previous successful results.
    pub fn finish_partial(&self, scope: &CommitScope, versions: &[VersionId]) -> Result<()> {
        use std::collections::HashSet;
        let unique: HashSet<_> = versions.iter().copied().collect();
        if versions.is_empty() || unique.len() != versions.len() {
            return Err(SasooError::InvalidInput(
                "Checkpoint versions are missing or duplicated".into(),
            ));
        }
        let mut verified = Vec::with_capacity(versions.len());
        for version in versions {
            let bytes = self.read_version(*version)?;
            verified.push((version.0.to_string(), digest(&bytes)));
        }
        let scope = scope.clone();
        let owner_id = self.owner_id.clone();
        let instance_id = self.worker_instance_id.to_string();
        let pid = std::process::id();
        self.db.blocking_call(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
            let current: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 JOIN runtime_attempts a ON a.execution_id=e.execution_id AND a.attempt_id=e.current_attempt_id AND a.paper_id=e.paper_id AND a.generation=e.generation JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN papers paper ON paper.id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.paper_id=?1 AND e.execution_id=?2 AND e.current_attempt_id=?3 AND e.generation=?4 AND e.state='running' AND e.cancel_requested=0 AND a.state='running' AND ar.status='running' AND ar.generation=e.generation AND ar.cancel_requested=0 AND ar.pid=?5 AND s.owner_id=?6 AND s.quiescing=0 AND CASE WHEN json_valid(a.worker_identity_json) THEN json_extract(a.worker_identity_json,'$.owner_id')=?6 AND json_extract(a.worker_identity_json,'$.pid')=?5 AND json_extract(a.worker_identity_json,'$.instance_id')=?7 ELSE 0 END AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id))",
                params![scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0,pid,owner_id,instance_id], |r| r.get(0),
            ).map_err(db_sql_error)?;
            if !current { return Err(SasooError::FenceLost("Analysis lost completion authority".into())); }
            let mut resources = HashSet::new();
            let target_version=verified.first().map(|(id,_)|id.clone());
            for (version, hash) in verified {
                let row: Option<(String,String)> = tx.query_row(
                    "SELECT v.resource_key,json_extract(v.metadata_json,'$.publication') FROM runtime_artifact_versions v JOIN runtime_executions e ON e.execution_id=v.execution_id WHERE v.version_id=?1 AND v.artifact_sha256=?2 AND v.relative_path=?3 AND v.state='ready' AND v.paper_id=?4 AND v.execution_id=?5 AND v.attempt_id=?6 AND json_extract(v.metadata_json,'$.generation')=?7 AND v.source_sha256=lower(hex(e.source_sha256)) AND json_extract(v.metadata_json,'$.source_sha256')=lower(hex(e.source_sha256)) AND json_extract(v.metadata_json,'$.config_sha256')=lower(hex(e.config_hash))",
                    params![version,hash,format!("results/{version}.json"),scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0], |r| Ok((r.get(0)?,r.get(1)?)),
                ).optional().map_err(db_sql_error)?;
                let (resource, publication) = row.ok_or_else(|| SasooError::Incomplete("Checkpoint does not belong to this execution".into()))?;
                if !resources.insert(resource.clone()) { return Err(SasooError::Incomplete("Duplicate stage checkpoint".into())); }
                match publication.as_str() {
                    "checkpoint" => {},
                    "transport_error" if resource == "analysis/synthesis" => {},
                    _ => return Err(SasooError::Incomplete("Checkpoint publication type is invalid".into())),
                }
            }
            if let Some(plan)=super::rerun::Plan::read(&tx,&scope.execution_id.0.to_string())? {
                let key=format!("analysis/{}",plan.stage);
                if resources.len()!=1 || !resources.contains(&key) {
                    return Err(SasooError::Incomplete("Wrong stage for this retry".into()));
                }
                let changed=tx.execute("INSERT INTO runtime_latest(paper_id,resource_key,version_id)
                    SELECT paper_id,resource_key,version_id FROM runtime_artifact_versions
                    WHERE execution_id=?1 AND attempt_id=?2 AND resource_key=?3 AND state='ready'
                    AND version_id=?4 AND json_extract(metadata_json,'$.publication')='checkpoint'
                    AND json_extract(metadata_json,'$.verdict')='Valid'
                    ON CONFLICT(paper_id,resource_key) DO UPDATE SET version_id=excluded.version_id",
                    params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),key,target_version]).map_err(db_sql_error)?;
                if changed!=1 {return Err(SasooError::Incomplete("Retry did not produce a valid checkpoint".into()));}
            }else{
            for required in ["analysis/screening", "analysis/citation", "analysis/visual", "analysis/recipe", "analysis/deep_dive"] {
                if !resources.contains(required) { return Err(SasooError::Incomplete("Required checkpoint is missing".into())); }
            }
            }
            let attempts = tx.execute("UPDATE runtime_attempts SET state='partial' WHERE attempt_id=?1 AND execution_id=?2 AND generation=?3 AND state='running'",params![scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
            let executions = tx.execute("UPDATE runtime_executions SET state='partial' WHERE execution_id=?1 AND current_attempt_id=?2 AND generation=?3 AND state='running'",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
            let runs = tx.execute("UPDATE analysis_runs SET status='partial' WHERE paper_id=?1 AND generation=?2 AND status='running'",params![scope.paper_id.0,scope.generation.0]).map_err(db_sql_error)?;
            if attempts != 1 || executions != 1 || runs != 1 { return Err(SasooError::FenceLost("Completion state changed".into())); }
            tx.execute("UPDATE papers SET status='partial' WHERE id=?1 AND status='analyzing'", [scope.paper_id.0]).map_err(db_sql_error)?;
            tx.commit().map_err(db_sql_error)?;
            Ok(())
        })
    }

    /// Atomically publish the validated analysis results.
    pub fn finish_completed(&self, scope: &CommitScope, versions: &[VersionId]) -> Result<()> {
        self.complete_core(scope, versions, None)
    }

    pub(crate) fn complete_core(
        &self,
        scope: &CommitScope,
        versions: &[VersionId],
        validation: Option<Hash256>,
    ) -> Result<()> {
        use std::collections::{HashMap, HashSet};
        let unique: HashSet<_> = versions.iter().copied().collect();
        if versions.is_empty() || unique.len() != versions.len() {
            return Err(SasooError::InvalidInput(
                "Checkpoint versions are missing or duplicated".into(),
            ));
        }
        let mut stamps = Vec::new();
        let mut verified = Vec::with_capacity(versions.len());
        for version in versions {
            let path = self.root.join(format!("results/{}.json", version.0));
            let before = file_stamp(&path)?;
            let bytes = self.read_version(*version)?;
            if file_stamp(&path)? != before {
                return Err(SasooError::Incomplete(
                    "Checkpoint changed during verification".into(),
                ));
            }
            stamps.push((path, before));
            let row: Json = serde_json::from_slice(&bytes)
                .map_err(|_| SasooError::Incomplete("Checkpoint is not valid JSON".into()))?;
            verified.push((version.0.to_string(), digest(&bytes), row));
        }
        let app_root = self
            .root
            .parent()
            .ok_or_else(|| SasooError::Incomplete("Artifact root has no isolated parent".into()))?;
        if validation.is_some() {
            // The worker already required the marker of its mode when it started.
            // An installed app has none, so only the root itself is checked here.
            super::validation_input::validate_production_root(app_root)?;
        }
        let base = app_root.join(if validation.is_some() {
            "validation"
        } else {
            "synthetic"
        });
        let dir = base.join(scope.execution_id.0.to_string());
        let snapshot = dir.join(if validation.is_some() {
            "manifest.json"
        } else {
            "visual.json"
        });
        if fs::symlink_metadata(&base)?.file_type().is_symlink()
            || fs::symlink_metadata(&dir)?.file_type().is_symlink()
            || fs::symlink_metadata(&snapshot)?.file_type().is_symlink()
            || base.canonicalize()?.parent() != Some(app_root)
            || dir.canonicalize()?.parent() != Some(base.as_path())
            || snapshot.canonicalize()?.parent() != Some(dir.as_path())
        {
            return Err(SasooError::Forbidden(
                "Visual snapshot leaves the synthetic fixture".into(),
            ));
        }
        let mut snapshot_bytes = Vec::new();
        let before = file_stamp(&snapshot)?;
        File::open(&snapshot)?
            .take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut snapshot_bytes)?;
        if file_stamp(&snapshot)? != before {
            return Err(SasooError::Incomplete(
                "Visual snapshot changed during verification".into(),
            ));
        }
        stamps.push((snapshot, before));
        if snapshot_bytes.len() > 32 * 1024 * 1024 {
            return Err(SasooError::InvalidInput(
                "Visual snapshot is too large".into(),
            ));
        }
        let snapshot_hash = digest(&snapshot_bytes);
        let snapshot_sha: Hash256 = Sha256::digest(&snapshot_bytes).into();
        let mut read_input = |name: &str, limit: u64| -> Result<Vec<u8>> {
            let path = dir.join(name);
            if fs::symlink_metadata(&path)?.file_type().is_symlink()
                || path.canonicalize()?.parent() != Some(dir.as_path())
            {
                return Err(SasooError::Forbidden(
                    "Synthetic input leaves its fixture".into(),
                ));
            }
            let mut bytes = Vec::new();
            let before = file_stamp(&path)?;
            File::open(&path)?.take(limit + 1).read_to_end(&mut bytes)?;
            if file_stamp(&path)? != before {
                return Err(SasooError::Incomplete(
                    "Synthetic input changed during verification".into(),
                ));
            }
            stamps.push((path, before));
            if bytes.len() as u64 > limit {
                return Err(SasooError::InvalidInput(
                    "Synthetic input is too large".into(),
                ));
            }
            Ok(bytes)
        };
        let source_hash = digest(&read_input("source.pdf", 128 * 1024 * 1024)?);
        let text_bytes = read_input("full_text.txt", 32 * 1024 * 1024)?;
        let text_hash = digest(&text_bytes);
        let full_text = String::from_utf8(text_bytes)
            .map_err(|_| SasooError::Incomplete("Synthetic text is not UTF-8".into()))?;
        let document_bytes = read_input("document.json", 32 * 1024 * 1024)?;
        let document: crate::pdf::DocumentArtifact = serde_json::from_slice(&document_bytes)
            .map_err(|_| SasooError::Incomplete("Synthetic document is invalid".into()))?;
        document.validate()?;
        let snapshot_data: Json = serde_json::from_slice(&snapshot_bytes)
            .map_err(|_| SasooError::Incomplete("Visual snapshot is invalid".into()))?;
        let visual = if let Some(expected) = validation {
            if expected != snapshot_sha
                || snapshot_data["source_sha256"] != source_hash
                || snapshot_data["text_sha256"] != text_hash
                || snapshot_data["document_sha256"] != digest(&document_bytes)
            {
                return Err(SasooError::Incomplete(
                    "Validated PDF inputs changed".into(),
                ));
            }
            let mut contract = serde_json::json!({"visual_state":"unavailable"});
            if snapshot_data["provider"] == "Gemini" {
                contract["validation_pdf_input"] = serde_json::json!(true);
            }
            VisualSnapshot {
                contract,
                figures: vec![],
                tables: vec![],
            }
        } else {
            if snapshot_data.get("origin").and_then(Json::as_str)
                != Some("synthetic_manual_fixture")
                || snapshot_data.get("source_sha256").and_then(Json::as_str)
                    != Some(source_hash.as_str())
                || snapshot_data.get("document_sha256").and_then(Json::as_str)
                    != Some(digest(&document_bytes).as_str())
            {
                return Err(SasooError::Incomplete(
                    "Visual snapshot provenance differs".into(),
                ));
            }
            let visual = VisualSnapshot {
                contract: snapshot_data
                    .get("contract")
                    .cloned()
                    .ok_or_else(|| SasooError::Incomplete("Visual contract is missing".into()))?,
                figures: snapshot_data
                    .get("figures")
                    .and_then(Json::as_array)
                    .cloned()
                    .ok_or_else(|| SasooError::Incomplete("Visual figures are missing".into()))?,
                tables: snapshot_data
                    .get("tables")
                    .and_then(Json::as_array)
                    .cloned()
                    .ok_or_else(|| SasooError::Incomplete("Visual tables are missing".into()))?,
            };
            if visual.figures.is_empty() && visual.tables.is_empty() {
                return Err(SasooError::Incomplete(
                    "Visual snapshot has no artifacts".into(),
                ));
            }
            visual
        };
        // Build and hash the full inputs before taking the SQLite write lock.
        let execution = scope.execution_id.0.to_string();
        let version_names = verified
            .iter()
            .map(|(v, _, _)| v.clone())
            .collect::<Vec<_>>();
        let (expected_config_bytes, expected_config_hash, stage_metadata): (Vec<u8>, Vec<u8>, Vec<(String,String)>) = self.db.blocking_call(move |conn| {
            let (bytes, hash) = conn.query_row("SELECT config_bytes,config_hash FROM runtime_executions WHERE execution_id=?1", [&execution], |r| Ok((r.get(0)?,r.get(1)?))).map_err(db_sql_error)?;
            let mut inputs = Vec::with_capacity(version_names.len());
            for version in version_names {
                let input = conn.query_row("SELECT resource_key,metadata_json FROM runtime_artifact_versions WHERE version_id=?1 AND json_valid(metadata_json)", [&version], |r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(db_sql_error)?
                    .ok_or_else(|| SasooError::Incomplete("Checkpoint input identity is missing".into()))?;
                inputs.push(input);
            }
            Ok((bytes, hash, inputs))
        })?;
        if Sha256::digest(&expected_config_bytes).as_slice() != expected_config_hash {
            return Err(SasooError::Incomplete(
                "Frozen configuration changed before completion".into(),
            ));
        }
        let input: ConfigInput = serde_json::from_slice(&expected_config_bytes)
            .map_err(|_| SasooError::Incomplete("Frozen configuration is invalid".into()))?;
        let config = resolve_config(&input)?;
        if config.canonical_bytes() != expected_config_bytes
            || hex(&document.source_sha256) != source_hash
            || document.engine.name != input.pdf_identity.engine
            || document.engine.revision.as_deref()
                != Some(input.pdf_identity.engine_revision.as_str())
            || document.extraction_options_sha256 != Some(input.pdf_identity.options_hash)
        {
            return Err(SasooError::Incomplete(
                "Document extraction identity differs".into(),
            ));
        }
        if validation.is_some()
            && (snapshot_data["config_sha256"] != hex(&expected_config_hash)
                || snapshot_data["provider"]
                    != serde_json::json!(input.provider_roles.get("visual")))
        {
            return Err(SasooError::Incomplete(
                "Approved configuration differs".into(),
            ));
        }
        let mut stage_inputs = HashMap::new();
        let mut outputs = HashMap::new();
        for ((version, _, row), (resource, metadata)) in verified.iter().zip(&stage_metadata) {
            let phase = match row.get("phase").and_then(Json::as_str) {
                Some("screening") => AnalysisPhase::Screening,
                Some("citation") => AnalysisPhase::Citation,
                Some("visual") => AnalysisPhase::Visual,
                Some("recipe") => AnalysisPhase::Recipe,
                Some("deep_dive") => AnalysisPhase::DeepDive,
                Some("review_map") => AnalysisPhase::ReviewMap,
                Some("synthesis") => AnalysisPhase::Synthesis,
                Some("visualization") => AnalysisPhase::Visualization,
                _ => return Err(SasooError::Incomplete("Checkpoint phase is invalid".into())),
            };
            if resource != &format!("analysis/{}", row["phase"].as_str().unwrap()) {
                return Err(SasooError::Incomplete(
                    "Checkpoint resource differs from phase".into(),
                ));
            }
            let meta: Json = serde_json::from_str(metadata)
                .map_err(|_| SasooError::Incomplete("Checkpoint metadata is invalid".into()))?;
            let valid_hash = |value: &Json| {
                value.as_str().is_some_and(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            };
            if !valid_hash(&meta["text_sha256"])
                || meta["text_sha256"].as_str() != Some(text_hash.as_str())
                || !valid_hash(&meta["input_sha256"])
            {
                return Err(SasooError::Incomplete(
                    "Checkpoint input identity differs".into(),
                ));
            }
            let verdict: StageVerdict = serde_json::from_value(meta["verdict"].clone())
                .map_err(|_| SasooError::Incomplete("Checkpoint verdict is invalid".into()))?;
            let skip_reason = match &verdict {
                StageVerdict::Valid => None,
                StageVerdict::SkippedWithReason { reason } => Some(reason.clone()),
                _ => {
                    return Err(SasooError::Incomplete(
                        "A partial or invalid checkpoint cannot complete".into(),
                    ));
                }
            };
            if phase == AnalysisPhase::Visual {
                let payload: Json = row
                    .get("result")
                    .and_then(Json::as_str)
                    .and_then(|s| serde_json::from_str(s).ok())
                    .ok_or_else(|| SasooError::Incomplete("Visual result is invalid".into()))?;
                if validation.is_some() {
                    if payload["_input_coverage"]["status"] != "provided_pdf"
                        || payload["_input_coverage"]["pdf_sha256"] != source_hash
                    {
                        return Err(SasooError::Incomplete(
                            "Visual stage lacks the validated PDF".into(),
                        ));
                    }
                } else if payload.get("visual_state").and_then(Json::as_str) != Some("ready")
                    || payload.get("visual_snapshot_origin").and_then(Json::as_str)
                        != Some("synthetic_fixture")
                    || payload.get("visual_source_sha256").and_then(Json::as_str)
                        != Some(source_hash.as_str())
                    || payload.get("visual_snapshot_sha256").and_then(Json::as_str)
                        != Some(snapshot_hash.as_str())
                {
                    return Err(SasooError::Incomplete(
                        "Visual snapshot identity is not verified".into(),
                    ));
                }
            }
            let version_id = VersionId(
                Uuid::parse_str(version)
                    .map_err(|_| SasooError::Incomplete("Checkpoint version is invalid".into()))?,
            );
            if stage_inputs
                .insert(
                    phase,
                    (
                        version_id,
                        row.clone(),
                        meta["input_sha256"].as_str().unwrap().to_owned(),
                    ),
                )
                .is_some()
            {
                return Err(SasooError::Incomplete("Duplicate stage checkpoint".into()));
            }
            outputs.insert(
                phase,
                StageOutput {
                    payload: row.clone(),
                    request_ids: vec![],
                    coverage: InputCoverage::Full,
                    artifact_refs: vec![],
                    skip_reason,
                },
            );
        }
        validate_analysis_core(&outputs)?;
        verify_core_inputs_with_authors(
            &full_text,
            &config,
            &visual,
            validation.is_none().then_some(snapshot_sha),
            &source_hash,
            &stage_inputs,
            &self.paper_authors(scope.paper_id)?,
            &document.references,
        )?;
        // Only a verified screening skip or review may omit synthesis and diagrams.
        let paper_status = if outputs.contains_key(&AnalysisPhase::Visualization)
            || !outputs.contains_key(&AnalysisPhase::Synthesis)
        {
            "completed"
        } else {
            "error"
        };
        let manifest_version = VersionId(Uuid::new_v4());
        let manifest_relative = format!("results/{}.json", manifest_version.0);
        let manifest = serde_json::to_vec(&serde_json::json!({"completion_scope":"analysis_core", "scope":scope, "versions":versions}))
            .map_err(|_| SasooError::Internal("Completion manifest cannot be encoded".into()))?;
        let manifest_hash = digest(&manifest);
        durable_create(&self.root.join(&manifest_relative), &manifest)?;
        let at = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| SasooError::Internal("Clock predates the Unix epoch".into()))?
                .as_millis(),
        )
        .map_err(|_| SasooError::Internal("Clock is outside the supported range".into()))?;
        let scope = scope.clone();
        let owner_id = self.owner_id.clone();
        let instance_id = self.worker_instance_id.to_string();
        let pid = std::process::id();
        self.db.blocking_call(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
            let current: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 JOIN runtime_attempts a ON a.execution_id=e.execution_id AND a.attempt_id=e.current_attempt_id AND a.paper_id=e.paper_id AND a.generation=e.generation JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN papers paper ON paper.id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.paper_id=?1 AND e.execution_id=?2 AND e.current_attempt_id=?3 AND e.generation=?4 AND e.state='running' AND e.cancel_requested=0 AND a.state='running' AND ar.status='running' AND ar.generation=e.generation AND ar.cancel_requested=0 AND ar.pid=?5 AND s.owner_id=?6 AND s.quiescing=0 AND CASE WHEN json_valid(a.worker_identity_json) THEN json_extract(a.worker_identity_json,'$.owner_id')=?6 AND json_extract(a.worker_identity_json,'$.pid')=?5 AND json_extract(a.worker_identity_json,'$.instance_id')=?7 ELSE 0 END AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id))",
                params![scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0,pid,owner_id,instance_id], |r| r.get(0),
            ).map_err(db_sql_error)?;
            if !current { return Err(SasooError::FenceLost("Analysis lost completion authority".into())); }
            for (path, stamp) in &stamps {
                if file_stamp(path)? != *stamp { return Err(SasooError::Incomplete("Completion input changed before publication".into())); }
            }
            let (config_bytes, config_hash): (Vec<u8>, Vec<u8>) = tx.query_row(
                "SELECT config_bytes,config_hash FROM runtime_executions WHERE execution_id=?1",
                [scope.execution_id.0.to_string()], |r| Ok((r.get(0)?,r.get(1)?)),
            ).map_err(db_sql_error)?;
            if config_bytes != expected_config_bytes || config_hash != expected_config_hash {
                return Err(SasooError::Incomplete("Frozen configuration changed before completion".into()));
            }
            let unresolved: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE execution_id=?1 AND state!='settled')", [scope.execution_id.0.to_string()], |r| r.get(0)).map_err(db_sql_error)?;
            if unresolved { return Err(SasooError::OutcomeUnknown("Analysis has unresolved provider requests".into())); }
            if let Some(policy) = validation {
                let (total, approved): (i64,i64) = tx.query_row(
                    "SELECT count(*),count(CASE WHEN p.class='live_validation' AND p.policy_version=?2 AND r.attempt_id=?3
                     AND (p.state='settled_known' OR (
                         p.provider='gemini' AND p.state='settled_usage_unknown' AND r.terminal='complete'
                         AND json_extract(r.spec_json,'$.spec.instructions') IN ('gemini_files_upload','gemini_files_poll')
                         AND json_extract(r.spec_json,'$.spec.max_output_tokens')=1
                     )) THEN 1 END) FROM runtime_requests r LEFT JOIN runtime_permits p ON p.request_id=r.request_id WHERE r.execution_id=?1",
                    params![scope.execution_id.0.to_string(),hex(&policy),scope.attempt_id.0.to_string()], |r| Ok((r.get(0)?,r.get(1)?))).map_err(db_sql_error)?;
                if total == 0 || total != approved { return Err(SasooError::Incomplete("Live PDF requests have not settled under the approved policy".into())); }
            }
            let mut published = Vec::new();
            for ((version, hash, _row), (expected_resource, expected_metadata)) in verified.into_iter().zip(stage_metadata) {
                let data: Option<(String,String,String)> = tx.query_row(
                    "SELECT v.resource_key,v.metadata_json,lower(hex(e.source_sha256)) FROM runtime_artifact_versions v JOIN runtime_executions e ON e.execution_id=v.execution_id WHERE v.version_id=?1 AND v.artifact_sha256=?2 AND v.relative_path=?3 AND v.state='ready' AND v.paper_id=?4 AND v.execution_id=?5 AND v.attempt_id=?6 AND json_valid(v.metadata_json) AND json_extract(v.metadata_json,'$.publication')='checkpoint' AND json_extract(v.metadata_json,'$.generation')=?7 AND v.source_sha256=lower(hex(e.source_sha256)) AND json_extract(v.metadata_json,'$.source_sha256')=lower(hex(e.source_sha256)) AND json_extract(v.metadata_json,'$.config_sha256')=lower(hex(e.config_hash))",
                    params![version,hash,format!("results/{version}.json"),scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
                ).optional().map_err(db_sql_error)?;
                let (resource, metadata, source) = data.ok_or_else(|| SasooError::Incomplete("Checkpoint does not belong to this execution".into()))?;
                if resource != expected_resource || metadata != expected_metadata {
                    return Err(SasooError::Incomplete("Checkpoint metadata changed before completion".into()));
                }
                if source != source_hash { return Err(SasooError::Incomplete("Synthetic source changed before completion".into())); }
                let newest: Option<String> = tx.query_row(
                    "SELECT version_id FROM runtime_artifact_versions WHERE paper_id=?1 AND execution_id=?2 AND attempt_id=?3 AND resource_key=?4 AND state='ready' AND json_valid(metadata_json) AND json_extract(metadata_json,'$.generation')=?5 AND json_extract(metadata_json,'$.publication') IN ('checkpoint','transport_error') ORDER BY created_at_ms DESC,rowid DESC LIMIT 1",
                    params![scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),resource,scope.generation.0], |r| r.get(0),
                ).optional().map_err(db_sql_error)?;
                if newest.as_deref() != Some(version.as_str()) { return Err(SasooError::Incomplete("A newer stage checkpoint exists".into())); }
                published.push((resource, version));
            }
            let source: String = tx.query_row("SELECT lower(hex(source_sha256)) FROM runtime_executions WHERE execution_id=?1",[scope.execution_id.0.to_string()], |r| r.get(0)).map_err(db_sql_error)?;
            tx.execute("INSERT INTO runtime_artifact_versions(version_id,paper_id,execution_id,attempt_id,resource_key,source_sha256,artifact_sha256,relative_path,state,metadata_json,created_at_ms) VALUES(?1,?2,?3,?4,'analysis/core_completion',?5,?6,?7,'ready',?8,?9)",params![manifest_version.0.to_string(),scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),source,manifest_hash,manifest_relative,serde_json::json!({"publication":"completion_manifest","completion_scope":"analysis_core","generation":scope.generation.0}).to_string(),at]).map_err(db_sql_error)?;
            for (resource, version) in published {
                tx.execute("INSERT INTO runtime_latest(paper_id,resource_key,version_id) VALUES(?1,?2,?3) ON CONFLICT(paper_id,resource_key) DO UPDATE SET version_id=excluded.version_id",params![scope.paper_id.0,resource,version]).map_err(db_sql_error)?;
            }
            let attempts = tx.execute("UPDATE runtime_attempts SET state='completed' WHERE attempt_id=?1 AND execution_id=?2 AND generation=?3 AND state='running'",params![scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
            let executions = tx.execute("UPDATE runtime_executions SET state='completed' WHERE execution_id=?1 AND current_attempt_id=?2 AND generation=?3 AND state='running'",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
            let runs = tx.execute("UPDATE analysis_runs SET status='completed',current_phase=NULL WHERE paper_id=?1 AND generation=?2 AND status='running'",params![scope.paper_id.0,scope.generation.0]).map_err(db_sql_error)?;
            if attempts != 1 || executions != 1 || runs != 1 { return Err(SasooError::FenceLost("Completion state changed".into())); }
            tx.execute("UPDATE papers SET status=?1, analyzed_at=CURRENT_TIMESTAMP WHERE id=?2 AND status='analyzing'", params![paper_status,scope.paper_id.0]).map_err(db_sql_error)?;
            for (path, stamp) in &stamps {
                if file_stamp(path)? != *stamp { return Err(SasooError::Incomplete("Completion input changed during publication".into())); }
            }
            tx.commit().map_err(db_sql_error)?;
            Ok(())
        })
    }

    /// Verifies stored bytes before any result is returned to a caller.
    pub fn read_version(&self, version: VersionId) -> Result<Vec<u8>> {
        read_version(&self.db, &self.root, version)
    }

    /// Publish a core reference to a reading session fenced by this worker's owner and instance ID.
    pub fn publish_reading_session_core(
        &self,
        session_id: SessionId,
        owner: &str,
        expected_revision: u64,
        core_ref: &str,
    ) -> Result<ReadingSession> {
        let runtime_owner = self.owner_id.clone();
        let worker_id = self.worker_instance_id.to_string();
        let owner = owner.to_owned();
        let core_ref = core_ref.to_owned();
        self.db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            let active_owner: bool = tx
                .query_row(
                    "SELECT owner_id = ?1 AND quiescing = 0 FROM runtime_server_state WHERE singleton = 1",
                    [runtime_owner],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_sql_error)?
                .unwrap_or(false);
            if !active_owner {
                return Err(SasooError::FenceLost(
                    "Runtime owner changed or server is quiescing".into(),
                ));
            }
            let updated = publish_if_fenced_conn(
                &tx,
                session_id,
                &owner,
                expected_revision,
                &worker_id,
                &core_ref,
            )?;
            tx.commit().map_err(db_sql_error)?;
            Ok(updated)
        })
    }
}

/// Fenced publication helper for reading session core results without modifying prior published
/// results on rejection.
pub fn publish_session_core_fenced(
    db: &Db,
    session_id: SessionId,
    owner: &str,
    expected_revision: u64,
    worker_id: &str,
    core_ref: &str,
) -> Result<ReadingSession> {
    publish_if_fenced(
        db,
        session_id,
        owner,
        expected_revision,
        worker_id,
        core_ref,
    )
}

pub struct AnalysisReader {
    db: Db,
    root: PathBuf,
}

impl AnalysisReader {
    pub fn open(db: Db, root: PathBuf) -> Result<Self> {
        if db.access() != DbAccess::ReadOnly || !root.is_absolute() {
            return Err(SasooError::Forbidden(
                "A read-only database and absolute artifact root are required".into(),
            ));
        }
        let root = root.canonicalize()?;
        let results = root.join("results");
        if fs::symlink_metadata(&results)?.file_type().is_symlink()
            || results.canonicalize()?.parent() != Some(root.as_path())
        {
            return Err(SasooError::Forbidden(
                "Artifact directory leaves its root".into(),
            ));
        }
        Ok(Self { db, root })
    }

    pub fn read_version(&self, version: VersionId) -> Result<Vec<u8>> {
        read_version(&self.db, &self.root, version)
    }
}

fn read_version(db: &Db, root: &Path, version: VersionId) -> Result<Vec<u8>> {
    let (relative, expected): (String, String) = db.blocking_call(move |conn| {
            conn.query_row("SELECT relative_path,artifact_sha256 FROM runtime_artifact_versions WHERE version_id=?1 AND state='ready'", [version.0.to_string()], |r| Ok((r.get(0)?,r.get(1)?)))
                .optional().map_err(db_sql_error)?.ok_or_else(|| SasooError::NotFound("Artifact version does not exist".into()))
        })?;
    read_checked_file(root, version, &relative, &expected)
}

pub(crate) fn read_checked_file(
    root: &Path,
    version: VersionId,
    relative: &str,
    expected: &str,
) -> Result<Vec<u8>> {
    let expected_name = format!("results/{}.json", version.0);
    if relative != expected_name {
        return Err(SasooError::Incomplete("Artifact path is invalid".into()));
    }
    let path = root.join(relative);
    if fs::symlink_metadata(&path)?.file_type().is_symlink()
        || path.canonicalize()?.parent() != Some(root.join("results").as_path())
    {
        return Err(SasooError::Forbidden(
            "Artifact path leaves its root".into(),
        ));
    }
    let bytes = fs::read(path)?;
    if digest(&bytes) != expected {
        return Err(SasooError::Incomplete(
            "Artifact bytes do not match the stored hash".into(),
        ));
    }
    Ok(bytes)
}
