//! Facts behind the Home topic map. The screen matches papers to topics itself.
use super::{analysis::error_response, library::LibraryReader, settings::parse_research_topics};
use crate::{
    analysis::stage::paper_type,
    error::{Result, SasooError},
    pdf::{artifacts::page_text, legacy_context::load_legacy_document},
    storage::db::db_sql_error,
    types::PaperId,
};
use axum::{
    Json,
    extract::Request,
    http::Method,
    response::{IntoResponse, Response},
};
use regex::Regex;
use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

type Row = (
    i64,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    String,
);

static CONFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:conference|symposium|workshop)s? on\b|\bconference papers?\b|\bproc(?:\.|eedings of) spie\b",
        r"|\b(?:cvpr|iccv|eccv|wacv) paper is the open access version",
        r"|\b(?:neurips|iclr|icml|cvpr|iccv|eccv|corl|icra|iros|siggraph)\W{0,2}20\d\d\b",
    ))
    .expect("Conference pattern must be valid")
});
/// A journal paper can name the conference where an early version was shown.
static NOT_PUBLISHED_THERE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)under review|submitted to|presented|preliminary version|extended version")
        .expect("Exclusion pattern must be valid")
});
static PREPRINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)\barxiv:\s*[\w.\-]+/?\d[\d.]*v\d|^\W*(?:a )?preprint\b")
        .expect("Preprint pattern must be valid")
});

/// Only the head and foot of the first page name the venue. The body cites other venues.
fn kind_from_text(journal: &str, first_page: &str) -> &'static str {
    let edge = 600;
    let chars = first_page.chars().count();
    let head: String = first_page.chars().take(edge).collect();
    let foot: String = first_page
        .chars()
        .skip(chars.saturating_sub(edge).max(edge))
        .collect();
    let published_there = [journal, &head, &foot].into_iter().any(|text| {
        CONFERENCE.find_iter(text).any(|found| {
            let before: String = text[..found.start()].chars().rev().take(80).collect();
            let before: String = before.chars().rev().collect();
            !NOT_PUBLISHED_THERE.is_match(&before)
        })
    });
    if published_there {
        "conference"
    } else if PREPRINT.is_match(journal) || PREPRINT.is_match(first_page) {
        "preprint"
    } else {
        "article"
    }
}

fn first_page(reader: &LibraryReader, id: PaperId, folder: String) -> Result<String> {
    if let Some(candidate) = &reader.native_pdf
        && super::pdf_candidate::is_native(candidate, id)?
    {
        let (_, document) = candidate.load(id, None)?;
        return Ok(page_text(&document).into_iter().next().unwrap_or_default());
    }
    let row = Map::from_iter([("folder_name".into(), Value::String(folder))]);
    let text = load_legacy_document(&reader.paper_dir(&row)?)?
        .document
        .map(|document| document.full_text)
        .unwrap_or_default();
    Ok(match text.find("--- Page 2 ---") {
        Some(end) => text[..end].to_owned(),
        None => text,
    })
}

fn research_map(reader: &LibraryReader) -> Result<Value> {
    let (topics, rows) = reader.db.blocking_call(|conn| {
        let topics: Option<Option<String>> = conn
            .query_row(
                "SELECT value FROM settings WHERE key='research_topics'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_sql_error)?;
        let mut query = conn
            .prepare("SELECT id,title,doi,year,journal,folder_name FROM papers WHERE analyzed_at IS NOT NULL ORDER BY id DESC")
            .map_err(db_sql_error)?;
        let rows = query
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<Row>>>()
            .map_err(db_sql_error)?;
        Ok((topics.flatten().unwrap_or_default(), rows))
    })?;
    let runtime = reader
        .runtime
        .as_ref()
        .ok_or_else(|| SasooError::Unsupported("Saved results are not connected".into()))?;
    let papers: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, doi, year, journal, folder)| {
            // One unreadable paper stays on the map as a plain article.
            let screening = runtime
                .results(PaperId(id))
                .map(|mut results| results["screening"].take())
                .unwrap_or_default();
            let kind = if paper_type(&screening) == "review" {
                "review"
            } else {
                kind_from_text(
                    journal.as_deref().unwrap_or(""),
                    &first_page(reader, PaperId(id), folder).unwrap_or_default(),
                )
            };
            let topics: Vec<&str> = screening["key_topics"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            json!({"id":id,"title":title,"doi":doi,"year":year,"type":kind,"key_topics":topics})
        })
        .collect();
    Ok(json!({"topics":parse_research_topics(&topics),"papers":papers}))
}

pub(crate) async fn dispatch(
    reader: &LibraryReader,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    if path != "/api/research-map" || req.method() != Method::GET {
        return None;
    }
    let reader = reader.clone();
    Some(
        match tokio::task::spawn_blocking(move || research_map(&reader)).await {
            Ok(Ok(value)) => Json(value).into_response(),
            Ok(Err(error)) => error_response(error),
            Err(_) => error_response(SasooError::Internal("Topic map reader stopped".into())),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::analysis::AnalysisService;
    use std::{fs, sync::Arc};
    mod fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/library_fixture.rs"
        ));
    }

    #[test]
    fn saved_topics_and_paper_facts_survive_a_missing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fixture::seed(&root, true);
        for name in [".odl_manifest.json", ".document_context.json"] {
            let path = root.join("library/one").join(name);
            let text = fs::read_to_string(&path).unwrap();
            let text = text.replace("1 Introduction", "arXiv:2504.19874v1 [cs.LG]");
            fs::write(&path, text).unwrap();
        }
        let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO settings(key,value) VALUES('research_topics','[{\"name\":\"광학\",\"keywords\":[\"optics\"]}]');
             INSERT INTO papers(id,title,folder_name,status) VALUES(3,'분석 전','three','pending');",
        )
        .unwrap();
        conn.execute_batch(include_str!("../../migrations/0001_runtime.sql"))
            .unwrap();
        conn.execute(
            "UPDATE papers SET analyzed_at='2026-01-02 00:00:00', year=2025 WHERE id<3",
            [],
        )
        .unwrap();
        drop(conn);
        let artifacts = root.join("analysis-artifacts");
        fs::create_dir_all(artifacts.join("results")).unwrap();
        let mut reader = LibraryReader::open(&root).unwrap();
        reader.runtime = Some(Arc::new(
            AnalysisService::read_saved(reader.db.clone(), artifacts).unwrap(),
        ));
        let map = research_map(&reader).unwrap();
        assert_eq!(
            map["topics"],
            json!([{"name":"광학","keywords":["optics"]}])
        );
        assert_eq!(
            map["papers"],
            json!([
                {"id":2,"title":"다른 논문","doi":null,"year":2025,"type":"article","key_topics":[]},
                {"id":1,"title":"합성 광학 논문","doi":null,"year":2025,"type":"preprint","key_topics":["efficiency"]},
            ])
        );
    }

    #[test]
    fn first_page_names_the_venue() {
        for (journal, text, expected) in [
            (
                "",
                "arXiv:2504.19874v1 [cs.LG] 28 Apr 2025\nTurboQuant",
                "preprint",
            ),
            ("", "Preprint\n\n# FLOW MATCHING", "preprint"),
            (
                "",
                "Preprint. Under review at the Conference on Robot Learning",
                "preprint",
            ),
            (
                "",
                "Proc. International Conference on Space Optical Systems 2012",
                "conference",
            ),
            (
                "",
                "arXiv:2301.00001v2 [cs.LG]\nPublished as a conference paper at ICLR 2023",
                "conference",
            ),
            ("NeurIPS 2024", "", "conference"),
            (
                "",
                "This work was presented in part at the IEEE Conference on Communications",
                "article",
            ),
            (
                "Proceedings of the IEEE",
                "Optical links [3], arXiv 2020",
                "article",
            ),
            ("", "", "article"),
        ] {
            assert_eq!(kind_from_text(journal, text), expected, "{journal} {text}");
        }
        let cited = format!(
            "Title{}\nConference on Optics{}",
            "가".repeat(700),
            "나".repeat(700)
        );
        assert_eq!(kind_from_text("", &cited), "article");
    }
}
