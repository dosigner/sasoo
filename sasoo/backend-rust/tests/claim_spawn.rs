use sasoo_backend::{
    runtime::supervisor::{QueuePolicy, SpawnError, claim_next, spawn_claim},
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use std::path::Path;
use tempfile::TempDir;
use uuid::Uuid;

fn fixture() -> (TempDir, Db) {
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
    let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let id = Uuid::new_v4().to_string();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'fixture','paper-1','analyzing')", []).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(1,'queued',7,0)", []).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![vec![7u8;32],id]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?2,0,'queued',1)", rusqlite::params![id,vec![7u8;32],b"fixture".as_slice()]).unwrap();
        Ok(())
    }).unwrap();
    (dir, db)
}
fn policy() -> QueuePolicy {
    QueuePolicy {
        max_active: 1,
        max_attempts: 3,
        backoff_ms: 100,
        lease_ms: 500,
        boot_id: "fixture-boot".into(),
    }
}
fn state(db: &Db) -> (String, String, Option<String>) {
    db.blocking_call(|c| Ok(c.query_row("SELECT a.state,e.state,a.worker_identity_json FROM runtime_attempts a JOIN runtime_executions e ON e.execution_id=a.execution_id ORDER BY a.started_at_ms DESC LIMIT 1", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap())).unwrap()
}
fn executable() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_sasoo-backend"))
}

#[tokio::test]
async fn failed_spawn_is_safe_to_requeue() {
    let (dir, db) = fixture();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    let err = spawn_claim(&db, &lease, &dir.path().join("missing-worker")).await;
    assert!(matches!(err, Err(SpawnError::NotSpawned(_))));
    let (attempt, execution, identity) = state(&db);
    assert_eq!(
        (attempt.as_str(), execution.as_str()),
        ("spawn_failed", "queued")
    );
    assert!(identity.is_none());
    assert!(claim_next(&db, 1100, &policy()).await.unwrap().is_none());
    assert!(claim_next(&db, 1101, &policy()).await.unwrap().is_some());
}

#[tokio::test]
async fn spawned_process_with_failed_identity_record_never_requeues() {
    let (_dir, db) = fixture();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    db.blocking_call(|c| { c.execute_batch("CREATE TRIGGER reject_worker_identity BEFORE UPDATE OF worker_identity_json ON runtime_attempts WHEN NEW.worker_identity_json IS NOT NULL BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").unwrap(); Ok(()) }).unwrap();
    let err = spawn_claim(&db, &lease, executable()).await;
    assert!(matches!(err, Err(SpawnError::Spawned(_))));
    let (attempt, execution, identity) = state(&db);
    assert_eq!(
        (attempt.as_str(), execution.as_str()),
        ("spawning", "claimed")
    );
    assert!(identity.is_none());
    assert!(claim_next(&db, 10_000, &policy()).await.unwrap().is_none());
    assert!(spawn_claim(&db, &lease, executable()).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_lease_spawns_only_one_real_child_and_records_identity() {
    let (_dir, db) = fixture();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    let peer = db.owner_peer().unwrap();
    let (a, b) = tokio::join!(
        spawn_claim(&db, &lease, executable()),
        spawn_claim(&peer, &lease, executable())
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let mut child = match (a, b) {
        (Ok(child), Err(_)) | (Err(_), Ok(child)) => child,
        _ => unreachable!(),
    };
    let (attempt, execution, identity) = state(&db);
    assert_eq!(
        (attempt.as_str(), execution.as_str()),
        ("running", "running")
    );
    let identity: serde_json::Value = serde_json::from_str(identity.as_deref().unwrap()).unwrap();
    assert_eq!(identity["pid"].as_u64(), Some(u64::from(child.id())));
    assert!(identity["owner_id"].as_str().is_some());
    assert!(identity["instance_id"].as_str().is_some());
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[tokio::test]
async fn modified_identity_never_starts_a_child() {
    let (_dir, db) = fixture();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    let mut modified = lease.clone();
    modified.claim_nonce = Uuid::new_v4();
    assert!(matches!(
        spawn_claim(&db, &modified, executable()).await,
        Err(SpawnError::NotSpawned(_))
    ));
    modified = lease.clone();
    modified.scope.generation.0 += 1;
    assert!(matches!(
        spawn_claim(&db, &modified, executable()).await,
        Err(SpawnError::NotSpawned(_))
    ));
    assert_eq!(state(&db).0, "claimed");
    let mut child = spawn_claim(&db, &lease, executable()).await.unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
}

#[tokio::test]
async fn worker_rejects_forged_pipe_identity_before_registration() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    for field in [
        "execution",
        "attempt",
        "generation",
        "nonce",
        "pid",
        "instance",
        "owner",
    ] {
        let (dir, db) = fixture();
        let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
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
        let mut child = Command::new(executable())
            .arg("--analysis-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let instance = Uuid::new_v4();
        let identity =
            serde_json::json!({"owner_id":owner, "pid":child.id(), "instance_id":instance});
        let stored = identity.to_string();
        db.blocking_call(move |c| {
            c.execute("UPDATE runtime_attempts SET state='spawned',worker_identity_json=?1 WHERE state='claimed'", [stored]).unwrap();
            Ok(())
        }).unwrap();
        let mut request = serde_json::json!({
            "root": dir.path(), "scope": lease.scope, "claim_nonce": lease.claim_nonce,
            "boot_id": lease.boot_id, "identity": identity,
        });
        match field {
            "execution" => request["scope"]["execution_id"] = Uuid::new_v4().to_string().into(),
            "attempt" => request["scope"]["attempt_id"] = Uuid::new_v4().to_string().into(),
            "generation" => request["scope"]["generation"] = 999.into(),
            "nonce" => request["claim_nonce"] = Uuid::new_v4().to_string().into(),
            "pid" => request["identity"]["pid"] = u64::from(child.id() + 1).into(),
            "instance" => request["identity"]["instance_id"] = Uuid::new_v4().to_string().into(),
            "owner" => request["identity"]["owner_id"] = Uuid::new_v4().to_string().into(),
            _ => unreachable!(),
        }
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{request}").unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success(), "accepted forged {field}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&lease.claim_nonce.to_string()));
        assert_eq!(state(&db).0, "spawned", "registered forged {field}");
    }
}

#[tokio::test]
async fn owner_pipe_eof_stops_child_and_keeps_attempt_unresolved() {
    let (_dir, db) = fixture();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    let mut child = spawn_claim(&db, &lease, executable()).await.unwrap();
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    assert_eq!(state(&db).0, "recovery_pending");
    assert!(claim_next(&db, 10_000, &policy()).await.unwrap().is_none());
    assert!(spawn_claim(&db, &lease, executable()).await.is_err());
}

#[tokio::test]
async fn synthetic_replay_requires_current_identity_and_exact_source_and_config() {
    use sasoo_backend::{
        analysis::config::{ConfigInput, FrozenAgent, PdfIdentity, resolve_config},
        pdf::{CoordinateSpace, DocumentArtifact, EngineIdentity, Page},
        runtime::replay_input::load_replay_input,
        types::{KeyEpoch, ProviderId, SecretRef},
    };
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    let (dir, db) = fixture();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    let source = b"synthetic paper source";
    let hash: [u8; 32] = Sha256::digest(source).into();
    let config = resolve_config(&ConfigInput {
        schema_version: 1,
        provider_roles: BTreeMap::from([("screening".into(), ProviderId::OpenAi)]),
        models: BTreeMap::from([("screening".into(), "synthetic-model".into())]),
        efforts: BTreeMap::from([("screening".into(), None)]),
        prompt_schema_hashes: BTreeMap::from([("prompt".into(), [1; 32])]),
        raw_agent_hash: None,
        frozen_agent_catalog: vec![FrozenAgent {
            name: "fixture".into(),
            enabled: true,
            keywords: vec![],
            raw_md: "fixture".into(),
            sha256: Sha256::digest(b"fixture").into(),
        }],
        agent_selection_policy_version: "fixture".into(),
        profile: serde_json::json!({}),
        focus: serde_json::json!({}),
        pdf_identity: PdfIdentity {
            source_sha256: hash,
            engine: "fixture".into(),
            engine_revision: "fixture-v1".into(),
            options_hash: [8; 32],
        },
        limits: BTreeMap::from([("limit".into(), 1)]),
        cache_version: "fixture".into(),
        secret_refs: vec![SecretRef {
            provider: ProviderId::OpenAi,
            epoch: KeyEpoch(0),
        }],
    })
    .unwrap();
    let document = DocumentArtifact {
        source_sha256: hash,
        engine: EngineIdentity {
            name: "fixture".into(),
            version: "1".into(),
            revision: Some("fixture-v1".into()),
            resource_manifest_sha256: None,
        },
        extraction_options_sha256: Some([8; 32]),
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
        references: vec![],
    };
    let replay = dir
        .path()
        .join("synthetic")
        .join(lease.scope.execution_id.0.to_string());
    std::fs::create_dir_all(&replay).unwrap();
    std::fs::write(replay.join(".synthetic-replay"), b"synthetic-only\n").unwrap();
    std::fs::write(replay.join("source.pdf"), source).unwrap();
    std::fs::write(replay.join("full_text.txt"), b"Abstract\nSynthetic text").unwrap();
    std::fs::write(
        replay.join("document.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    let instance = Uuid::new_v4();
    let owner = db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap())
        })
        .unwrap();
    let identity =
        serde_json::json!({"owner_id":owner,"pid":std::process::id(),"instance_id":instance})
            .to_string();
    let cfg = config.canonical_bytes().to_vec();
    let cfg_hash = config.sha256();
    db.blocking_call(move |c| {
        c.execute("UPDATE runtime_paper_epochs SET source_sha256=?1", [hash.as_slice()]).unwrap();
        c.execute("UPDATE runtime_executions SET source_sha256=?1,config_bytes=?2,config_hash=?3,state='running'", rusqlite::params![hash.as_slice(),cfg,cfg_hash.as_slice()]).unwrap();
        c.execute("UPDATE runtime_attempts SET state='running',worker_identity_json=?1", [identity]).unwrap();
        c.execute("UPDATE analysis_runs SET pid=?1", [std::process::id()]).unwrap();
        Ok(())
    }).unwrap();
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
    let worker = open_db(&paths, DbAccess::Worker).unwrap();
    let input = load_replay_input(&worker, &root, &lease.scope, &owner, instance).unwrap();
    assert_eq!(input.full_text, "Abstract\nSynthetic text");
    assert_eq!(
        input.text_sha256,
        Sha256::digest(input.full_text.as_bytes()).as_slice()
    );
    assert!(!input.single_attempt);
    std::fs::write(replay.join("options.json"), b"{\"single_attempt\":true}").unwrap();
    assert!(load_replay_input(&worker, &root, &lease.scope, &owner, instance).is_err());
    let mut single_config = config.snapshot().clone();
    single_config.limits.insert("single_attempt".into(), 1);
    let single_config = resolve_config(&single_config).unwrap();
    let bytes = single_config.canonical_bytes().to_vec();
    let hash = single_config.sha256();
    db.blocking_call(move |c| {
        c.execute(
            "UPDATE runtime_executions SET config_bytes=?1,config_hash=?2",
            rusqlite::params![bytes, hash.as_slice()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(
        load_replay_input(&worker, &root, &lease.scope, &owner, instance)
            .unwrap()
            .single_attempt
    );
    std::fs::write(
        replay.join("options.json"),
        b"{\"single_attempt\":true,\"unknown\":1}",
    )
    .unwrap();
    assert!(load_replay_input(&worker, &root, &lease.scope, &owner, instance).is_err());
    std::fs::write(replay.join("options.json"), b"{\"single_attempt\":true}").unwrap();
    assert!(load_replay_input(&worker, &root, &lease.scope, &owner, Uuid::new_v4()).is_err());
    std::fs::write(replay.join("source.pdf"), b"different bytes").unwrap();
    assert!(load_replay_input(&worker, &root, &lease.scope, &owner, instance).is_err());
    std::fs::write(replay.join("source.pdf"), source).unwrap();
    db.blocking_call(|c| {
        c.execute("UPDATE runtime_executions SET config_hash=zeroblob(32)", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(load_replay_input(&worker, &root, &lease.scope, &owner, instance).is_err());
}

#[tokio::test]
async fn synthetic_transport_matches_request_hash_and_rejects_reuse() {
    use sasoo_backend::{
        providers::transport::{HttpRequest, Transport},
        runtime::replay_input::ReplayTransport,
    };
    use sha2::{Digest, Sha256};
    let (dir, db) = fixture();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    let replay = dir
        .path()
        .join("synthetic")
        .join(lease.scope.execution_id.0.to_string());
    std::fs::create_dir_all(&replay).unwrap();
    std::fs::write(replay.join(".synthetic-replay"), b"synthetic-only\n").unwrap();
    let key = Sha256::digest(b"request-body")
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    let entry = serde_json::json!({"request_sha256":key, "status":200, "body":"fixture-response"});
    std::fs::write(
        replay.join("responses.json"),
        serde_json::to_vec(&serde_json::json!([entry, entry])).unwrap(),
    )
    .unwrap();
    assert!(ReplayTransport::open(dir.path(), &lease.scope).is_err());
    std::fs::write(
        replay.join("responses.json"),
        serde_json::to_vec(&serde_json::json!([entry])).unwrap(),
    )
    .unwrap();
    let transport = ReplayTransport::open(dir.path(), &lease.scope).unwrap();
    assert!(transport.assert_exhausted().is_err());
    let request = |body: &'static [u8]| HttpRequest {
        method: "POST".into(),
        url: "fixture".into(),
        headers: vec![],
        body: body.to_vec(),
    };
    assert!(transport.send(request(b"wrong")).await.is_err());
    let response = transport.send(request(b"request-body")).await.unwrap();
    assert_eq!(response.body, b"fixture-response");
    assert!(transport.send(request(b"request-body")).await.is_err());
    assert!(transport.assert_exhausted().is_ok());
}

#[path = "support/synthetic_replay.rs"]
mod synthetic_replay;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synthetic_child_runs_pipeline_and_publishes_partial_results() {
    use sasoo_backend::runtime::supervisor::spawn_replay_claim;
    let (dir, db) = fixture();
    let config = synthetic_replay::config();
    let hash = config.snapshot().pdf_identity.source_sha256;
    let cfg = config.canonical_bytes().to_vec();
    let cfg_hash = config.sha256();
    db.blocking_call(move |c| {
        c.execute(
            "UPDATE runtime_paper_epochs SET source_sha256=?1",
            [hash.as_slice()],
        )
        .unwrap();
        c.execute(
            "UPDATE runtime_executions SET source_sha256=?1,config_bytes=?2,config_hash=?3",
            rusqlite::params![hash.as_slice(), cfg, cfg_hash.as_slice()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    synthetic_replay::prepare(dir.path(), lease.scope.clone(), config).await;
    let mut child = spawn_replay_claim(&db, &lease, executable()).await.unwrap();
    let liveness = child.stdin.take();
    let output = tokio::task::spawn_blocking(move || child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    drop(liveness);
    let state = state(&db);
    assert!(
        output.status.success(),
        "child failed, DB state {state:?}, stderr {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(state.1, "partial");
    let resources: Vec<String> = db.blocking_call(|c| {
        let mut q = c.prepare("SELECT resource_key FROM runtime_artifact_versions WHERE execution_id IS NOT NULL ORDER BY resource_key").unwrap();
        Ok(q.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect())
    }).unwrap();
    assert_eq!(
        resources,
        [
            "analysis/citation",
            "analysis/deep_dive",
            "analysis/recipe",
            "analysis/screening",
            "analysis/visual"
        ]
    );
    let latest_count: i64 = db
        .blocking_call(|c| {
            Ok(
                c.query_row("SELECT COUNT(*) FROM runtime_latest", [], |r| r.get(0))
                    .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(
        latest_count, 0,
        "partial results must not replace a successful result"
    );
}
