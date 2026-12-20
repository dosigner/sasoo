use super::*;
use crate::{
    http::{analysis::AnalysisService, library::LibraryReader},
    runtime::publish::AnalysisReader,
    storage::{
        db::open_db,
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
};
use serde_json::json;
use std::{fs, sync::Arc};
use tempfile::TempDir;

#[path = "library_fixture.rs"]
mod library_fixture;

fn fixture() -> (TempDir, Arc<LibraryReader>) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    library_fixture::seed(&root, true);
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    migrate_owned_db(&db, &create_backup(&db, &root.join("backup.db")).unwrap()).unwrap();
    let artifacts = root.join("analysis-artifacts");
    fs::create_dir_all(artifacts.join("results")).unwrap();
    let reader =
        AnalysisReader::open(open_db(&paths, DbAccess::ReadOnly).unwrap(), artifacts).unwrap();
    let runtime =
        AnalysisService::new(db, reader, Arc::new(|_| panic!("No analysis expected"))).unwrap();
    let reader = LibraryReader::with_runtime(&root, Arc::new(runtime)).unwrap();
    (dir, Arc::new(reader.with_upload()))
}

async fn call(reader: &Arc<LibraryReader>, method: &str, body: Value, expected: u16) -> Value {
    let req = Request::builder()
        .uri("/api/papers/1")
        .method(method)
        .body(Body::from(body.to_string()))
        .unwrap();
    #[cfg(not(feature = "pdf-xberg-native"))]
    let response = mutate_http(reader.clone(), "/api/papers/1", &mut { req })
        .await
        .unwrap();
    #[cfg(feature = "pdf-xberg-native")]
    let response = {
        use tower::ServiceExt;
        let state = crate::http::ApiState {
            api_token: None,
            shutdown_token: None,
            production: false,
            library_path: reader.root.join("library"),
            shutdown_signal: None,
            library: Some(reader.clone()),
            paper_service: None,
            pdf_candidate: None,
        };
        crate::http::build_router(state).oneshot(req).await.unwrap()
    };
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 100000).await.unwrap();
    assert_eq!(status, expected, "{}", String::from_utf8_lossy(&bytes));
    if status == 204 {
        assert!(bytes.is_empty());
        return Value::Null;
    }
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn metadata_patch_scopes_guards_and_preserves_artifacts() {
    let (dir, reader) = fixture();
    let dto=call(&reader,"PATCH",json!({"domain":"ai_ml","title":"New","notes":"","analysis_focus":{"a":"한글"},"folder_name":"bad"}),200).await;
    assert_eq!(dto["title"], "New");
    assert_eq!(dto["agent_used"], "neural");
    assert_eq!(dto["folder_name"], "one");
    assert_eq!(dto["notes"], "");
    assert_eq!(dto["analysis_focus"], r#"{"a": "한글"}"#);
    assert!(dir.path().join("library/one/paper.pdf").exists());
    call(&reader, "PATCH", json!({"notes":null}), 400).await;
    call(&reader, "PATCH", json!({"domain":"unknown"}), 422).await;
    call(&reader, "PATCH", json!({"status":"analyzing"}), 409).await;
    reader
        .db
        .blocking_call(|conn| {
            conn.execute_batch("INSERT INTO analysis_runs(paper_id,status) VALUES(1,'queued')")
                .unwrap();
            Ok(())
        })
        .unwrap();
    call(&reader, "PATCH", json!({"title":"Forbidden"}), 409).await;
    call(&reader, "DELETE", Value::Null, 409).await;
    assert_eq!(reader.paper_row(PaperId(1)).unwrap()["title"], "New");
}

#[tokio::test]
async fn deletion_clears_links_and_native_versions_in_order() {
    let (dir, reader) = fixture();
    reader
        .db
        .blocking_call(|conn| {
            conn.execute_batch(include_str!("../../migrations/pdf_candidate.sql"))
                .unwrap();
            conn.execute_batch(include_str!("../../migrations/pdf_process.sql"))
                .unwrap();
            conn.execute_batch(
                "INSERT INTO pdf_candidate_versions VALUES('v1',1,'file.pdf','a','b','c','now');
          INSERT INTO pdf_candidate_current VALUES(1,'v1');
          INSERT INTO pdf_candidate_operations VALUES('op','v1','now');
          INSERT INTO analysis_runs(paper_id,status) VALUES(1,'completed');
          INSERT INTO runtime_paper_epochs(paper_id,paper_epoch) VALUES(1,7);",
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    let result = dir
        .path()
        .join("analysis-artifacts/results/11111111-1111-1111-1111-111111111111.json");
    fs::write(&result, b"{}").unwrap();
    reader.db.blocking_call(|conn|{
        conn.execute_batch("INSERT INTO runtime_artifact_versions(version_id,paper_id,execution_id,resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms)
        VALUES('11111111-1111-1111-1111-111111111111',1,'execution','analysis/screening','test','results/11111111-1111-1111-1111-111111111111.json','ready','{}',0);
        INSERT INTO runtime_latest VALUES(1,'analysis/screening','11111111-1111-1111-1111-111111111111');").unwrap();
        Ok(())
    }).unwrap();
    call(&reader, "DELETE", Value::Null, 204).await;
    assert!(!result.exists());
    assert!(!dir.path().join("library/one").exists());
    assert!(reader.paper_row(PaperId(2)).is_ok());
    reader
        .db
        .blocking_call(|conn| {
            for table in [
                "analysis_runs",
                "analysis_results",
                "discussion_messages",
                "figures",
                "tables",
                "pdf_candidate_versions",
                "pdf_candidate_current",
                "pdf_candidate_operations",
                "runtime_paper_epochs",
                "runtime_latest",
            ] {
                assert_eq!(
                    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                        .unwrap(),
                    0
                );
            }
            assert_eq!(
                conn.query_row(
                    "SELECT paper_epoch FROM runtime_tombstones WHERE paper_id=1",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                8
            );
            Ok(())
        })
        .unwrap();
    call(&reader, "DELETE", Value::Null, 404).await;
}

#[tokio::test]
async fn deletion_rejects_shared_folder_and_rollback_keeps_files() {
    let (dir, reader) = fixture();
    reader
        .db
        .blocking_call(|conn| {
            conn.execute_batch("UPDATE papers SET folder_name='one' WHERE id=2")
                .unwrap();
            Ok(())
        })
        .unwrap();
    call(&reader, "DELETE", Value::Null, 409).await;
    reader.db.blocking_call(|conn|{
        conn.execute_batch("UPDATE papers SET folder_name='other' WHERE id=2; CREATE TRIGGER fail BEFORE DELETE ON papers BEGIN SELECT RAISE(ABORT,'fail'); END;").unwrap();Ok(())
    }).unwrap();
    call(&reader, "DELETE", Value::Null, 500).await;
    assert!(dir.path().join("library/one/paper.pdf").exists());
    assert!(reader.paper_row(PaperId(1)).is_ok());
}

#[tokio::test]
async fn unfinished_operations_and_shutdown_block_writes() {
    let (_dir, reader) = fixture();
    call(&reader, "PATCH", json!([]), 422).await;
    reader.db.blocking_call(|conn| {
        conn.execute_batch("INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
            VALUES('op',1,1,'FigureExplain','{}','active',0)").unwrap();
        Ok(())
    }).unwrap();
    call(&reader, "DELETE", Value::Null, 409).await;
    reader.db.blocking_call(|conn| {
        conn.execute_batch("UPDATE runtime_operations SET state='completed'; UPDATE runtime_server_state SET quiescing=1").unwrap();
        Ok(())
    }).unwrap();
    call(&reader, "PATCH", json!({"notes":"blocked"}), 409).await;
    call(&reader, "DELETE", Value::Null, 409).await;
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_folder_is_never_deleted() {
    let (dir, reader) = fixture();
    let library = dir.path().join("library");
    fs::rename(library.join("one"), library.join("private")).unwrap();
    std::os::unix::fs::symlink(library.join("private"), library.join("one")).unwrap();
    call(&reader, "DELETE", Value::Null, 403).await;
    assert!(library.join("private/paper.pdf").exists());
    assert!(reader.paper_row(PaperId(1)).is_ok());
}

fn seed_execution(reader: &LibraryReader, paper: i64, kind: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    let execution = uuid::Uuid::new_v4().to_string();
    let dir = reader.root.join(kind).join(&execution);
    fs::create_dir_all(&dir).unwrap();
    let pdf = b"fixture PDF";
    let digest = Sha256::digest(pdf);
    fs::write(dir.join("source.pdf"), pdf).unwrap();
    fs::write(dir.join("full_text.txt"), "text").unwrap();
    if kind == "validation" {
        fs::write(
            dir.join("manifest.json"),
            json!({"source_sha256":format!("{digest:x}"), "config_sha256":"00".repeat(32)})
                .to_string(),
        )
        .unwrap();
    } else {
        fs::write(dir.join(".synthetic-replay"), b"synthetic-only\n").unwrap();
        fs::write(dir.join("responses.json"), b"[]").unwrap();
    }
    reader.db.blocking_call(move|conn|{
        conn.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms)
            VALUES(?1,?2,1,?3,'test',zeroblob(0),zeroblob(32),0,'completed',0)",rusqlite::params![execution,paper,digest.as_slice()]).unwrap();
        Ok(())
    }).unwrap();
    dir
}

#[tokio::test]
async fn deletion_removes_only_verified_execution_copies() {
    let (_dir, reader) = fixture();
    let live = seed_execution(&reader, 1, "validation");
    let synthetic = seed_execution(&reader, 1, "synthetic");
    let other = seed_execution(&reader, 2, "synthetic");
    let approval = live.join("approval.json");
    let uploads = reader.root.join("synthetic/uploads");
    fs::create_dir_all(&uploads).unwrap();
    fs::write(uploads.join("source.pdf"), "keep").unwrap();
    fs::write(&approval, "keep").unwrap();
    call(&reader, "DELETE", Value::Null, 204).await;
    assert!(!synthetic.exists());
    assert!(!live.join("source.pdf").exists());
    assert!(!live.join("full_text.txt").exists());
    assert_eq!(fs::read(approval).unwrap(), b"keep");
    assert_eq!(fs::read(uploads.join("source.pdf")).unwrap(), b"keep");
    assert!(other.join("source.pdf").exists());
}

#[tokio::test]
async fn changed_input_blocks_entire_delete() {
    let (_dir, reader) = fixture();
    let synthetic = seed_execution(&reader, 1, "synthetic");
    fs::write(synthetic.join("source.pdf"), "new").unwrap();
    call(&reader, "DELETE", Value::Null, 409).await;
    assert!(reader.paper_row(PaperId(1)).is_ok());
    assert!(reader.root.join("library/one/paper.pdf").exists());
    assert_eq!(fs::read(synthetic.join("source.pdf")).unwrap(), b"new");
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_execution_is_never_followed() {
    let (_dir, reader) = fixture();
    let live = seed_execution(&reader, 1, "validation");
    let outside = reader.root.join("outside");
    fs::rename(&live, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &live).unwrap();
    call(&reader, "DELETE", Value::Null, 403).await;
    assert!(outside.join("source.pdf").exists());
    assert!(reader.paper_row(PaperId(1)).is_ok());
}

#[tokio::test]
async fn queued_delete_requires_current_epoch_and_revokes_before_claim() {
    let (_dir, reader) = fixture();
    let inputs = seed_execution(&reader, 1, "synthetic");
    reader.db.blocking_call(|conn| {
        conn.execute_batch("UPDATE papers SET status='analyzing' WHERE id=1;
            UPDATE runtime_executions SET state='queued';
            INSERT INTO analysis_runs(paper_id,status) VALUES(1,'queued');
            INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id)
            SELECT paper_id,paper_epoch+1,source_sha256,execution_id FROM runtime_executions;").unwrap();
        Ok(())
    }).unwrap();
    call(&reader, "DELETE", Value::Null, 409).await;
    assert!(inputs.exists());
    reader
        .db
        .blocking_call(|conn| {
            conn.execute_batch("UPDATE runtime_paper_epochs SET paper_epoch=1;")
                .unwrap();
            Ok(())
        })
        .unwrap();
    call(&reader, "DELETE", Value::Null, 204).await;
    assert!(!inputs.exists());
    reader.db.blocking_call(|conn| {
        assert!(conn.query_row("SELECT state='deleted' AND cancel_requested=1 AND NOT EXISTS(SELECT 1 FROM runtime_attempts) FROM runtime_executions", [], |r|r.get::<_,bool>(0)).unwrap());
        Ok(())
    }).unwrap();
    call(&reader, "DELETE", Value::Null, 404).await;
}

#[tokio::test]
async fn post_commit_cleanup_failure_keeps_tombstone_and_error() {
    let (_dir, reader) = fixture();
    let db = reader.db.clone();
    let cleanup = db
        .blocking_call(move |conn| stage_delete(conn, &reader, PaperId(1)))
        .unwrap();
    let trash = cleanup.folder.as_ref().unwrap();
    fs::rename(trash, trash.with_extension("moved")).unwrap();
    finish_delete(&db, cleanup).unwrap();
    db.blocking_call(|conn| {
        assert!(conn.query_row("SELECT state='pending' AND error='NotFound' AND EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=1) AND NOT EXISTS(SELECT 1 FROM papers WHERE id=1) FROM runtime_delete_intents WHERE paper_id=1",[],|r|r.get::<_,bool>(0)).unwrap());
        Ok(())
    }).unwrap();
}

#[tokio::test]
async fn cancellation_cannot_mark_a_different_run_generation() {
    let (_dir, reader) = fixture();
    let input = seed_execution(&reader, 1, "synthetic");
    let execution = input.file_name().unwrap().to_str().unwrap();
    reader.db.blocking_call(|conn| {
        conn.execute_batch("UPDATE runtime_executions SET state='running',generation=1;
            INSERT INTO analysis_runs(paper_id,status,generation) VALUES(1,'running',2);
            INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id)
            SELECT paper_id,paper_epoch,source_sha256,execution_id FROM runtime_executions;").unwrap();
        Ok(())
    }).unwrap();
    let result =
        crate::storage::executions::cancel_execution(&reader.db, PaperId(1), execution).await;
    assert!(matches!(result, Err(SasooError::FenceLost(_))));
    reader.db.blocking_call(|conn| {
        assert!(conn.query_row("SELECT e.state='running' AND NOT e.cancel_requested AND NOT ar.cancel_requested FROM runtime_executions e JOIN analysis_runs ar USING(paper_id)", [], |r|r.get::<_,bool>(0)).unwrap());
        Ok(())
    }).unwrap();
}
