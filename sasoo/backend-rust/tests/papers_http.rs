//! The list contract of the removed Python backend, replayed from `list-v1.json`.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use rusqlite::Connection;
use sasoo_backend::http::{ApiState, build_router, papers::PaperService};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path, sync::Arc, time::UNIX_EPOCH};
use tower::ServiceExt;

#[allow(dead_code)]
mod fixture {
    include!("support/library_fixture.rs");
}

const FIRST: &str = "?sort_order=asc&page_size=1";

fn recorded() -> Value {
    serde_json::from_str(include_str!("fixtures/papers_http/list-v1.json")).unwrap()
}

fn seed(root: &Path) {
    fs::create_dir_all(root.join("library")).unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    let conn = Connection::open(root.join("sasoo.db")).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    // The list must not read settings.
    conn.execute_batch("DROP TABLE settings; CREATE VIEW settings AS SELECT 'tripwire' AS key, no_settings_read_allowed() AS value;")
        .unwrap();
    let catalog = include_str!("../resources/openalex_subfields.json");
    // The Python recorder used the first subfield of the file.
    let first = catalog.split_once("\"subfields\"").unwrap().1;
    let subfield: i64 = first.split('"').nth(1).unwrap().parse().unwrap();
    for n in 1..=8_i64 {
        let folder = root.join(format!("library/paper-{n}"));
        fs::create_dir(&folder).unwrap();
        let title = match n {
            2 => "--- Page 1 ---".into(),
            4 => String::new(),
            7 => "short".into(),
            8 => "https://example.invalid/file".into(),
            _ => format!("Meaningful Fixture Paper {n}"),
        };
        let odd = n % 2 == 1;
        conn.execute(
            "INSERT INTO papers(id,title,authors,folder_name,status,domain,year,notes,tags,created_at,openalex_subfield_id) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            rusqlite::params![
                n, title, (n == 1).then_some("Author needle"), format!("paper-{n}"),
                if odd { "completed" } else { "pending" }, if odd { "optics" } else { "general" },
                2020 + n, (n == 2).then_some("note needle"),
                if n == 3 { "fixture tag needle" } else { "fixture" },
                format!("2026-01-{n:02}"), (n == 1).then_some(subfield)
            ],
        )
        .unwrap();
        if n == 4 {
            continue;
        }
        let pdf = folder.join(if n == 2 {
            "Recovered_Title.pdf".into()
        } else {
            format!("Fixture_Source_{n}.pdf")
        });
        fs::write(&pdf, fixture::minimal_pdf()).unwrap();
        let meta = pdf.metadata().unwrap();
        let signature = json!({
            "pdf_mtime_ns": meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_nanos() as u64,
            "pdf_size": meta.len(),
        });
        let mut manifest = json!({
            "pdf_mtime_ns":signature["pdf_mtime_ns"],"pdf_size":signature["pdf_size"],
            "requested_mode":"java","parser_version":"odl-v3","extraction_pipeline_version":"resolver_v1",
            "resolver_version":"resolver-v1","full_text":"Synthetic fixture text","visual_artifacts_ready":true,
            "figures":[{"file_path":"figure.bin"}],
            "tables":[{"csv_path":"table.csv","html_path":"table.html"}],
            "pages":[{"raster_path":"page.bin"}],"markdown_file":"paper.md","json_file":"paper.json"
        });
        if n == 5 {
            manifest["pdf_size"] = json!(meta.len() + 1);
        }
        if n == 7 {
            manifest
                .as_object_mut()
                .unwrap()
                .remove("visual_artifacts_ready");
        }
        let text = if n == 3 {
            "{broken".into()
        } else {
            manifest.to_string()
        };
        fs::write(folder.join(".odl_manifest.json"), text).unwrap();
        fs::write(folder.join(".text_cache.meta.json"), signature.to_string()).unwrap();
        if n != 6 {
            fs::write(folder.join(".text_cache.txt"), "Synthetic fixture text").unwrap();
        }
        for name in [
            "figure.bin",
            "table.csv",
            "table.html",
            "page.bin",
            "paper.md",
            "paper.json",
        ] {
            if (n, name) != (2, "figure.bin") {
                fs::write(folder.join(name), "synthetic artifact bytes").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO figures(paper_id,figure_num,extraction_status) VALUES(?, '1', 'resolved')",
            [n],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tables(paper_id,table_num,extraction_status) VALUES(?, '1', 'resolved')",
            [n],
        )
        .unwrap();
    }
}

/// Every path below `root` with its type and the hash of its bytes.
fn inventory(root: &Path) -> BTreeMap<String, String> {
    let (mut found, mut folders) = (BTreeMap::new(), vec![root.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            let value = if meta.is_dir() {
                folders.push(path.clone());
                "folder".into()
            } else if meta.is_file() {
                format!("{:x}", Sha256::digest(fs::read(&path).unwrap()))
            } else {
                "link".into()
            };
            found.insert(path.to_string_lossy().into_owned(), value);
        }
    }
    found
}

/// Answer each query from a new read-only service and make sure that no file changed.
async fn list(root: &Path, queries: &[&str]) -> Vec<(u16, Value)> {
    let root = root.canonicalize().unwrap();
    let before = inventory(&root);
    let app = build_router(ApiState {
        api_token: None,
        shutdown_token: None,
        production: false,
        library_path: root.join("library"),
        shutdown_signal: None,
        library: None,
        paper_service: Some(Arc::new(PaperService::open_isolated(&root).unwrap())),
        #[cfg(feature = "pdf-xberg-native")]
        pdf_candidate: None,
    });
    let mut answers = Vec::new();
    for query in queries {
        let request = Request::builder()
            .uri(format!("/api/papers{query}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&body)
            .unwrap_or_else(|_| json!(String::from_utf8(body.to_vec()).unwrap()));
        answers.push((status, body));
    }
    assert_eq!(inventory(&root), before);
    answers
}

fn expected(case: &Value) -> (u16, Value) {
    (
        case["status"].as_u64().unwrap() as u16,
        case["body"].clone(),
    )
}

#[tokio::test]
async fn list_queries_match_the_recorded_python_answers() {
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path());
    let recorded = recorded();
    let cases = recorded["queries"].as_array().unwrap();
    assert_eq!(cases.len(), 30);
    let queries: Vec<&str> = cases.iter().map(|c| c["query"].as_str().unwrap()).collect();
    for (case, answer) in cases.iter().zip(list(dir.path(), &queries).await) {
        assert_eq!(answer, expected(case), "{}", case["query"]);
    }
}

#[tokio::test]
async fn titles_match_the_recorded_python_answers() {
    for case in recorded()["titles"].as_array().unwrap() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        Connection::open(dir.path().join("sasoo.db"))
            .unwrap()
            .execute(
                "UPDATE papers SET title=? WHERE id=1",
                [case["title"].as_str()],
            )
            .unwrap();
        let answer = list(
            dir.path(),
            &["?sort_by=created_at&sort_order=asc&page_size=1"],
        )
        .await;
        assert_eq!(answer, [(200, case["body"].clone())], "{}", case["title"]);
    }
}

#[tokio::test]
async fn malformed_artifact_records_match_the_recorded_python_answers() {
    for case in recorded()["artifacts"].as_array().unwrap() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        let folder = dir.path().join("library/paper-1");
        let kind = case["kind"].as_str().unwrap();
        let file = folder.join(if kind.starts_with("cachemeta") {
            ".text_cache.meta.json"
        } else {
            ".odl_manifest.json"
        });
        if kind.ends_with("-path") {
            let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            // Python wrote these values with str(), and looked for a file of that name.
            let (value, name) = match kind {
                "boolean-contract-path" => (json!(true), "True"),
                "float-contract-path" => (json!(0.00001), "1e-05"),
                "array-contract-path" => (json!(["quoted"]), "['quoted']"),
                _ => (json!(123), "123"),
            };
            match kind {
                "numeric-json-path" => manifest["json_file"] = value,
                "numeric-figure-path" => manifest["figures"][0]["file_path"] = value,
                "numeric-table-path" => manifest["tables"][0]["csv_path"] = value,
                "numeric-page-path" => manifest["pages"][0]["raster_path"] = value,
                _ => manifest["markdown_file"] = value,
            }
            fs::write(folder.join(name), "existing artifact").unwrap();
            fs::write(&file, manifest.to_string()).unwrap();
        } else {
            let bytes: &[u8] = match kind {
                "manifest-array" | "cachemeta-array" => b"[1]",
                "manifest-string" => b"\"wrong shape\"",
                "cachemeta-null" => b"null",
                "cachemeta-empty-array" => b"[]",
                _ => b"\xff",
            };
            fs::write(&file, bytes).unwrap();
        }
        assert_eq!(list(dir.path(), &[FIRST]).await, [expected(case)], "{kind}");
    }
}

#[tokio::test]
async fn the_list_never_follows_a_path_out_of_the_library() {
    let outside = tempfile::tempdir().unwrap();
    let private = outside.path().join("private.bin");
    fs::write(&private, "outside bytes must remain unread").unwrap();
    let kinds = if cfg!(unix) {
        &["folder", "absolute", "missing", "link"][..]
    } else {
        &["folder", "absolute", "missing"]
    };
    for &kind in kinds {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        if kind == "folder" {
            Connection::open(dir.path().join("sasoo.db"))
                .unwrap()
                .execute(
                    "UPDATE papers SET folder_name=? WHERE id=1",
                    [outside.path().to_str()],
                )
                .unwrap();
        } else {
            let file = dir.path().join("library/paper-1/.odl_manifest.json");
            let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            #[cfg(unix)]
            if kind == "link" {
                let link = dir.path().join("library/paper-1/link.bin");
                std::os::unix::fs::symlink(&private, link).unwrap();
            }
            manifest["figures"][0]["file_path"] = match kind {
                "missing" => json!("missing.bin"),
                "link" => json!("link.bin"),
                _ => json!(private),
            };
            fs::write(&file, manifest.to_string()).unwrap();
        }
        let (status, body) = list(dir.path(), &[FIRST]).await.remove(0);
        if kind == "missing" {
            assert_eq!(status, 200);
            assert_eq!(body["papers"][0]["visual_state"], "partial");
        } else {
            assert_eq!(status, StatusCode::FORBIDDEN, "{kind}: {body}");
        }
    }
}

#[test]
fn a_database_that_needs_recovery_or_has_no_marker_is_refused() {
    for kind in ["wal", "journal", "marker"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        seed(&root);
        match kind {
            "wal" => {
                let conn = Connection::open(root.join("sasoo.db")).unwrap();
                conn.pragma_update(None, "journal_mode", "WAL").unwrap();
                conn.execute("UPDATE papers SET notes='committed'", [])
                    .unwrap();
            }
            "journal" => fs::write(root.join("sasoo.db-journal"), "hot journal").unwrap(),
            _ => fs::write(root.join(".sasoo-rust-isolated-fixture"), "invalid\n").unwrap(),
        }
        let before = inventory(&root);
        assert!(PaperService::open_isolated(&root).is_err(), "{kind}");
        assert_eq!(inventory(&root), before);
    }
}
