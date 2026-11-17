//! Analysis artifact staging and publication. Usage accounting is independent.
use crate::{
    error::{Result, SasooError},
    storage::db::{Db, DbAccess, db_sql_error},
    types::{CommitScope, Hash256, Json, StageVerdict, VersionId},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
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
    File::open(
        path.parent()
            .ok_or_else(|| SasooError::InvalidInput("Artifact parent is missing".into()))?,
    )?
    .sync_all()?;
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
        File::open(&path)?.sync_all()?;
        File::open(self.root.join("results"))?.sync_all()?;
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
            for required in ["analysis/screening", "analysis/citation", "analysis/visual", "analysis/recipe", "analysis/deep_dive"] {
                if !resources.contains(required) { return Err(SasooError::Incomplete("Required checkpoint is missing".into())); }
            }
            let attempts = tx.execute("UPDATE runtime_attempts SET state='partial' WHERE attempt_id=?1 AND execution_id=?2 AND generation=?3 AND state='running'",params![scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
            let executions = tx.execute("UPDATE runtime_executions SET state='partial' WHERE execution_id=?1 AND current_attempt_id=?2 AND generation=?3 AND state='running'",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
            let runs = tx.execute("UPDATE analysis_runs SET status='partial' WHERE paper_id=?1 AND generation=?2 AND status='running'",params![scope.paper_id.0,scope.generation.0]).map_err(db_sql_error)?;
            if attempts != 1 || executions != 1 || runs != 1 { return Err(SasooError::FenceLost("Completion state changed".into())); }
            tx.commit().map_err(db_sql_error)?;
            Ok(())
        })
    }

    /// Verifies stored bytes before any result is returned to a caller.
    pub fn read_version(&self, version: VersionId) -> Result<Vec<u8>> {
        read_version(&self.db, &self.root, version)
    }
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
