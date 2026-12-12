use rusqlite::Connection;
use sasoo_backend::storage::{
    db::{DbAccess, open_db},
    paths::RuntimePaths,
    rollback::backup_before_rust,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::{TempDir, tempdir};

fn setup() -> (TempDir, RuntimePaths) {
    let dir = tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let library = root.join("library");
    fs::create_dir(&library).unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let p = RuntimePaths {
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: library.clone(),
        library_root: library.clone(),
        library_search_roots: vec![library],
        owner_lock_path: root.join("sasoo.db.runtime-owner.lock"),
        app_data_root: root,
    };
    let conn = Connection::open(&p.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    conn.execute_batch(include_str!("../migrations/0001_runtime.sql"))
        .unwrap();
    conn.execute_batch(
        "INSERT INTO runtime_server_state(singleton,schema_revision,owner_id) VALUES(1,1,'test')",
    )
    .unwrap();
    (dir, p)
}

fn command(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    cmd.arg("--prepare-python-rollback")
        .env("SASOO_RUST_ISOLATED_ROOT", root)
        .env_remove("SASOO_ENV")
        .env_remove("SASOO_APP_DATA_ROOT");
    cmd
}

fn last(root: &Path) -> PathBuf {
    root.join(fs::read_to_string(root.join(".sasoo-last-backend")).unwrap())
}

#[test]
fn switch_preserves_current_wal_and_library_and_does_not_replace_earlier_backup() {
    let (_dir, p) = setup();
    let root = &p.app_data_root;
    let db = open_db(&p, DbAccess::ServerOwner).unwrap();
    backup_before_rust(&db).unwrap();
    let first = last(root);
    backup_before_rust(&db).unwrap();
    assert_eq!(first, last(root));
    assert!(!command(root).output().unwrap().status.success());
    drop(db);
    let conn = Connection::open(&p.db_path).unwrap();
    conn.execute_batch("PRAGMA wal_autocheckpoint=0;
        INSERT INTO papers(id,title,folder_name,notes) VALUES(1,'after','paper','user edit');
        INSERT INTO discussion_messages(paper_id,kind,content) VALUES(1,'user','question');
        INSERT INTO analysis_results(paper_id,phase,result,cost_usd) VALUES(1,'summary','answer',0.24);
        INSERT INTO runtime_requests(request_id,state,spec_json) VALUES('req','settled','{}');
        INSERT INTO runtime_usage_events VALUES('e','req','hash','{}','known',1);
        INSERT INTO runtime_credential_epochs VALUES('openai',3);
        INSERT INTO settings(key,value) VALUES('test_key','fixture-only-secret');").unwrap();
    fs::create_dir(root.join("analysis-artifacts")).unwrap();
    fs::write(root.join("analysis-artifacts/result.json"), b"{}").unwrap();
    fs::write(p.library_root.join("paid.png"), b"paid output").unwrap();
    assert!(root.join("sasoo.db-wal").metadata().unwrap().len() > 0);
    let output = command(root).output().unwrap();
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let second = last(root);
    assert_ne!(first, second);
    assert_eq!(
        fs::read(second.join("analysis-artifacts/result.json")).unwrap(),
        b"{}"
    );
    assert_eq!(
        fs::read(second.join("library/paid.png")).unwrap(),
        b"paid output"
    );
    assert!(
        !fs::read_to_string(second.join("receipt.json"))
            .unwrap()
            .contains("fixture-only-secret")
    );
    let old = Connection::open(first.join("sasoo.db")).unwrap();
    assert_eq!(
        old.query_row("SELECT count(*) FROM papers", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let archived = Connection::open(second.join("sasoo.db")).unwrap();
    for c in [&conn, &archived] {
        assert!(c.query_row("SELECT notes='user edit' AND result='answer' AND analysis_results.cost_usd=0.24 AND content='question' AND epoch=3 AND event_id='e' FROM papers,analysis_results,discussion_messages,runtime_credential_epochs,runtime_usage_events",[],|r|r.get::<_,bool>(0)).unwrap());
    }
    conn.execute("UPDATE papers SET title='python edit'", [])
        .unwrap();
    let db = open_db(&p, DbAccess::ServerOwner).unwrap();
    backup_before_rust(&db).unwrap();
    assert_ne!(last(root), second);
    assert_eq!(
        archived
            .query_row("SELECT title FROM papers", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "after"
    );
}

#[test]
fn reject_wrong_root_external_library_unsettled_work_and_mixed_modes() {
    let (_dir, p) = setup();
    let root = &p.app_data_root;
    let conn = Connection::open(&p.db_path).unwrap();
    conn.execute_batch("INSERT INTO settings(key,value) VALUES('library_path_linux','/external')")
        .unwrap();
    assert!(!command(root).output().unwrap().status.success());
    conn.execute_batch("DELETE FROM settings; INSERT INTO runtime_requests(request_id,state,spec_json) VALUES('req','outcome_unknown','{}')").unwrap();
    assert!(!command(root).output().unwrap().status.success());
    conn.execute_batch("DELETE FROM runtime_requests").unwrap();
    assert!(
        !command(root)
            .arg("--port=8001")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !command(root)
            .env("SASOO_ENV", "production")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !command(root)
            .env("SASOO_APP_DATA_ROOT", p.library_root.clone())
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::write(root.join(".sasoo-rust-development"), "incorrect").unwrap();
    assert!(!command(root).output().unwrap().status.success());
    assert!(!root.join(".sasoo-last-backend").exists());
}

#[test]
#[cfg(unix)]
fn refuse_external_artifact_without_publishing_incomplete_backup() {
    let (_dir, p) = setup();
    std::os::unix::fs::symlink(&p.db_path, p.library_root.join("alias")).unwrap();
    assert!(!command(&p.app_data_root).output().unwrap().status.success());
    assert!(!p.app_data_root.join(".sasoo-last-backend").exists());
}

#[test]
fn python_only_restarts_without_a_second_copy() {
    let (_dir, p) = setup();
    let root = &p.app_data_root;
    let python = root.join("python");
    fs::create_dir(&python).unwrap();
    for name in [".sasoo-rust-isolated-fixture", ".sasoo-rust-development"] {
        fs::copy(root.join(name), python.join(name)).unwrap();
    }
    fs::create_dir(python.join("library")).unwrap();
    let c = Connection::open(python.join("sasoo.db")).unwrap();
    c.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    c.execute_batch("DROP TABLE analysis_runs").unwrap();
    drop(c);
    assert!(command(&python).output().unwrap().status.success());
    let first = last(&python);
    assert!(command(&python).output().unwrap().status.success());
    assert_eq!(first, last(&python));
}

#[test]
fn projection_failure_preserves_an_archive_without_switching_backend() {
    let (_dir, p) = setup();
    let root = &p.app_data_root;
    let db = open_db(&p, DbAccess::ServerOwner).unwrap();
    backup_before_rust(&db).unwrap();
    let first = last(root);
    drop(db);
    let conn = Connection::open(&p.db_path).unwrap();
    conn.execute_batch("INSERT INTO papers(id,title,folder_name) VALUES(1,'after','example');
        INSERT INTO runtime_artifact_versions(version_id,paper_id,resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms)
            VALUES('00000000-0000-4000-8000-000000000000',1,'analysis/summary','bad','missing.json','ready','{}',1);
        INSERT INTO runtime_latest VALUES(1,'analysis/summary','00000000-0000-4000-8000-000000000000')").unwrap();
    assert!(!command(root).output().unwrap().status.success());
    assert_eq!(first, last(root));
    let saved = fs::read_dir(root)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("before-python-")
        })
        .unwrap()
        .path();
    assert!(saved.join("receipt.json").is_file());
    let archive = Connection::open(saved.join("sasoo.db")).unwrap();
    assert_eq!(
        archive
            .query_row("SELECT title FROM papers", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "after"
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM analysis_results", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
