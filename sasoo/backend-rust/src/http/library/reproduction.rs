//! Local source-condition search for the current recipe. No model calls.
use super::{LibraryReader, PaperId, Value, json};

#[cfg(any(feature = "pdf-xberg-native", test))]
const CURRENT_SOURCE: &str = "SELECT EXISTS(
                    SELECT 1 FROM runtime_executions e JOIN runtime_paper_epochs p USING(paper_id)
                    WHERE e.paper_id=?1 AND e.execution_id=?2 AND p.current_execution_id=e.execution_id
                      AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256
                      AND e.extraction_version=?3 AND lower(hex(e.source_sha256))=?4
                )";

#[test]
fn rejects_old_execution_or_stale_extraction() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("
        CREATE TABLE runtime_executions(paper_id,execution_id,paper_epoch,source_sha256,extraction_version);
        CREATE TABLE runtime_paper_epochs(paper_id,current_execution_id,paper_epoch,source_sha256);
        INSERT INTO runtime_executions VALUES(1,'old',1,x'AB','v1'),(1,'new',1,x'AB','v1');
        INSERT INTO runtime_paper_epochs VALUES(1,'new',1,x'AB');
    ").unwrap();
    let matches = |execution: &str, version: &str, hash: &str| {
        db.query_row(
            CURRENT_SOURCE,
            rusqlite::params![1, execution, version, hash],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(matches("new", "v1", "ab"));
    assert!(!matches("old", "v1", "ab"));
    assert!(!matches("new", "v2", "ab"));
    assert!(!matches("new", "v1", "cd"));
}

pub(super) fn check(
    reader: &LibraryReader,
    id: PaperId,
    execution: &Value,
    recipe: &Value,
) -> Value {
    #[cfg(feature = "pdf-xberg-native")]
    if let Some(candidate) = &reader.native_pdf
        && let Some(execution) = execution.as_str()
        && let Ok((receipt, document)) = candidate.load(id, None)
    {
        // The current loader checks the PDF bytes. Also bind the snapshot to this execution.
        let execution = execution.to_owned();
        let matches = reader.db.blocking_call(move |conn| {
            conn.query_row(
                CURRENT_SOURCE,
                rusqlite::params![id.0, execution, receipt.version, receipt.source_sha256],
                |row| row.get::<_, bool>(0),
            )
            .map_err(super::db_sql_error)
        });
        if matches.is_ok_and(|current| current) {
            return verifier::verify(recipe, &crate::pdf::artifacts::page_text(&document));
        }
    }
    #[cfg(not(feature = "pdf-xberg-native"))]
    let _ = (reader, id, execution, recipe);
    json!({"version":"reproduction-v2","status":"unverified","items":[],"scope":"원본 PDF 텍스트를 확인하지 못했습니다."})
}

#[cfg(any(feature = "pdf-xberg-native", test))]
mod verifier {
    use super::{Value, json};
    use crate::analysis::{stage::python_str, synthesis::evidence_numeric::normalize_text};
    use regex::Regex;
    use std::{collections::HashSet, sync::LazyLock};

    static TOPICS: LazyLock<Vec<(&str, Regex, Regex)>> = LazyLock::new(|| {
        [
        ("preprocessing",r"preprocess|dequantiz|pixel|transformed data|(?:input|data|image).{0,60}normaliz|normaliz.{0,60}(?:input|data|image)",r"전처리.*(?:미보고|명시|보고|확인)|픽셀|pixel|dequantiz|입력.*정규화"),
        ("sampling",r"t\s*(?:\\sim|∼|~)\s*(?:\\mathcal\{U\}|U)|uniform.*(?:time|sampling)|sampling.*distribution",r"시간.*(?:sampling|샘플|분포)|time.*sampling|sampling.*time|t\s*[~∼]"),
        ("target_loss",r"loss|objective|regression target|training target",r"loss|target|손실|목표|회귀"),
        ("evaluation",r"bits.per.dimension|BPD|Jacobian|log.density",r"BPD|bits.per.dimension|Jacobian|density|likelihood|NLL|우도"),
        ("solver",r"tolerance|atol|rtol|dopri|ODE solver",r"solver|허용오차|tolerance|atol|rtol|dopri"),
    ].into_iter().map(|(topic,source,claim)| (topic,Regex::new(&format!("(?i){source}")).unwrap(),Regex::new(&format!("(?i){claim}")).unwrap())).collect()
    });
    static ABSENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)미보고|명시되지|보고하지|not (?:reported|specified)").unwrap()
    });
    static EXCLUDE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)seed|random|GPU|hardware|U-Net|가중치|weight").unwrap());
    static BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n").unwrap());
    static FORMULA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\$\$(.*?)\$\$").unwrap());
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\tag\{\d+\}").unwrap());

    pub(super) fn verify(recipe: &Value, pages: &[String]) -> Value {
        let mut parts = Vec::new();
        let mut claims = Vec::new();
        for key in ["missing_info", "steps", "critical_notes"] {
            for (i, item) in recipe[key].as_array().into_iter().flatten().enumerate() {
                let text = python_str(item);
                if key == "missing_info" || ABSENCE.is_match(&text) {
                    claims.push(json!({"path":format!("{key}[{i}]"),"claim":text,"status":"absence_unverified"}));
                }
                if key != "missing_info" {
                    parts.push(text);
                }
            }
        }
        for parameter in recipe["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p.is_object())
        {
            for key in ["name", "value", "unit", "notes"] {
                parts.push(parameter.get(key).map(python_str).unwrap_or_default());
            }
        }
        let content = normalize_text(&parts.join(" "));
        let blocks: Vec<Vec<_>> = pages.iter().map(|p| BREAK.split(p).collect()).collect();
        let mut items = Vec::new();
        for (topic, source, claim_pattern) in TOPICS.iter() {
            let mut evidence = Vec::new();
            let mut seen = HashSet::new();
            for (page, blocks) in blocks.iter().enumerate() {
                let mut add = |quote: &str| {
                    if seen.insert((page, quote.to_owned())) {
                        let present = content.contains(&normalize_text(quote));
                        evidence.push(json!({"page":page+1,"quote":quote,"status":if present {"text_present"} else {"needs_review"}}));
                    }
                };
                for (i, block) in blocks.iter().enumerate() {
                    if !source.is_match(block) {
                        continue;
                    }
                    add(block.trim());
                    let neighborhood =
                        blocks[i.saturating_sub(1)..(i + 3).min(blocks.len())].join("\n\n");
                    for formula in FORMULA.captures_iter(&neighborhood) {
                        add(TAG.replace_all(&formula[1], "").trim());
                    }
                }
            }
            let mut conflicts = Vec::new();
            if evidence
                .iter()
                .any(|e| claim_pattern.is_match(e["quote"].as_str().unwrap()))
            {
                for claim in &claims {
                    if claim["claim"]
                        .as_str()
                        .unwrap()
                        .split([',', ';'])
                        .any(|part| claim_pattern.is_match(part) && !EXCLUDE.is_match(part))
                    {
                        conflicts.push(json!({"path":claim["path"],"claim":claim["claim"],"status":"source_conflict_candidate"}));
                    }
                }
            }
            let status = if !conflicts.is_empty()
                || evidence.iter().any(|e| e["status"] == "needs_review")
            {
                "needs_review"
            } else if evidence.is_empty() {
                "source_not_located"
            } else {
                "text_present"
            };
            items.push(
                json!({"topic":topic,"status":status,"evidence":evidence,"conflicts":conflicts}),
            );
        }
        let review = items.iter().any(|i| i["status"] == "needs_review");
        json!({"version":"reproduction-v2","scope":"Local source-condition search; semantic completeness and absence are unverified.","status":if review {"needs_review"} else {"unverified"},"items":items,"missing_info_claims":claims})
    }

    #[test]
    fn topics_claims_and_formula_neighbors() {
        let out = verify(
            &json!({"critical_notes":["Time sampling is not specified."],"missing_info":["ODE solver random seed not reported."],"parameters":[{"notes":"PIXEL input"}]}),
            &[
                "Pixel input\n\nwhere t ~ U[0,1].".into(),
                "Regression target\n\n$$L=x \\tag{7}$$\n\nLoss\n\nBPD\n\nODE solver tolerance"
                    .into(),
            ],
        );
        let items = &out["items"];
        assert_eq!(items.as_array().unwrap().len(), 5);
        assert_eq!(items[0]["status"], "text_present");
        assert_eq!(items[1]["conflicts"][0]["path"], "critical_notes[0]");
        assert_eq!(
            items[2]["evidence"][1],
            json!({"page":2,"quote":"L=x","status":"needs_review"})
        );
        assert_eq!(items[2]["evidence"].as_array().unwrap().len(), 3);
        assert_eq!(items[3]["status"], "needs_review");
        assert_eq!(items[4]["conflicts"], json!([]));
        assert_eq!(out["status"], "needs_review");
    }

    #[test]
    fn no_evidence_never_verifies_absence() {
        let out = verify(
            &json!({"missing_info":["Pixel preprocessing not reported."]}),
            &["���".into()],
        );
        assert_eq!(out["status"], "unverified");
        assert_eq!(
            out["missing_info_claims"][0]["status"],
            "absence_unverified"
        );
        assert!(
            out["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["status"] == "source_not_located")
        );
    }
}
