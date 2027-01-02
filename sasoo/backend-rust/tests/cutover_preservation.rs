use rusqlite::Connection;
use sasoo_backend::storage::{
    db::{DbAccess, open_db},
    paths::RuntimePaths,
    rollback::backup_before_rust,
};
use std::{
    fs,
    path::{Path, PathBuf},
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

fn last(root: &Path) -> PathBuf {
    root.join(fs::read_to_string(root.join(".sasoo-last-backend")).unwrap())
}

#[test]
fn the_first_rust_start_copies_every_file_once() {
    let (_dir, p) = setup();
    let root = &p.app_data_root;
    let conn = Connection::open(&p.db_path).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        INSERT INTO papers(id,title,folder_name,notes) VALUES(1,'before','paper','user edit');
        INSERT INTO discussion_messages(paper_id,kind,content) VALUES(1,'user','question');
        INSERT INTO analysis_results(paper_id,phase,result,cost_usd) VALUES(1,'summary','answer',0.24);
        INSERT INTO settings(key,value) VALUES('test_key','fixture-only-secret');").unwrap();
    fs::create_dir(root.join("analysis-artifacts")).unwrap();
    fs::write(root.join("analysis-artifacts/result.json"), b"{}").unwrap();
    fs::write(p.library_root.join("paid.png"), b"paid output").unwrap();
    assert!(root.join("sasoo.db-wal").metadata().unwrap().len() > 0);

    let db = open_db(&p, DbAccess::ServerOwner).unwrap();
    backup_before_rust(&db).unwrap();
    let copy = last(root);
    assert_eq!(
        fs::read(copy.join("analysis-artifacts/result.json")).unwrap(),
        b"{}"
    );
    assert_eq!(
        fs::read(copy.join("library/paid.png")).unwrap(),
        b"paid output"
    );
    assert!(
        !fs::read_to_string(copy.join("receipt.json"))
            .unwrap()
            .contains("fixture-only-secret")
    );
    conn.execute("UPDATE papers SET title='after'", []).unwrap();
    backup_before_rust(&db).unwrap();
    assert_eq!(copy, last(root));
    let archived = Connection::open(copy.join("sasoo.db")).unwrap();
    assert!(archived.query_row("SELECT title='before' AND notes='user edit' AND result='answer' AND analysis_results.cost_usd=0.24 AND content='question' FROM papers,analysis_results,discussion_messages",[],|r|r.get::<_,bool>(0)).unwrap());

    // A preview build could switch to Python. Its data needs a new copy.
    fs::write(
        root.join(".sasoo-last-backend"),
        "before-python-00000000-0000-4000-8000-000000000000",
    )
    .unwrap();
    backup_before_rust(&db).unwrap();
    assert_ne!(copy, last(root));
    assert!(copy.join("sasoo.db").is_file());
}

#[test]
fn a_folder_without_the_development_marker_is_refused() {
    let (_dir, p) = setup();
    let root = &p.app_data_root;
    let db = open_db(&p, DbAccess::ServerOwner).unwrap();
    fs::write(root.join(".sasoo-rust-development"), "incorrect").unwrap();
    assert!(backup_before_rust(&db).is_err());
    assert!(!root.join(".sasoo-last-backend").exists());
}

#[test]
#[cfg(unix)]
fn a_link_out_of_the_library_leaves_no_published_copy() {
    let (_dir, p) = setup();
    std::os::unix::fs::symlink(&p.db_path, p.library_root.join("alias")).unwrap();
    let db = open_db(&p, DbAccess::ServerOwner).unwrap();
    assert!(backup_before_rust(&db).is_err());
    assert!(!p.app_data_root.join(".sasoo-last-backend").exists());
}
