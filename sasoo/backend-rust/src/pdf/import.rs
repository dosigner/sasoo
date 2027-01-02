//! Explicit synthetic-only PDF import; this is not the production P04 cutover.
use super::{
    DocumentArtifact, PdfInput,
    artifacts::*,
    native::{NATIVE_SETTINGS, native_options},
};
use crate::{
    error::{Result, SasooError},
    http::{
        files::{AssetAccess, AssetService},
        papers::{PaperDto, PaperObservation, PaperService, ensure_idle, validate_isolated_root},
    },
    storage::{
        db::{Db, DbAccess, db_sql_error, open_db},
        migrations::{create_backup_in, migrate_pdf_candidate_in, migrate_pdf_process_in},
        paths::RuntimePaths,
    },
    types::PaperId,
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

pub const CANDIDATE_MARKER: &str = "isolated-native-text-v2\n";

pub struct PdfCandidate {
    pub db: Db,
    pub library_root: PathBuf,
    search_roots: Vec<PathBuf>,
    root: PathBuf,
    validation: bool,
    runtime: bool,
    production: bool,
    execution: Option<super::process::Policy>,
    // A producer owns admission until extraction and publication have both returned.
    pub admission: Arc<tokio::sync::Semaphore>,
    active: Mutex<Option<(uuid::Uuid, CancellationToken)>>,
}

pub struct OperationGuard {
    service: Arc<PdfCandidate>,
    id: uuid::Uuid,
}
impl Drop for OperationGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.service.active.lock()
            && active.as_ref().is_some_and(|(id, _)| *id == self.id)
        {
            *active = None;
        }
    }
}

fn cancelled(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(SasooError::Incomplete(
            "PDF cancellation requested; publication rejected before commit".into(),
        ))
    } else {
        Ok(())
    }
}

pub fn safe_filename(filename: &str) -> Result<String> {
    let raw = filename.replace('\\', "/");
    let name = raw.rsplit('/').next().unwrap_or("");
    if !name.to_lowercase().ends_with(".pdf") {
        return Err(SasooError::InvalidInput(
            "Only PDF files are accepted.".into(),
        ));
    }
    let stem = &name[..name.len() - 4];
    let mut safe = String::new();
    for c in stem.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
            c
        } else {
            '_'
        };
        if c != '_' || !safe.ends_with('_') {
            safe.push(c);
        }
        if safe.chars().count() == 80 {
            break;
        }
    }
    if safe.is_empty() {
        return Err(SasooError::InvalidInput("Invalid PDF filename.".into()));
    }
    // Avoid hidden/special path components after the legacy-compatible sanitization.
    let safe = format!("{safe}.pdf");
    component(&safe)?;
    Ok(safe)
}

impl PdfCandidate {
    pub fn with_execution(mut self, policy: super::process::Policy) -> Self {
        self.execution = Some(policy);
        self
    }

    fn extract(
        &self,
        input: &PdfInput,
        options: &super::PdfOptions,
        cancel: &CancellationToken,
        operation: uuid::Uuid,
    ) -> Result<super::enrichment::NativeDocument> {
        let policy = self.execution.as_ref().ok_or_else(|| {
            SasooError::Unsupported("PDF child execution policy is required".into())
        })?;

        let work = self.library_root.join(".sasoo-process");
        if !work.exists() {
            fs::create_dir(&work)?;
        }
        if work.symlink_metadata()?.file_type().is_symlink() {
            return Err(SasooError::Forbidden(
                "PDF work root cannot be a symlink".into(),
            ));
        }
        contained(&self.library_root, &work)?;
        super::process::extract_enriched(policy, input, options, cancel, operation, &work)
    }
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_in(validate_isolated_root(root)?, false, false)
    }

    pub fn open_validation(root: &Path) -> Result<Self> {
        Self::open_in(
            crate::runtime::validation_input::validate_validation_root(root)?,
            true,
            false,
        )
    }

    pub(crate) fn open_runtime(root: &Path) -> Result<Self> {
        Self::open_in(validate_isolated_root(root)?, false, true)
    }

    pub(crate) fn open_production(paths: &RuntimePaths) -> Result<Self> {
        Self::open_in_mode(
            paths.app_data_root.clone(),
            Some(paths.library_root.clone()),
            Some(paths.library_search_roots.clone()),
            false,
            true,
            true,
        )
    }

    fn open_in(root: PathBuf, validation: bool, runtime: bool) -> Result<Self> {
        Self::open_in_mode(root, None, None, validation, runtime, false)
    }

    fn open_in_mode(
        root: PathBuf,
        library_override: Option<PathBuf>,
        search_roots_override: Option<Vec<PathBuf>>,
        validation: bool,
        runtime: bool,
        production: bool,
    ) -> Result<Self> {
        let library = if production {
            let candidate = library_override.unwrap_or_else(|| root.join("library"));
            if candidate.symlink_metadata()?.file_type().is_symlink() || !candidate.is_dir() {
                return Err(SasooError::Forbidden(
                    "Production library must be a non-symlink directory".into(),
                ));
            }
            candidate.canonicalize()?
        } else {
            let marker = root.join(".sasoo-rust-pdf-candidate");
            if marker.symlink_metadata()?.file_type().is_symlink()
                || fs::read_to_string(marker)? != CANDIDATE_MARKER
            {
                return Err(SasooError::Forbidden(
                    "Explicit PDF candidate marker is required".into(),
                ));
            }
            let library = contained(&root, &root.join("library"))?;
            if library != root.join("library") || !library.is_dir() {
                return Err(SasooError::Forbidden(
                    "PDF library must be a direct isolated directory".into(),
                ));
            }
            library
        };
        for name in [
            "sasoo.db",
            "sasoo.db.runtime-owner.lock",
            "sasoo.db-wal",
            "sasoo.db-shm",
            "sasoo.db-journal",
        ] {
            if root
                .join(name)
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                return Err(SasooError::Forbidden(
                    "PDF database paths cannot be symlinks".into(),
                ));
            }
        }
        let paths = RuntimePaths {
            app_data_root: root.clone(),
            db_path: root.join("sasoo.db"),
            config_path: root.join("config.json"),
            default_library_root: library.clone(),
            library_root: library.clone(),
            library_search_roots: vec![library.clone()],
            owner_lock_path: root.join("sasoo.db.runtime-owner.lock"),
        };
        let db = open_db(&paths, DbAccess::ServerOwner)?;
        if runtime && (production || root.join(".sasoo-rust-development").try_exists()?) {
            crate::storage::rollback::backup_before_rust_in(&db, production)?;
            if production {
                db.blocking_call(|conn| {
                    let tx = conn
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                        .map_err(db_sql_error)?;
                    crate::http::papers::settle_legacy_active_for_production_upgrade(&tx)?;
                    tx.commit().map_err(db_sql_error)
                })?;
            }
            crate::storage::migrations::ensure_legacy_compat_in(&db, production)?;
        }
        let exists = db.blocking_call(move |conn| {
            if !runtime {
                ensure_idle(conn)?;
            }
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='pdf_candidate_versions')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_sql_error)
        })?;
        if !exists {
            let backup = create_backup_in(
                &db,
                &root.join(format!("pdf-candidate-before-{}.db", uuid::Uuid::new_v4())),
                production,
            )?;
            migrate_pdf_candidate_in(&db, &backup, production)?;
        }
        let operations = db.blocking_call(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='pdf_candidate_operations')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_sql_error)
        })?;
        if !operations {
            let backup = create_backup_in(
                &db,
                &root.join(format!("pdf-process-before-{}.db", uuid::Uuid::new_v4())),
                production,
            )?;
            migrate_pdf_process_in(&db, &backup, production)?;
        }
        // A collision or a partial schema is an error, never an invitation to repair it.
        db.blocking_call(|conn| {conn.prepare("SELECT v.version,v.paper_id,v.filename,v.source_sha256,v.options_sha256,v.document_sha256,c.version FROM pdf_candidate_versions v LEFT JOIN pdf_candidate_current c ON c.paper_id=v.paper_id LIMIT 0").map_err(db_sql_error)?; Ok(())})?;
        let search_roots = if production {
            search_roots_override
                .unwrap_or_else(|| vec![library.clone()])
                .into_iter()
                .filter_map(|p| p.canonicalize().ok())
                .collect()
        } else {
            vec![library.clone()]
        };
        Ok(Self {
            db,
            library_root: library,
            search_roots,
            root,
            validation,
            runtime,
            production,
            admission: Arc::new(tokio::sync::Semaphore::new(1)),
            active: Mutex::new(None),
            execution: None,
        })
    }

    pub fn register(
        self: &Arc<Self>,
        id: uuid::Uuid,
        cancel: CancellationToken,
    ) -> Result<OperationGuard> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| SasooError::Internal("PDF operation registry stopped".into()))?;
        if active.is_some() {
            return Err(SasooError::StorageBusy(
                "A PDF operation still owns admission".into(),
            ));
        }
        self.record_operation(id)?;
        *active = Some((id, cancel));
        Ok(OperationGuard {
            service: self.clone(),
            id,
        })
    }

    fn record_operation(&self, id: uuid::Uuid) -> Result<()> {
        self.db.blocking_call(move |c| {
            c.execute(
                "INSERT INTO pdf_candidate_operations(operation_id) VALUES(?1)",
                [id.to_string()],
            )
            .map_err(db_sql_error)?;
            Ok(())
        })
    }

    fn operation(&self) -> Result<uuid::Uuid> {
        if let Some((id, _)) = self
            .active
            .lock()
            .map_err(|_| SasooError::Internal("PDF registry stopped".into()))?
            .as_ref()
        {
            return Ok(*id);
        }
        let id = uuid::Uuid::new_v4();
        self.record_operation(id)?;
        Ok(id)
    }

    pub fn operation_status(&self, id: uuid::Uuid) -> Result<Value> {
        self.db.blocking_call(move |c| {
            let version: Option<String> = c.query_row("SELECT version FROM pdf_candidate_operations WHERE operation_id=?1", [id.to_string()], |r|r.get(0)).optional().map_err(db_sql_error)?.ok_or_else(||SasooError::NotFound("PDF operation not found".into()))?;
            Ok(json!({"operation_id":id,"publication_state":if version.is_some(){"committed"}else{"unknown"},"version":version,"automatic_retry":false}))
        })
    }

    pub fn cancel(&self, id: uuid::Uuid) -> Result<bool> {
        let active = self
            .active
            .lock()
            .map_err(|_| SasooError::Internal("PDF operation registry stopped".into()))?;
        if let Some((current, token)) = active.as_ref().filter(|(current, _)| *current == id) {
            let _ = current;
            token.cancel();
            return Ok(true);
        }
        Ok(false)
    }

    fn check_authority(&self) -> Result<()> {
        if self.production {
            let root_meta = self.root.symlink_metadata()?;
            let lib_meta = self.library_root.symlink_metadata()?;
            if self.db.access() != DbAccess::ServerOwner
                || !self.root.is_absolute()
                || root_meta.file_type().is_symlink()
                || !root_meta.is_dir()
                || self.root.canonicalize()? != self.root
                || lib_meta.file_type().is_symlink()
                || !lib_meta.is_dir()
                || self.library_root.canonicalize()? != self.library_root
            {
                return Err(SasooError::Forbidden(
                    "Production PDF authority changed".into(),
                ));
            }
            return Ok(());
        }
        let root = if self.validation {
            crate::runtime::validation_input::validate_validation_root(&self.root)?
        } else {
            validate_isolated_root(&self.root)?
        };
        if self.db.access() != DbAccess::ServerOwner
            || root != self.root
            || read_bounded(&self.root.join(".sasoo-rust-pdf-candidate"), 128)?
                != CANDIDATE_MARKER.as_bytes()
            || contained(&self.root, &self.root.join("library"))? != self.library_root
        {
            return Err(SasooError::Forbidden(
                "PDF candidate authority changed".into(),
            ));
        }
        if !self.runtime {
            self.db.blocking_call(|conn| ensure_idle(conn))?;
        }
        Ok(())
    }

    fn folder_with_name(&self, id: PaperId) -> Result<(String, PathBuf)> {
        let folder: String = self.db.blocking_call(move |conn| {
            conn.query_row("SELECT folder_name FROM papers WHERE id=?1", [id.0], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_sql_error)?
            .ok_or_else(|| SasooError::NotFound("Paper not found".into()))
        })?;
        component(&folder)?;
        if self.production {
            for root in &self.search_roots {
                let candidate = root.join(&folder);
                if candidate.exists() {
                    return Ok((folder.clone(), contained(root, &candidate)?));
                }
            }
        }
        let path = contained(&self.library_root, &self.library_root.join(&folder))?;
        Ok((folder, path))
    }

    fn folder(&self, id: PaperId) -> Result<PathBuf> {
        self.folder_with_name(id).map(|(_, path)| path)
    }

    fn version_dir(&self, folder: &Path, version: &str) -> Result<PathBuf> {
        component(version)?;
        let parent = folder.join(".sasoo-runtime/pdf");
        contained(folder, &parent)?;
        contained(&parent, &parent.join(version))
    }

    pub fn load(
        &self,
        id: PaperId,
        historical: Option<String>,
    ) -> Result<(VersionReceipt, DocumentArtifact)> {
        self.load_enriched(id, historical)
            .map(|(receipt, artifact)| (receipt, artifact.document))
    }
    pub(crate) fn load_enriched(
        &self,
        id: PaperId,
        historical: Option<String>,
    ) -> Result<(VersionReceipt, super::enrichment::NativeDocument)> {
        self.check_authority()?;
        let folder = self.folder(id)?;
        let history = historical.is_some();
        let (version, filename, source, options, document_hash): (String,String,String,String,String) = self.db.blocking_call(move |conn| {
            conn.query_row("SELECT version,filename,source_sha256,options_sha256,document_sha256 FROM pdf_candidate_versions WHERE paper_id=?1 AND version=COALESCE(?2,(SELECT version FROM pdf_candidate_current WHERE paper_id=?1))",params![id.0,historical],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(db_sql_error)?.ok_or_else(||SasooError::NotFound("No published native extraction".into()))
        })?;
        component(&filename)?;
        let (receipt, artifact) =
            load_version(&self.version_dir(&folder, &version)?, &document_hash)?;
        if receipt.version != version
            || receipt.source_sha256 != source
            || receipt
                .options
                .options_hash
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                != options
        {
            return Err(SasooError::Conflict(
                "PDF catalog and receipt disagree".into(),
            ));
        }
        if !history
            && (receipt.options != native_options()
                || hash(&read_bounded(
                    &contained(&folder, &folder.join(filename))?,
                    MAX_PDF_BYTES as u64,
                )?) != source)
        {
            return Err(SasooError::Conflict(
                "PDF source or extraction settings changed; current text is stale".into(),
            ));
        }
        Ok((receipt, artifact))
    }

    fn service(&self, id: PaperId, text_ready: bool) -> PaperService {
        PaperService {
            db: self.db.clone(),
            observations: BTreeMap::from([(
                id.0,
                PaperObservation {
                    resolved_title: None,
                    text_ready,
                    visual_ready: false,
                    visual_state: "partial".into(),
                    visual_error: None,
                    openalex_field: None,
                },
            )]),
            domain_agents: BTreeMap::new(),
            filesystem_root: None,
        }
    }

    pub(crate) fn verify_chat_pages(
        &self,
        input: &PdfInput,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>> {
        let artifact = self.extract(input, &native_options(), cancel, uuid::Uuid::new_v4())?;
        Ok(super::artifacts::page_text(&artifact.document))
    }

    pub fn analysis_source(
        &self,
        id: PaperId,
    ) -> Result<(PathBuf, VersionReceipt, DocumentArtifact)> {
        let (receipt, document) = self.load(id, None)?;
        if receipt.pages_with_text == 0 {
            return Err(SasooError::InvalidInput(
                "No native text was found. Import a searchable PDF after optical character recognition (OCR).".into(),
            ));
        }
        let version = receipt.version.clone();
        let filename: String = self.db.blocking_call(move |conn| {
            conn.query_row(
                "SELECT filename FROM pdf_candidate_versions WHERE paper_id=?1 AND version=?2",
                params![id.0, version],
                |row| row.get(0),
            )
            .map_err(db_sql_error)
        })?;
        component(&filename)?;
        let folder = self.folder(id)?;
        Ok((
            contained(&folder, &folder.join(filename))?,
            receipt,
            document,
        ))
    }

    /// Ensure a native extraction exists for `id`, adopting a legacy Python
    /// paper's original PDF in production without touching saved legacy results.
    pub fn ensure_analysis_source(
        &self,
        id: PaperId,
    ) -> Result<(PathBuf, VersionReceipt, DocumentArtifact)> {
        match self.analysis_source(id) {
            Err(SasooError::NotFound(_)) if self.production => {
                let _permit = self.admission.try_acquire().map_err(|_| {
                    SasooError::StorageBusy("A PDF operation is still running".into())
                })?;
                self.adopt_legacy(id, &CancellationToken::new())
            }
            other => other,
        }
    }

    /// Same as `ensure_analysis_source` when the caller already holds `self.admission`.
    pub fn ensure_analysis_source_admitted(
        &self,
        id: PaperId,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, VersionReceipt, DocumentArtifact)> {
        match self.analysis_source(id) {
            Err(SasooError::NotFound(_)) if self.production => self.adopt_legacy(id, cancel),
            other => other,
        }
    }

    fn adopt_legacy(
        &self,
        id: PaperId,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, VersionReceipt, DocumentArtifact)> {
        self.check_authority()?;
        let deleted: bool = self.db.blocking_call(move |conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)",
                [id.0],
                |r| r.get(0),
            )
            .map_err(db_sql_error)
        })?;
        if deleted {
            return Err(SasooError::NotFound("Paper not found".into()));
        }
        let (folder_name, folder) = self.folder_with_name(id)?;
        let meta = fs::symlink_metadata(&folder).map_err(|_| {
            SasooError::NotFound("논문 폴더에서 원본 PDF 파일을 찾을 수 없습니다.".into())
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(SasooError::Forbidden(
                "Paper folder must be a non-symlink directory".into(),
            ));
        }
        let mut pdfs: Vec<(String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if file_name.starts_with('.') || !file_name.to_ascii_lowercase().ends_with(".pdf") {
                continue;
            }
            let path = entry.path();
            let entry_meta = fs::symlink_metadata(&path)?;
            if entry_meta.file_type().is_symlink() || !entry_meta.is_file() {
                continue;
            }
            pdfs.push((file_name, path));
        }
        let (filename, pdf_path) = match pdfs.len() {
            0 => {
                return Err(SasooError::NotFound(
                    "논문 폴더에서 원본 PDF 파일을 찾을 수 없습니다.".into(),
                ));
            }
            1 => pdfs.pop().unwrap(),
            _ => {
                let preferred = format!("{folder_name}.pdf");
                let matches: Vec<_> = pdfs
                    .into_iter()
                    .filter(|(name, _)| name.eq_ignore_ascii_case(&preferred))
                    .collect();
                if matches.len() == 1 {
                    matches.into_iter().next().unwrap()
                } else {
                    return Err(SasooError::Conflict(
                        "논문 폴더에 여러 PDF 파일이 있어 자동 전환할 수 없습니다.".into(),
                    ));
                }
            }
        };
        component(&filename)?;
        let pdf_path = contained(&folder, &pdf_path)?;
        let bytes = read_bounded(&pdf_path, MAX_PDF_BYTES as u64)?;
        if !valid_pdf_header(&bytes) {
            return Err(SasooError::InvalidInput("Invalid PDF header.".into()));
        }
        let source_sha256: [u8; 32] = Sha256::digest(&bytes).into();
        let operation = self.operation()?;
        let options = native_options();
        let mut artifact = self.extract(
            &PdfInput {
                path: pdf_path.clone(),
                source_sha256,
            },
            &options,
            cancel,
            operation,
        )?;
        // Legacy adoption must never modify existing legacy figures or folders.
        artifact.drop_images();
        cancelled(cancel)?;
        let runtime_dir = folder.join(".sasoo-runtime");
        if let Ok(m) = fs::symlink_metadata(&runtime_dir)
            && (m.file_type().is_symlink() || !m.is_dir())
        {
            return Err(SasooError::Forbidden(
                "Runtime directory cannot be a symlink".into(),
            ));
        }
        let parent = runtime_dir.join("pdf");
        fs::create_dir_all(&parent)?;
        if parent.symlink_metadata()?.file_type().is_symlink() {
            return Err(SasooError::Forbidden(
                "PDF runtime directory cannot be a symlink".into(),
            ));
        }
        let parent = contained(&folder, &parent)?;
        let version = uuid::Uuid::new_v4().to_string();
        let receipt = save_version(
            &parent.join(&version),
            &version,
            &artifact,
            &options,
            NATIVE_SETTINGS,
        )?;
        load_version(&parent.join(&version), &receipt.document_sha256)?;
        cancelled(cancel)?;
        self.check_authority()?;
        let token = cancel.clone();
        let _publication_guard = self
            .active
            .lock()
            .map_err(|_| SasooError::Internal("PDF publication fence stopped".into()))?;
        let pdf_check = pdf_path.clone();
        let name_for_tx = filename.clone();
        self.db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            let allowed: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND quiescing=0)
                     AND EXISTS(SELECT 1 FROM papers WHERE id=?1)
                     AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)",
                    [id.0],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)?;
            if !allowed {
                return Err(SasooError::Conflict(
                    "Paper is unavailable or runtime is shutting down".into(),
                ));
            }
            cancelled(&token)?;
            if let Some(existing) = tx
                .query_row(
                    "SELECT version FROM pdf_candidate_current WHERE paper_id=?1",
                    [id.0],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(db_sql_error)?
            {
                publish_operation(&tx, operation, &existing)?;
                tx.commit().map_err(db_sql_error)?;
                return Ok(());
            }
            if hash(&read_bounded(&pdf_check, MAX_PDF_BYTES as u64)?) != receipt.source_sha256 {
                return Err(SasooError::Conflict(
                    "Source PDF changed before legacy adoption commit".into(),
                ));
            }
            insert_version(&tx, id, &name_for_tx, &receipt)?;
            publish_operation(&tx, operation, &receipt.version)?;
            tx.commit().map_err(db_sql_error)
        })?;
        drop(_publication_guard);
        self.analysis_source(id)
    }

    pub(crate) fn extraction_status(&self, id: PaperId) -> Result<(bool, Value)> {
        Ok(match self.load(id, None) {
            Ok((receipt, _)) => (
                receipt.pages_with_text > 0,
                serde_json::to_value(receipt).map_err(|e| SasooError::Internal(e.to_string()))?,
            ),
            Err(
                SasooError::Conflict(message)
                | SasooError::Incomplete(message)
                | SasooError::InvalidInput(message),
            ) => (
                false,
                json!({"text_state":"stale_or_invalid","error":message,"analysis_state":"not_run","page_evidence":"page_unverified"}),
            ),
            Err(SasooError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => (
                false,
                json!({"text_state":"missing","analysis_state":"not_run"}),
            ),
            Err(error) => return Err(error),
        })
    }

    pub fn paper(&self, id: PaperId) -> Result<Value> {
        let (text_ready, extraction) = self.extraction_status(id)?;
        let service = self.service(id, text_ready);
        let PaperDto { fields } = if self.runtime {
            let row = crate::storage::legacy::read_paper(&self.db, id)?
                .ok_or_else(|| SasooError::NotFound(format!("Paper {} not found.", id.0)))?;
            service.present(row.fields)?
        } else {
            service.get_paper(id)?
        };
        let mut value = Value::Object(fields);
        value["read_only"] = json!(true);
        value["pdf_candidate"] = json!(true);
        value["extraction"] = extraction;
        Ok(value)
    }

    pub fn assets(&self) -> AssetService {
        AssetService {
            db: self.db.clone(),
            search_roots: vec![self.library_root.clone()],
            access: AssetAccess::default(),
        }
    }

    pub fn import_pdf(
        &self,
        filename: &str,
        bytes: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Value> {
        self.check_authority()?;
        cancelled(cancel)?;
        let operation = self.operation()?;
        let filename = safe_filename(filename)?;
        if bytes.len() > MAX_PDF_BYTES {
            return Err(SasooError::InvalidInput(
                "PDF files must not exceed 100 MB.".into(),
            ));
        }
        if !valid_pdf_header(bytes) {
            return Err(SasooError::InvalidInput(
                "The uploaded file is not a valid PDF.".into(),
            ));
        }
        let staging = self.library_root.join(".sasoo-staging");
        match fs::create_dir(&staging) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        if staging.symlink_metadata()?.file_type().is_symlink() {
            return Err(SasooError::Forbidden("Staging cannot be a symlink".into()));
        }
        contained(&self.library_root, &staging)?;
        let folder_name = format!("pdf-{}", uuid::Uuid::new_v4());
        let staged = staging.join(&folder_name);
        fs::create_dir(&staged)?;
        let source_path = staged.join(&filename);
        write_new(&source_path, bytes)?;
        let options = native_options();
        let mut artifact = self.extract(
            &PdfInput {
                path: source_path.clone(),
                source_sha256: Sha256::digest(bytes).into(),
            },
            &options,
            cancel,
            operation,
        )?;
        cancelled(cancel)?;
        stage_visuals(&mut artifact, &staged, "", cancel)?;
        let version = uuid::Uuid::new_v4().to_string();
        fs::create_dir_all(staged.join(".sasoo-runtime/pdf"))?;
        let receipt = save_version(
            &staged.join(".sasoo-runtime/pdf").join(&version),
            &version,
            &artifact,
            &options,
            NATIVE_SETTINGS,
        )?;
        load_version(
            &staged.join(".sasoo-runtime/pdf").join(&version),
            &receipt.document_sha256,
        )?;
        if hash(&read_bounded(&source_path, MAX_PDF_BYTES as u64)?) != receipt.source_sha256 {
            return Err(SasooError::Conflict("Staged source changed".into()));
        }
        cancelled(cancel)?;
        self.check_authority()?;
        let final_dir = self.library_root.join(&folder_name);
        // create_dir is the no-replace reservation; only our new files move into it.
        fs::create_dir(&final_dir)?;
        for entry in fs::read_dir(&staged)? {
            let path = entry?.path();
            fs::rename(&path, final_dir.join(path.file_name().unwrap()))?;
        }
        cancelled(cancel)?;
        let metadata = artifact
            .metadata
            .ok_or_else(|| SasooError::Incomplete("Missing PDF metadata report".into()))?;
        let title = metadata
            .title
            .unwrap_or_else(|| filename.trim_end_matches(".pdf").to_owned());
        let runtime = self.runtime;
        let saved = receipt.clone();
        let token = cancel.clone();
        #[cfg(test)]
        checkpoint("before_commit")?;
        let _publication_guard = self
            .active
            .lock()
            .map_err(|_| SasooError::Internal("PDF publication fence stopped".into()))?;
        let id = self.db.blocking_call(move |conn| {
            let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_sql_error)?;
            if runtime {
                let accepting: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND quiescing=0)", [], |r| r.get(0)).map_err(db_sql_error)?;
                if !accepting { return Err(SasooError::Conflict("Development runtime is shutting down".into())); }
            } else {
                ensure_idle(&tx)?;
            }
            cancelled(&token)?;
            if hash(&read_bounded(&final_dir.join(&filename),MAX_PDF_BYTES as u64)?) != saved.source_sha256 {
                return Err(SasooError::Conflict("Source changed before publication".into()));
            }
            tx.execute("INSERT INTO papers(title,folder_name,domain,agent_used,status,authors,doi,year) VALUES(?1,?2,?3,'general','pending',?4,?5,?6)",params![title,folder_name,metadata.domain,metadata.authors,metadata.doi,metadata.year]).map_err(db_sql_error)?;
            let id=PaperId(tx.last_insert_rowid());
            for (index,image) in artifact.images.iter().enumerate(){
                image.insert(&tx,id.0,&folder_name,"",index)?;
            }
            for table in &artifact.tables {
                table.insert(&tx,id.0,&folder_name,"")?;
            }
            insert_version(&tx,id,&filename,&saved)?;
            publish_operation(&tx, operation, &saved.version)?;
            tx.commit().map_err(db_sql_error)?;
            Ok(id)
        })?;
        drop(_publication_guard);
        #[cfg(test)]
        checkpoint("after_commit")?;
        self.paper(id)
    }

    /// Extract the figures and tables of a saved paper again and replace the registered ones. The
    /// text version stays, so that saved results keep their source. Old files stay on disk.
    pub fn replace_visuals(&self, id: PaperId, cancel: &CancellationToken) -> Result<Value> {
        if !self.runtime {
            return Err(SasooError::Unsupported("A runtime is required".into()));
        }
        // A paper of the Python version has no text version, and one of an older extractor is stale.
        let (source, receipt, _) = match self.load(id, None) {
            Ok(_) => self.analysis_source(id),
            Err(SasooError::NotFound(_)) if self.production => self.adopt_legacy(id, cancel),
            Err(SasooError::Conflict(_)) => {
                self.refresh(id, cancel)?;
                self.analysis_source(id)
            }
            Err(error) => Err(error),
        }?;
        let version = receipt.version;
        let current = version.clone();
        self.db
            .blocking_call(move |conn| check_replaceable(conn, id, &current))?;
        self.check_authority()?;
        let operation = self.operation()?;
        let source_sha256: [u8; 32] =
            Sha256::digest(read_bounded(&source, MAX_PDF_BYTES as u64)?).into();
        let mut artifact = self.extract(
            &PdfInput {
                path: source.clone(),
                source_sha256,
            },
            &native_options(),
            cancel,
            operation,
        )?;
        let (folder_name, folder) = self.folder_with_name(id)?;
        let batch = format!("{}/", uuid::Uuid::new_v4());
        stage_visuals(&mut artifact, &folder, &batch, cancel)?;
        self.check_authority()?;
        let token = cancel.clone();
        let _publication_guard = self
            .active
            .lock()
            .map_err(|_| SasooError::Internal("PDF publication fence stopped".into()))?;
        self.db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            check_replaceable(&tx, id, &version)?;
            cancelled(&token)?;
            if hash(&read_bounded(&source, MAX_PDF_BYTES as u64)?) != receipt.source_sha256 {
                return Err(SasooError::Conflict("Source PDF changed before commit".into()));
            }
            // Finding nothing must not remove what the paper has.
            if !artifact.images.is_empty() {
                let old: Vec<(i64, Option<String>, Option<String>)> = tx
                    .prepare("SELECT id,figure_num,detailed_explanation FROM figures WHERE paper_id=?1")
                    .and_then(|mut stmt| {
                        stmt.query_map([id.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                            .collect()
                    })
                    .map_err(db_sql_error)?;
                let newest = old.iter().map(|row| row.0).max();
                for (index, image) in artifact.images.iter().enumerate() {
                    image.insert(&tx, id.0, &folder_name, &batch, index)?;
                }
                for (old, label, text) in old {
                    // The user paid for an explanation. Move it, or keep its figure.
                    let text = text.filter(|t| !t.trim().is_empty());
                    let number = label.as_deref().and_then(figure_number);
                    let moved = match (&text, number) {
                        (None, _) => true,
                        (Some(_), None) => false,
                        (Some(text), Some(number)) => tx
                            .execute(
"UPDATE figures SET detailed_explanation=?1 WHERE paper_id=?2 AND figure_num=?3 AND id>?4 AND detailed_explanation IS NULL",
                                params![text, id.0, format!("Fig. {number}"), newest],
                            )
                            .map_err(db_sql_error)?
                            > 0,
                    };
                    if moved {
                        tx.execute("DELETE FROM figures WHERE id=?1", [old])
                            .map_err(db_sql_error)?;
                    }
                }
            }
            if !artifact.tables.is_empty() {
                tx.execute("DELETE FROM tables WHERE paper_id=?1", [id.0])
                    .map_err(db_sql_error)?;
                for table in &artifact.tables {
                    table.insert(&tx, id.0, &folder_name, &batch)?;
                }
            }
            tx.execute(
                "UPDATE pdf_candidate_operations SET version=?1 WHERE operation_id=?2",
                params![version, operation.to_string()],
            )
            .map_err(db_sql_error)?;
            tx.commit().map_err(db_sql_error)
        })?;
        drop(_publication_guard);
        self.paper(id)
    }

    pub fn refresh(&self, id: PaperId, cancel: &CancellationToken) -> Result<Value> {
        self.check_authority()?;
        let operation = self.operation()?;
        let folder = self.folder(id)?;
        let (filename, previous): (String,String) = self.db.blocking_call(move |conn|conn.query_row("SELECT v.filename,v.version FROM pdf_candidate_versions v JOIN pdf_candidate_current c ON c.version=v.version AND c.paper_id=v.paper_id WHERE c.paper_id=?1",[id.0],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db_sql_error)?.ok_or_else(||SasooError::NotFound("Native extraction not found".into())))?;
        component(&filename)?;
        let source = contained(&folder, &folder.join(&filename))?;
        let bytes = read_bounded(&source, MAX_PDF_BYTES as u64)?;
        let options = native_options();
        let mut artifact = self.extract(
            &PdfInput {
                path: source.clone(),
                source_sha256: Sha256::digest(&bytes).into(),
            },
            &options,
            cancel,
            operation,
        )?;
        // Refresh retains registered PNGs and their user-visible identities. A newer extractor
        // finds other figures, so the new document must keep describing the registered ones.
        // Refresh also repairs a damaged version, whose figures cannot be read.
        if let Ok((_, registered)) = self.load_enriched(id, Some(previous.clone())) {
            artifact.images = registered.images;
            artifact.tables = registered.tables;
        }
        artifact.drop_images();
        let parent = folder.join(".sasoo-runtime/pdf");
        contained(&folder, &parent)?;
        let version = uuid::Uuid::new_v4().to_string();
        let receipt = save_version(
            &parent.join(&version),
            &version,
            &artifact,
            &options,
            NATIVE_SETTINGS,
        )?;
        load_version(&parent.join(&version), &receipt.document_sha256)?;
        cancelled(cancel)?;
        self.check_authority()?;
        let token = cancel.clone();
        #[cfg(test)]
        checkpoint("before_commit")?;
        let _publication_guard = self
            .active
            .lock()
            .map_err(|_| SasooError::Internal("PDF publication fence stopped".into()))?;
        let runtime = self.runtime;
        self.db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            if runtime {
                let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND quiescing=0) AND NOT EXISTS(SELECT 1 FROM runtime_executions WHERE paper_id=?1 AND state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')) AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1) AND EXISTS(SELECT 1 FROM pdf_candidate_versions WHERE version=?2 AND paper_id=?1 AND source_sha256=?3)",params![id.0,previous,receipt.source_sha256],|row|row.get(0)).map_err(db_sql_error)?;
                if !allowed {return Err(SasooError::Conflict("Refresh requires an idle paper and unchanged PDF. Import a changed PDF separately.".into()));}
            } else {
                ensure_idle(&tx)?;
            }
            cancelled(&token)?;
            let current: String = tx
                .query_row(
                    "SELECT version FROM pdf_candidate_current WHERE paper_id=?1",
                    [id.0],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)?;
            if current != previous
                || hash(&read_bounded(&source, MAX_PDF_BYTES as u64)?) != receipt.source_sha256
            {
                return Err(SasooError::Conflict(
                    "Source or published version changed before commit".into(),
                ));
            }
            insert_version(&tx, id, &filename, &receipt)?;
            publish_operation(&tx, operation, &receipt.version)?;
            tx.commit().map_err(db_sql_error)
        })?;
        drop(_publication_guard);
        #[cfg(test)]
        checkpoint("after_commit")?;
        self.paper(id)
    }
}

/// The figures of a paper can change only while nothing uses them.
fn check_replaceable(conn: &rusqlite::Connection, id: PaperId, version: &str) -> Result<()> {
    let (idle, explained): (bool, bool) = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND quiescing=0)
             AND NOT EXISTS(SELECT 1 FROM runtime_executions WHERE paper_id=?1 AND state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit'))
             AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)
             AND EXISTS(SELECT 1 FROM pdf_candidate_current WHERE paper_id=?1 AND version=?2),
             NOT EXISTS(SELECT 1 FROM runtime_operations WHERE paper_id=?1 AND kind='FigureInteractive' AND state IN ('active','recovery_unknown'))",
            params![id.0, version],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db_sql_error)?;
    if !idle {
        return Err(SasooError::Conflict(
            "끝나지 않은 분석이 있어요. 분석을 마친 뒤에 다시 추출해 주세요.".into(),
        ));
    }
    if !explained {
        return Err(SasooError::Conflict(
            "끝나지 않은 그림 설명이 있어요. 그림 설명을 먼저 확인해 주세요.".into(),
        ));
    }
    Ok(())
}

/// Write the image and table files of a document into new folders below `folder`.
fn stage_visuals(
    artifact: &mut super::enrichment::NativeDocument,
    folder: &Path,
    batch: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let figures = folder.join("figures").join(batch);
    if !artifact.images.is_empty() {
        fs::create_dir_all(&figures)?;
        contained(folder, &figures)?;
    }
    for (index, image) in artifact.images.iter_mut().enumerate() {
        cancelled(cancel)?;
        image.stage(&figures, index)?;
    }
    let tables = folder.join("tables").join(batch);
    if !artifact.tables.is_empty() {
        fs::create_dir_all(&tables)?;
        contained(folder, &tables)?;
    }
    for table in &mut artifact.tables {
        cancelled(cancel)?;
        table.stage(&tables)?;
    }
    Ok(())
}

/// "Fig. 3", "Figure 3" and "3" name the same figure. "Image 3" and "Figure S3" have no number.
fn figure_number(label: &str) -> Option<u32> {
    let label = label.trim().to_lowercase();
    let label = ["figure", "fig.", "fig", "그림"]
        .iter()
        .find_map(|prefix| label.strip_prefix(prefix))
        .unwrap_or(&label);
    label.trim().trim_end_matches(['.', ':']).parse().ok()
}

fn insert_version(
    conn: &rusqlite::Connection,
    id: PaperId,
    filename: &str,
    receipt: &VersionReceipt,
) -> Result<()> {
    let options = receipt
        .options
        .options_hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    conn.execute("INSERT INTO pdf_candidate_versions(version,paper_id,filename,source_sha256,options_sha256,document_sha256) VALUES(?1,?2,?3,?4,?5,?6)",params![receipt.version,id.0,filename,receipt.source_sha256,options,receipt.document_sha256]).map_err(db_sql_error)?;
    conn.execute("INSERT INTO pdf_candidate_current(paper_id,version) VALUES(?1,?2) ON CONFLICT(paper_id) DO UPDATE SET version=excluded.version",params![id.0,receipt.version]).map_err(db_sql_error)?;
    Ok(())
}

fn publish_operation(
    conn: &rusqlite::Connection,
    operation: uuid::Uuid,
    version: &str,
) -> Result<()> {
    if conn.execute("UPDATE pdf_candidate_operations SET version=?1 WHERE operation_id=?2 AND version IS NULL", params![version,operation.to_string()]).map_err(db_sql_error)? != 1 {
        return Err(SasooError::Conflict("PDF operation has already committed or lost its identity".into()));
    }
    Ok(())
}

#[cfg(test)]
mod fault_tests {
    use super::*;
    mod fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/library_fixture.rs"
        ));
    }

    #[test]
    fn partial_storage_and_commit_response_boundaries_preserve_success_and_legacy() {
        for fault in [
            "new.pdf",
            "document.json",
            "receipt.json",
            "before_commit",
            "after_commit",
        ] {
            let root = tempfile::tempdir().unwrap();
            fixture::seed(root.path(), true);
            rusqlite::Connection::open(root.path().join("sasoo.db"))
                .unwrap()
                .execute("UPDATE papers SET status='pending'", [])
                .unwrap();
            fs::write(
                root.path().join(".sasoo-rust-pdf-candidate"),
                CANDIDATE_MARKER,
            )
            .unwrap();
            let executable = std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("sasoo-backend");
            let s = PdfCandidate::open(root.path()).unwrap().with_execution(
                super::super::process::Policy::new(executable, std::time::Duration::from_secs(5)),
            );
            let saved = s
                .import_pdf(
                    "source.pdf",
                    &fixture::minimal_pdf(),
                    &CancellationToken::new(),
                )
                .unwrap();
            let id = PaperId(saved["id"].as_i64().unwrap());
            let version = saved["extraction"]["version"].as_str().unwrap().to_owned();
            let legacy = fs::read(root.path().join("library/one/.document_context.json")).unwrap();
            FAULT.with(|f| f.set(Some(fault)));
            let result = s.import_pdf(
                "new.pdf",
                &fixture::minimal_pdf(),
                &CancellationToken::new(),
            );
            FAULT.with(|f| f.set(None));
            assert!(result.is_err(), "{fault}");
            assert_eq!(s.load(id, None).unwrap().0.version, version);
            assert_eq!(
                fs::read(root.path().join("library/one/.document_context.json")).unwrap(),
                legacy
            );
            let count =
                s.db.blocking_call(|c| {
                    c.query_row(
                        "SELECT COUNT(*) FROM pdf_candidate_operations WHERE version IS NOT NULL",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(db_sql_error)
                })
                .unwrap();
            assert_eq!(
                count,
                if fault == "after_commit" { 2 } else { 1 },
                "{fault}"
            );
        }
    }
}
