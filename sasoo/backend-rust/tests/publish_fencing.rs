use sasoo_backend::runtime::publish::{AnalysisPublisher, ArtifactProvenance, ArtifactValidator};
use sasoo_backend::{
    error::SasooError,
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{AttemptId, CommitScope, ExecutionId, Generation, Json, PaperId, StageVerdict},
};
use tempfile::TempDir;
use uuid::Uuid;
#[path = "support/synthetic_replay.rs"]
mod synthetic;

struct Valid;
impl ArtifactValidator for Valid {
    fn validate(&self, value: &Json) -> StageVerdict {
        if value.get("result").and_then(Json::as_str).is_some() {
            StageVerdict::Valid
        } else {
            StageVerdict::Invalid {
                reason: "result missing".into(),
            }
        }
    }
}

fn fixture() -> (TempDir, Db, AnalysisPublisher, CommitScope) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let scope = CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(Uuid::new_v4()),
        attempt_id: AttemptId(Uuid::new_v4()),
        generation: Generation(3),
    };
    let inserted = scope.clone();
    let instance = Uuid::new_v4();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','fixture','analyzing')", []).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts,pid) VALUES(1,'running',3,1,?1)", [std::process::id()]).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![vec![7u8;32], inserted.execution_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?2,0,'running',?4,3,1)",rusqlite::params![inserted.execution_id.0.to_string(),vec![7u8;32],b"fixture".as_slice(),inserted.attempt_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) SELECT ?1,?2,1,3,'running','nonce','boot',json_object('owner_id',owner_id,'pid',?3,'instance_id',?4),1 FROM runtime_server_state WHERE singleton=1",rusqlite::params![inserted.attempt_id.0.to_string(),inserted.execution_id.0.to_string(),std::process::id(),instance.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json) VALUES('request-1',1,?1,?2,3,'completed','{}')",rusqlite::params![inserted.execution_id.0.to_string(),inserted.attempt_id.0.to_string()]).unwrap();
        Ok(())
    }).unwrap();
    let owner: String = db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    let worker_db = open_db(&paths, DbAccess::Worker).unwrap();
    let publisher =
        AnalysisPublisher::open(worker_db, root.join("artifacts"), owner, instance).unwrap();
    (dir, db, publisher, scope)
}
fn provenance() -> ArtifactProvenance {
    ArtifactProvenance {
        source_sha256: [7; 32],
        config_sha256: [7; 32],
        text_sha256: [8; 32],
        input_sha256: [9; 32],
    }
}
fn old_result(dir: &TempDir, db: &Db, resource: &str) -> sasoo_backend::types::VersionId {
    use sha2::{Digest, Sha256};
    let version = sasoo_backend::types::VersionId(Uuid::new_v4());
    let bytes = br#"{"result":"previous"}"#;
    let hash = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let path = format!("results/{}.json", version.0);
    std::fs::write(dir.path().join("artifacts").join(&path), bytes).unwrap();
    let resource = resource.to_owned();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO runtime_artifact_versions(version_id,paper_id,resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms) VALUES(?1,1,?2,?3,?4,'ready','{}',0)", rusqlite::params![version.0.to_string(),resource,hash,path]).unwrap();
        c.execute("INSERT INTO runtime_latest(paper_id,resource_key,version_id) VALUES(1,?1,?2)",rusqlite::params![resource,version.0.to_string()]).unwrap();
        Ok(())
    }).unwrap();
    version
}
fn latest(db: &Db, resource: &str) -> Option<String> {
    use rusqlite::OptionalExtension;
    let resource = resource.to_owned();
    db.blocking_call(move |c| {
        Ok(c.query_row(
            "SELECT version_id FROM runtime_latest WHERE paper_id=1 AND resource_key=?1",
            [resource],
            |r| r.get(0),
        )
        .optional()
        .unwrap())
    })
    .unwrap()
}
fn checkpoint(
    p: &AnalysisPublisher,
    s: &CommitScope,
    resource: &str,
) -> sasoo_backend::types::VersionId {
    let staged = p
        .stage_artifact(s, resource, br#"{"result":"new"}"#, provenance(), &Valid)
        .unwrap();
    p.publish_checkpoint(&staged, &Valid).unwrap()
}
fn checkpoints(p: &AnalysisPublisher, s: &CommitScope) -> Vec<sasoo_backend::types::VersionId> {
    [
        "analysis/screening",
        "analysis/citation",
        "analysis/visual",
        "analysis/recipe",
        "analysis/deep_dive",
    ]
    .iter()
    .map(|key| checkpoint(p, s, key))
    .collect()
}
#[test]
fn checkpoint_only_and_completion_failure_preserve_all_previous_latest() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let versions = checkpoints(&p, &scope);
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
    db.blocking_call(|c| { c.execute_batch("CREATE TRIGGER reject_latest BEFORE UPDATE ON analysis_runs BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap(); Ok(()) }).unwrap();
    assert!(p.finish_partial(&scope, &versions).is_err());
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
    assert_eq!(p.read_version(old).unwrap(), br#"{"result":"previous"}"#);
    db.blocking_call(|c| {
        c.execute_batch("DROP TRIGGER reject_latest").unwrap();
        Ok(())
    })
    .unwrap();
    p.finish_partial(&scope, &versions).unwrap();
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
    db.blocking_call(|c| { let states: (String,String,String,i64) = c.query_row("SELECT e.state,a.state,r.status,(SELECT COUNT(*) FROM runtime_requests WHERE request_id='request-1') FROM runtime_executions e JOIN runtime_attempts a ON a.execution_id=e.execution_id JOIN analysis_runs r ON r.paper_id=e.paper_id", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap(); assert_eq!(states,("partial".into(),"partial".into(),"partial".into(),1)); Ok(()) }).unwrap();
}
#[test]
fn cancel_stale_fence_and_missing_checkpoint_cannot_promote_partial_results() {
    for mutation in [
        "UPDATE runtime_executions SET cancel_requested=1",
        "UPDATE runtime_executions SET generation=4",
        "UPDATE runtime_server_state SET quiescing=1",
        "UPDATE runtime_server_state SET owner_id='new-owner'",
        "UPDATE runtime_attempts SET worker_identity_json=json_set(worker_identity_json,'$.pid',0)",
        "UPDATE runtime_attempts SET worker_identity_json=json_set(worker_identity_json,'$.instance_id','other')",
        "UPDATE analysis_runs SET pid=0",
        "UPDATE runtime_paper_epochs SET source_sha256=zeroblob(32)",
        "INSERT INTO runtime_tombstones(paper_id,paper_epoch,deleted_at_ms) VALUES(1,2,10)",
    ] {
        let (dir, db, p, scope) = fixture();
        let old = old_result(&dir, &db, "analysis/recipe");
        let versions = checkpoints(&p, &scope);
        assert!(matches!(
            p.finish_partial(&scope, &versions[..4]),
            Err(SasooError::Incomplete(_))
        ));
        db.blocking_call(move |c| {
            c.execute_batch(mutation).unwrap();
            Ok(())
        })
        .unwrap();
        assert!(
            matches!(
                p.finish_partial(&scope, &versions),
                Err(SasooError::FenceLost(_))
            ),
            "{mutation}"
        );
        assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
        assert_eq!(latest(&db, "analysis/screening"), None);
    }
}
#[test]
fn synthesis_transport_error_is_history_and_previous_synthesis_survives_partial_completion() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/synthesis");
    let mut versions = checkpoints(&p, &scope);
    let row = br#"{"phase":"synthesis","result":"{\"error\":\"provider transport\"}","model_used":"system","tokens_in":null,"tokens_out":null,"cost_usd":null,"interaction_id":null}"#;
    let error = p
        .stage_artifact(&scope, "analysis/synthesis", row, provenance(), &Valid)
        .unwrap();
    let version = p.publish_synthesis_transport_error(&error, &Valid).unwrap();
    assert_eq!(p.read_version(version).unwrap(), row);
    assert_eq!(
        p.publish_synthesis_transport_error(&error, &Valid).unwrap(),
        version
    );
    assert!(p.publish_checkpoint(&error, &Valid).is_err());
    versions.push(version);
    p.finish_partial(&scope, &versions).unwrap();
    assert_eq!(latest(&db, "analysis/synthesis"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/recipe"), None);
}
#[test]
fn storage_failure_retry_and_tampering_do_not_trigger_publication() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let staged = p
        .stage_artifact(
            &scope,
            "analysis/recipe",
            br#"{"result":"new"}"#,
            provenance(),
            &Valid,
        )
        .unwrap();
    db.blocking_call(|c| { c.execute_batch("CREATE TRIGGER reject_result BEFORE INSERT ON runtime_artifact_versions BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap(); Ok(()) }).unwrap();
    assert!(p.publish_checkpoint(&staged, &Valid).is_err());
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    db.blocking_call(|c| {
        c.execute_batch("DROP TRIGGER reject_result").unwrap();
        Ok(())
    })
    .unwrap();
    let version = p.publish_checkpoint(&staged, &Valid).unwrap();
    assert_eq!(p.publish_checkpoint(&staged, &Valid).unwrap(), version);
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    std::fs::write(
        dir.path()
            .join(format!("artifacts/results/{}.json", version.0)),
        b"tampered",
    )
    .unwrap();
    assert!(matches!(
        p.read_version(version),
        Err(SasooError::Incomplete(_))
    ));
}
#[test]
fn database_busy_preserves_previous_and_allows_storage_only_retry() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let staged = p
        .stage_artifact(
            &scope,
            "analysis/recipe",
            br#"{"result":"new"}"#,
            provenance(),
            &Valid,
        )
        .unwrap();
    let locker = rusqlite::Connection::open(dir.path().join("sasoo.db")).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(matches!(
        p.publish_checkpoint(&staged, &Valid),
        Err(SasooError::StorageBusy(_))
    ));
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    locker.execute_batch("ROLLBACK").unwrap();
    p.publish_checkpoint(&staged, &Valid).unwrap();
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
}

#[test]
fn read_only_reader_rejects_changed_artifact_bytes() {
    use sasoo_backend::runtime::publish::AnalysisReader;
    let (dir, _db, p, scope) = fixture();
    let version = checkpoint(&p, &scope, "analysis/recipe");
    let root = dir.path().to_path_buf();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let reader = AnalysisReader::open(
        open_db(&paths, DbAccess::ReadOnly).unwrap(),
        root.join("artifacts"),
    )
    .unwrap();
    assert_eq!(
        reader.read_version(version).unwrap(),
        br#"{"result":"new"}"#
    );
    std::fs::write(
        root.join(format!("artifacts/results/{}.json", version.0)),
        b"tampered",
    )
    .unwrap();
    assert!(matches!(
        reader.read_version(version),
        Err(SasooError::Incomplete(_))
    ));
}

#[test]
fn invalid_result_and_modified_staging_are_rejected() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    assert!(matches!(
        p.stage_artifact(&scope, "analysis/recipe", br#"{}"#, provenance(), &Valid),
        Err(SasooError::Incomplete(_))
    ));
    let staged = p
        .stage_artifact(
            &scope,
            "analysis/recipe",
            br#"{"result":"new"}"#,
            provenance(),
            &Valid,
        )
        .unwrap();
    let path = std::fs::read_dir(dir.path().join("artifacts/staging"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(path, br#"{"result":"tampered"}"#).unwrap();
    assert!(matches!(
        p.publish_checkpoint(&staged, &Valid),
        Err(SasooError::Incomplete(_))
    ));
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
}

struct StageValidator(
    sasoo_backend::analysis::graph::AnalysisPhase,
    Option<String>,
);
impl ArtifactValidator for StageValidator {
    fn validate(&self, row: &Json) -> StageVerdict {
        use sasoo_backend::analysis::{
            completion::validate_stage,
            graph::{InputCoverage, StageOutput},
        };
        validate_stage(
            self.0,
            &StageOutput {
                payload: row.clone(),
                request_ids: vec![],
                coverage: InputCoverage::Full,
                artifact_refs: vec![],
                skip_reason: self.1.clone(),
            },
        )
    }
}

const CORE_SOURCE: &[u8] = b"synthetic source";
const CORE_TEXT: &[u8] = b"synthetic text";
fn core_provenance() -> ArtifactProvenance {
    use sha2::{Digest, Sha256};
    ArtifactProvenance {
        source_sha256: Sha256::digest(CORE_SOURCE).into(),
        config_sha256: core_config().sha256(),
        text_sha256: Sha256::digest(CORE_TEXT).into(),
        input_sha256: [9; 32],
    }
}
fn core_config() -> sasoo_backend::analysis::config::ConfigSnapshot {
    use sha2::{Digest, Sha256};
    let base = synthetic::config();
    let mut config = base.snapshot().clone();
    config.pdf_identity.source_sha256 = Sha256::digest(CORE_SOURCE).into();
    config.limits.insert("synthetic_pdf_input".into(), 1);
    sasoo_backend::analysis::config::resolve_config(&config).unwrap()
}

fn core_checkpoint(
    p: &AnalysisPublisher,
    s: &CommitScope,
    phase: sasoo_backend::analysis::graph::AnalysisPhase,
    value: Json,
    skip: Option<&str>,
) -> sasoo_backend::types::VersionId {
    core_checkpoint_with_hash(p, s, phase, value, skip, [9; 32])
}
fn core_checkpoint_with_hash(
    p: &AnalysisPublisher,
    s: &CommitScope,
    phase: sasoo_backend::analysis::graph::AnalysisPhase,
    value: Json,
    skip: Option<&str>,
    input_sha256: [u8; 32],
) -> sasoo_backend::types::VersionId {
    use sasoo_backend::analysis::graph::AnalysisPhase::*;
    let name = match phase {
        Screening => "screening",
        Citation => "citation",
        Visual => "visual",
        Recipe => "recipe",
        DeepDive => "deep_dive",
        ReviewMap => "review_map",
        Synthesis => "synthesis",
        _ => panic!("unexpected phase"),
    };
    let validator = StageValidator(phase, skip.map(str::to_owned));
    let row = serde_json::json!({"phase":name,"result":value.to_string(),"model_used":if skip.is_some() { "system" } else { "model" }});
    let mut provenance = core_provenance();
    provenance.input_sha256 = input_sha256;
    let staged = p
        .stage_artifact(
            s,
            &format!("analysis/{name}"),
            &serde_json::to_vec(&row).unwrap(),
            provenance,
            &validator,
        )
        .unwrap();
    p.publish_checkpoint(&staged, &validator).unwrap()
}

fn complete_core(
    dir: &TempDir,
    db: &Db,
    p: &AnalysisPublisher,
    scope: &CommitScope,
    review: bool,
) -> Vec<sasoo_backend::types::VersionId> {
    gated_core(dir, db, p, scope, review, false)
}

fn gated_core(
    dir: &TempDir,
    db: &Db,
    p: &AnalysisPublisher,
    scope: &CommitScope,
    review: bool,
    low_relevance: bool,
) -> Vec<sasoo_backend::types::VersionId> {
    use sasoo_backend::analysis::graph::AnalysisPhase::*;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    let config = core_config();
    let source_hash: [u8; 32] = Sha256::digest(CORE_SOURCE).into();
    use sasoo_backend::pdf::{CoordinateSpace, DocumentArtifact, EngineIdentity, Page};
    let pdf = &config.snapshot().pdf_identity;
    let document = DocumentArtifact {
        source_sha256: source_hash,
        engine: EngineIdentity {
            name: pdf.engine.clone(),
            version: "1".into(),
            revision: Some(pdf.engine_revision.clone()),
            resource_manifest_sha256: None,
        },
        extraction_options_sha256: Some(pdf.options_hash),
        pages: vec![Page {
            page_index0: 0,
            page_number1: 1,
            media_box: [0., 0., 100., 100.],
            crop_box: [0., 0., 100., 100.],
            rotation_deg: 0,
            user_unit: 1.,
            source_space: CoordinateSpace::PdfUserSpace,
            engine_to_pdf_user_space: None,
        }],
        blocks: vec![],
        assets: vec![],
        warnings: vec![],
    };
    let document_bytes = serde_json::to_vec(&document).unwrap();
    let visual_snapshot =
        json!({"contract":{"visual_state":"ready"},"figures":[{"figure_num":"1"}],"tables":[]});
    let mut visual_file = visual_snapshot.clone();
    visual_file["origin"] = json!("synthetic_manual_fixture");
    visual_file["source_sha256"] = json!(format!("{:x}", Sha256::digest(CORE_SOURCE)));
    visual_file["document_sha256"] = json!(format!("{:x}", Sha256::digest(&document_bytes)));
    let snapshot = serde_json::to_vec(&visual_file).unwrap();
    let snapshot_dir = dir
        .path()
        .join("synthetic")
        .join(scope.execution_id.0.to_string());
    std::fs::create_dir_all(&snapshot_dir).unwrap();
    std::fs::write(snapshot_dir.join("visual.json"), &snapshot).unwrap();
    std::fs::write(snapshot_dir.join("document.json"), &document_bytes).unwrap();
    std::fs::write(snapshot_dir.join("source.pdf"), CORE_SOURCE).unwrap();
    std::fs::write(snapshot_dir.join("full_text.txt"), CORE_TEXT).unwrap();
    let snapshot_digest: [u8; 32] = Sha256::digest(&snapshot).into();
    let snapshot_hash = format!("{:x}", Sha256::digest(&snapshot));
    let config_hash = config.sha256();
    let config_bytes = config.canonical_bytes().to_vec();
    db.blocking_call(move |c| {
        c.execute(
            "UPDATE runtime_requests SET state='settled' WHERE request_id='request-1'",
            [],
        )
        .unwrap();
        c.execute(
            "UPDATE runtime_executions SET source_sha256=?1,config_hash=?2,config_bytes=?3",
            rusqlite::params![source_hash.as_slice(), config_hash.as_slice(), config_bytes],
        )
        .unwrap();
        c.execute(
            "UPDATE runtime_paper_epochs SET source_sha256=?1",
            [source_hash.as_slice()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let screening = json!({"domain":"optics", "summary":"synthetic", "relevance_score":if low_relevance {0.1} else {0.9},"key_topics":[],"is_experimental":!review,"methodology_type":if review {"review"} else {"experimental"},"paper_type":if review {"review"} else {"article"},"recipe_applicable":!review,"deep_dive_applicable":true,"confidence":1.0});
    let visual = json!({"quality_summary":"synthetic figure", "key_findings_from_visuals":[],"visual_state":"ready", "visual_snapshot_origin":"synthetic_fixture", "visual_snapshot_sha256":snapshot_hash, "visual_source_sha256":format!("{:x}", Sha256::digest(CORE_SOURCE))});
    let doc = sasoo_backend::analysis::document_context::build_document_context_from_text(
        std::str::from_utf8(CORE_TEXT).unwrap(),
        None,
        "synthetic-text",
    );
    let mut prior = Vec::<Json>::new();
    let mut versions = Vec::new();
    let mut add = |phase, name: &str, value: Json, skip: Option<&str>| {
        let visual_input = if phase == Visual {
            visual_snapshot.clone()
        } else {
            Json::Null
        };
        let input = json!({"phase":name,"doc":doc,"config_sha256":config.sha256(),"prior":prior,"visual":visual_input,"visual_fixture_sha256":Some(snapshot_digest),"single_attempt":false});
        let input_hash: [u8; 32] = Sha256::digest(serde_json::to_vec(&input).unwrap()).into();
        let version = core_checkpoint_with_hash(p, scope, phase, value.clone(), skip, input_hash);
        let payload = json!({"phase":name,"result":value.to_string(),"model_used":if skip.is_some(){"system"}else{"model"}});
        prior.push(json!({"phase":name,"version_id":version,"payload":payload,"remote_id":Json::Null,"in_chain":matches!(phase,Visual|Recipe|DeepDive)}));
        versions.push(version);
    };
    add(Screening, "screening", screening, None);
    add(
        Citation,
        "citation",
        json!({"total_references":0,"top_cited":[],"citation_distribution":{},"interpretation_status":"local_only"}),
        None,
    );
    add(Visual, "visual", visual, None);
    if low_relevance {
        for (phase, name) in [(Recipe, "recipe"), (DeepDive, "deep_dive")] {
            add(
                phase,
                name,
                json!({"skipped":true,"reason":"low_relevance_screening"}),
                Some("low_relevance_screening"),
            );
        }
    } else if review {
        add(
            Recipe,
            "recipe",
            json!({"skipped":true,"reason":"not_applicable_recipe"}),
            Some("not_applicable_recipe"),
        );
        add(
            DeepDive,
            "deep_dive",
            json!({"skipped":true,"reason":"review_paper"}),
            Some("review_paper"),
        );
        add(
            ReviewMap,
            "review_map",
            json!({"field_overview":"review", "parts":[],"future_directions":[],"reading_paths":[],"part_count":0}),
            None,
        );
    } else {
        add(
            Recipe,
            "recipe",
            json!({"title":"test","objective":"test","parameters":[],"steps":[]}),
            None,
        );
        add(
            DeepDive,
            "deep_dive",
            json!({"problem_definition":"problem","solution":"solution","method_summary":"method","key_results":"result","strengths":[],"weaknesses":[],"comparison_scope":"in_paper_only","novelty_assessment":"test","comparison_to_prior_work":"test","suggested_improvements":[],"follow_up_questions":[],"practical_applications":[],"section_answers":[],"transfer_checks":[]}),
            None,
        );
        add(
            Synthesis,
            "synthesis",
            json!({"problem_sentence":"problem", "method_sentence":"method", "key_metrics":[],"equations":[],"result_figures":[],"key_parameters":[],"equation_count":0}),
            None,
        );
    }
    versions
}

#[test]
fn completed_analysis_core_atomically_promotes_valid_article_and_review_only() {
    for review in [false, true] {
        let (dir, db, p, scope) = fixture();
        let old_visualization = old_result(&dir, &db, "analysis/visualization");
        let old_recipe = old_result(&dir, &db, "analysis/recipe");
        let versions = complete_core(&dir, &db, &p, &scope, review);
        assert_eq!(
            latest(&db, "analysis/recipe"),
            Some(old_recipe.0.to_string())
        );
        p.finish_completed(&scope, &versions).unwrap();
        assert_eq!(
            latest(&db, "analysis/recipe"),
            Some(versions[3].0.to_string())
        );
        assert_eq!(
            latest(&db, "analysis/visualization"),
            Some(old_visualization.0.to_string())
        );
        let (status, analyzed_at): (String, Option<String>) = db
            .blocking_call(|c| {
                Ok(c
                    .query_row(
                        "SELECT status, analyzed_at FROM papers WHERE id=1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(status, if review { "completed" } else { "error" });
        assert!(analyzed_at.as_deref().is_some_and(|v| !v.trim().is_empty()));
        let expected = if review {
            "analysis/review_map"
        } else {
            "analysis/synthesis"
        };
        assert_eq!(latest(&db, expected), Some(versions[5].0.to_string()));
        let manifest_id: String = db.blocking_call(|c| Ok(c.query_row("SELECT version_id FROM runtime_artifact_versions WHERE resource_key='analysis/core_completion'",[],|r|r.get(0)).unwrap())).unwrap();
        let manifest: Json = serde_json::from_slice(
            &p.read_version(sasoo_backend::types::VersionId(
                Uuid::parse_str(&manifest_id).unwrap(),
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["completion_scope"], "analysis_core");
        assert_eq!(
            manifest["scope"]["execution_id"],
            scope.execution_id.0.to_string()
        );
        assert_eq!(
            manifest["versions"].as_array().unwrap().len(),
            versions.len()
        );
        db.blocking_call(move |c| {
            let (e,a,r,manifest,requests):(String,String,String,i64,i64) = c.query_row("SELECT e.state,a.state,r.status,(SELECT COUNT(*) FROM runtime_artifact_versions WHERE resource_key='analysis/core_completion' AND json_extract(metadata_json,'$.completion_scope')='analysis_core'),(SELECT COUNT(*) FROM runtime_requests WHERE request_id='request-1') FROM runtime_executions e JOIN runtime_attempts a ON a.execution_id=e.execution_id JOIN analysis_runs r ON r.paper_id=e.paper_id",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
            assert_eq!((e.as_str(),a.as_str(),r.as_str(),manifest,requests),("completed","completed","completed",1,1)); Ok(())
        }).unwrap();
    }
}

#[test]
fn completed_core_rejects_fence_unresolved_and_transaction_failure_without_losing_latest() {
    for mutation in [
        "UPDATE runtime_executions SET cancel_requested=1",
        "UPDATE runtime_executions SET generation=4",
        "UPDATE runtime_attempts SET worker_identity_json=json_set(worker_identity_json,'$.instance_id','other')",
        "UPDATE runtime_requests SET state='outcome_unknown'",
        "UPDATE runtime_requests SET state='dispatched'",
        "CREATE TRIGGER reject_finish BEFORE UPDATE ON analysis_runs BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    ] {
        let (dir, db, p, scope) = fixture();
        let old = old_result(&dir, &db, "analysis/recipe");
        let versions = complete_core(&dir, &db, &p, &scope, false);
        db.blocking_call(move |c| {
            c.execute_batch(mutation).unwrap();
            Ok(())
        })
        .unwrap();
        assert!(p.finish_completed(&scope, &versions).is_err(), "{mutation}");
        assert_eq!(
            latest(&db, "analysis/recipe"),
            Some(old.0.to_string()),
            "{mutation}"
        );
        assert_eq!(latest(&db, "analysis/screening"), None, "{mutation}");
        assert_eq!(p.read_version(old).unwrap(), br#"{"result":"previous"}"#);
        db.blocking_call(|c| {assert_eq!(c.query_row("SELECT COUNT(*) FROM runtime_requests WHERE request_id='request-1'",[],|r|r.get::<_,i64>(0)).unwrap(),1); assert_eq!(c.query_row("SELECT COUNT(*) FROM runtime_artifact_versions WHERE resource_key='analysis/core_completion'",[],|r|r.get::<_,i64>(0)).unwrap(),0); Ok(())}).unwrap();
    }
}

#[test]
fn completed_core_rejects_modified_snapshot_and_newer_partial_checkpoint() {
    use sasoo_backend::analysis::graph::AnalysisPhase::Visual;
    use serde_json::json;
    for altered_snapshot in [false, true] {
        let (dir, db, p, scope) = fixture();
        let old = old_result(&dir, &db, "analysis/recipe");
        let versions = complete_core(&dir, &db, &p, &scope, false);
        if altered_snapshot {
            std::fs::write(
                dir.path()
                    .join("synthetic")
                    .join(scope.execution_id.0.to_string())
                    .join("visual.json"),
                b"changed",
            )
            .unwrap();
        } else {
            core_checkpoint(
                &p,
                &scope,
                Visual,
                json!({"quality_summary":"later","key_findings_from_visuals":[],"visual_state":"pending"}),
                None,
            );
        }
        assert!(p.finish_completed(&scope, &versions).is_err());
        assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
        assert_eq!(latest(&db, "analysis/screening"), None);
    }
}

#[test]
fn completed_core_database_busy_keeps_previous_latest() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let versions = complete_core(&dir, &db, &p, &scope, false);
    let locker = rusqlite::Connection::open(dir.path().join("sasoo.db")).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(matches!(
        p.finish_completed(&scope, &versions),
        Err(SasooError::StorageBusy(_))
    ));
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    locker.execute_batch("ROLLBACK").unwrap();
    p.finish_completed(&scope, &versions).unwrap();
}

#[test]
fn completed_core_rejects_partial_visual_and_unjustified_skip() {
    use sasoo_backend::analysis::graph::AnalysisPhase::{Recipe, Visual};
    use serde_json::json;
    for partial_visual in [false, true] {
        let (dir, db, p, scope) = fixture();
        let old = old_result(&dir, &db, "analysis/recipe");
        let mut versions = complete_core(&dir, &db, &p, &scope, false);
        if partial_visual {
            versions[2] = core_checkpoint(
                &p,
                &scope,
                Visual,
                json!({"quality_summary":"partial","key_findings_from_visuals":[],"visual_state":"pending"}),
                None,
            );
        } else {
            versions[3] = core_checkpoint(
                &p,
                &scope,
                Recipe,
                json!({"skipped":true,"reason":"not_applicable_recipe"}),
                Some("not_applicable_recipe"),
            );
        }
        assert!(p.finish_completed(&scope, &versions).is_err());
        assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
        assert_eq!(latest(&db, "analysis/screening"), None);
    }
}

#[test]
fn completed_core_rejects_modified_source_and_text() {
    for name in ["source.pdf", "full_text.txt"] {
        let (dir, db, p, scope) = fixture();
        let old = old_result(&dir, &db, "analysis/recipe");
        let versions = complete_core(&dir, &db, &p, &scope, false);
        std::fs::write(
            dir.path()
                .join("synthetic")
                .join(scope.execution_id.0.to_string())
                .join(name),
            b"changed",
        )
        .unwrap();
        assert!(p.finish_completed(&scope, &versions).is_err(), "{name}");
        assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
        assert_eq!(latest(&db, "analysis/screening"), None);
    }
}

#[test]
fn completed_core_rejects_forged_input_identity() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let versions = complete_core(&dir, &db, &p, &scope, false);
    let target = versions[3].0.to_string();
    db.blocking_call(move |c| {
        c.execute("UPDATE runtime_artifact_versions SET metadata_json=json_set(metadata_json,'$.input_sha256',?1) WHERE version_id=?2",rusqlite::params!["00".repeat(32),target]).unwrap();
        Ok(())
    }).unwrap();
    assert!(p.finish_completed(&scope, &versions).is_err());
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
}

#[test]
fn completed_core_rejects_changed_prior_even_with_matching_file_hash() {
    use sha2::{Digest, Sha256};
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let versions = complete_core(&dir, &db, &p, &scope, false);
    let path = dir
        .path()
        .join("artifacts/results")
        .join(format!("{}.json", versions[0].0));
    let mut row: Json = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut result: Json = serde_json::from_str(row["result"].as_str().unwrap()).unwrap();
    result["summary"] = Json::String("changed but schema valid".into());
    row["result"] = Json::String(result.to_string());
    let bytes = serde_json::to_vec(&row).unwrap();
    std::fs::write(path, &bytes).unwrap();
    let digest = format!("{:x}", Sha256::digest(bytes));
    let version = versions[0].0.to_string();
    db.blocking_call(move |c| {
        c.execute(
            "UPDATE runtime_artifact_versions SET artifact_sha256=?1 WHERE version_id=?2",
            rusqlite::params![digest, version],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(p.finish_completed(&scope, &versions).is_err());
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
}

#[test]
fn completed_core_rechecks_metadata_and_file_stamps_after_waiting_for_db_lock() {
    use std::time::{Duration, Instant};
    for mutation in ["input_hash", "checkpoint", "source"] {
        let (dir, db, p, scope) = fixture();
        let old = old_result(&dir, &db, "analysis/recipe");
        let versions = complete_core(&dir, &db, &p, &scope, false);
        let results = dir.path().join("artifacts/results");
        let before = std::fs::read_dir(&results).unwrap().count();
        let locker = rusqlite::Connection::open(dir.path().join("sasoo.db")).unwrap();
        locker.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::scope(|threads| {
            let worker = threads.spawn(|| p.finish_completed(&scope, &versions));
            let deadline = Instant::now() + Duration::from_secs(3);
            while std::fs::read_dir(&results).unwrap().count() == before {
                assert!(
                    Instant::now() < deadline,
                    "completion manifest not observed for {mutation}"
                );
                std::thread::yield_now();
            }
            match mutation {
                "input_hash" => {
                    locker.execute("UPDATE runtime_artifact_versions SET metadata_json=json_set(metadata_json,'$.input_sha256',?1) WHERE version_id=?2",rusqlite::params!["00".repeat(32),versions[3].0.to_string()]).unwrap();
                }
                "checkpoint" => {
                    std::fs::write(results.join(format!("{}.json", versions[0].0)), b"modified")
                        .unwrap()
                }
                "source" => std::fs::write(
                    dir.path()
                        .join("synthetic")
                        .join(scope.execution_id.0.to_string())
                        .join("source.pdf"),
                    b"modified",
                )
                .unwrap(),
                _ => unreachable!(),
            }
            locker.execute_batch("COMMIT").unwrap();
            assert!(worker.join().unwrap().is_err(), "{mutation}");
        });
        assert_eq!(
            latest(&db, "analysis/recipe"),
            Some(old.0.to_string()),
            "{mutation}"
        );
        assert_eq!(latest(&db, "analysis/screening"), None, "{mutation}");
        db.blocking_call(|c| {
            let (requests,manifests):(i64,i64)=c.query_row("SELECT (SELECT COUNT(*) FROM runtime_requests WHERE request_id='request-1' AND state='settled'),(SELECT COUNT(*) FROM runtime_artifact_versions WHERE resource_key='analysis/core_completion')",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
            assert_eq!((requests,manifests),(1,0));
            Ok(())
        }).unwrap();
    }
}

#[test]
fn completion_respects_verified_screening_and_review_skips() {
    for (review, low_relevance) in [(false, false), (true, false), (false, true)] {
        let (dir, db, publisher, scope) = fixture();
        let versions = gated_core(&dir, &db, &publisher, &scope, review, low_relevance);
        publisher.finish_completed(&scope, &versions).unwrap();
        let status = if review || low_relevance {
            "completed"
        } else {
            "error"
        };
        let root = dir.path().to_path_buf();
        let paths = RuntimePaths {
            app_data_root: root.clone(),
            db_path: root.join("sasoo.db"),
            config_path: root.join("config.json"),
            default_library_root: root.clone(),
            library_root: root.clone(),
            library_search_roots: vec![root.clone()],
            owner_lock_path: root.join("owner.lock"),
        };
        let reader = sasoo_backend::runtime::publish::AnalysisReader::open(
            open_db(&paths, DbAccess::ReadOnly).unwrap(),
            root.join("artifacts"),
        )
        .unwrap();
        let api = sasoo_backend::http::analysis::AnalysisService::new(
            db.clone(),
            reader,
            std::sync::Arc::new(|_| panic!("No analysis expected")),
        )
        .unwrap();
        let current = api.status(PaperId(1)).unwrap();
        assert_eq!(current["overall_status"], status);
        assert_eq!(
            current["completion_checks"][6]["status"],
            if review || low_relevance {
                "skipped"
            } else {
                "missing"
            }
        );
        assert_eq!(
            current["progress_pct"],
            if review || low_relevance { 100.0 } else { 87.5 }
        );
    }
}

#[test]
fn changed_paper_authors_reject_an_old_citation_checkpoint() {
    let (dir, db, publisher, scope) = fixture();
    let versions = complete_core(&dir, &db, &publisher, &scope, false);
    db.blocking_call(|conn| {
        conn.execute("UPDATE papers SET authors='New Author' WHERE id=1", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(
        matches!(publisher.finish_completed(&scope, &versions),Err(SasooError::Incomplete(reason)) if reason.contains("input identity"))
    );
    assert_eq!(latest(&db, "analysis/citation"), None);
}
