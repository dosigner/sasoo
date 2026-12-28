//! Document context against values recorded from the shipped Python builder
//! (tests/document_context_oracle.py).
use sasoo_backend::analysis::screening::document_context::{
    CONTEXT_BUILDER_VERSION, SectionSplitter, Sections, build_document_context, input_coverage,
    select_visual_source, source_signature,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn load(path: &PathBuf) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Compares everything after the split, on the sections that Python found.
/// Every mismatching case name; the first diff is printed in full.
fn check_case(case: &Value, text: &str, failures: &mut Vec<String>) {
    let name = case["name"].as_str().unwrap_or("?");
    let signature = case
        .get("pdf_signature")
        .cloned()
        .unwrap_or(json!({"pdf_mtime_ns": 1, "pdf_size": 2}));
    let mut expected = case["expected"].clone();
    expected["context_builder_version"] = json!(CONTEXT_BUILDER_VERSION);
    let python_sections = Sections::from_json(&expected["sections"]);
    let got = build_document_context(&python_sections, text, Some(signature), "fixture");
    if got != expected {
        for (k, v) in expected.as_object().unwrap() {
            if got.get(k) != Some(v) {
                eprintln!(
                    "{name}: key {k} differs\n  rust: {}\n  py:   {v}",
                    got.get(k).unwrap_or(&Value::Null)
                );
                break;
            }
        }
        failures.push(name.into());
    }
    // The sidecar path recomputes references from stored sections (document_context.py:285).
    let mut sections = Sections::from_json(&case["expected"]["sections"]);
    sections.insert("full_text", text.into());
    if SectionSplitter.get_references_text(&sections)
        != case["expected"]["phase_inputs"]["citation_references"]
    {
        failures.push(format!("{name}: references"));
    }
    check_visual(case, text, failures);
}

fn check_visual(case: &Value, text: &str, failures: &mut Vec<String>) {
    let name = case["name"].as_str().unwrap_or("?");
    for run in case
        .get("visual")
        .or(case.get("runs"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let got = select_visual_source(&run["plan"], text, run["limit"].as_u64().unwrap() as usize);
        if got != run["expected"] {
            eprintln!(
                "{name}: visual {}\n  rust: {got}\n  py:   {}",
                run["plan"], run["expected"]
            );
            failures.push(format!("{name}: visual {}", run["plan"]));
        }
    }
}

#[test]
fn synthetic_cases_match_python() {
    let fixture = load(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/document_context/synthetic-v1.json"),
    );
    let mut failures = Vec::new();
    let cases = fixture["cases"].as_array().unwrap();
    let mut split_differs = Vec::new();
    for case in cases {
        let text = case["full_text"].as_str().unwrap();
        check_case(case, text, &mut failures);
        if SectionSplitter.split(text).to_json() != case["expected"]["sections"] {
            split_differs.push(case["name"].as_str().unwrap());
        }
    }
    // Python also starts a section at a line of a paragraph that has the section word.
    assert_eq!(
        split_differs,
        [
            "numbered_refs",
            "few_refs_markdown_heading",
            "spanning_and_long_lines",
            "tail_trim",
            "materials_double_match"
        ]
    );
    let visual_cases = fixture["visual_cases"].as_array().unwrap();
    for case in visual_cases {
        check_visual(case, case["full_text"].as_str().unwrap(), &mut failures);
    }
    for c in fixture["coverage"].as_array().unwrap() {
        let got = input_coverage(
            c["text"].as_str().unwrap(),
            c["pdf_sha256"].as_str(),
            c["text_limit"].as_i64(),
        );
        if got != c["expected"] {
            failures.push(format!("coverage {got}"));
        }
    }
    for c in fixture["signatures"].as_array().unwrap() {
        let got = source_signature(
            c["text"].as_str().unwrap(),
            c["pdf_sha256"].as_str(),
            c["detail"].as_str().unwrap(),
        );
        if got != c["expected"] {
            failures.push(format!("signature {got}"));
        }
    }
    assert!(
        cases.len() >= 19 && !visual_cases.is_empty(),
        "fixture has too few cases"
    );
    assert!(failures.is_empty(), "mismatches: {failures:?}");
}

#[test]
fn only_headings_start_a_section() {
    // Line breaks as the PDF parser returns them.
    let text = "A Paper Title\n\
        Abstract: Uplink links remain a problem, with the\n\
        wavefront error often not being available.\n\
        We present a method that uses the downlink\n\
        beam. Our analysis\n\
        Results show a small error.\n\
        1. Introduction\nIntro text.\n\
        III. SIMULATION RESULTS AND ANALYSIS\nResult text.\n\
        5. Conclusion\nWe have described a novel method,\nand a summary of it.\n\
        References\n[1] A. Kim, Analysis of beams, 2020.\n";
    let sections = SectionSplitter.split(text);
    assert_eq!(
        sections.get("abstract").unwrap(),
        "Uplink links remain a problem, with the\nwavefront error often not being available.\n\
         We present a method that uses the downlink\nbeam. Our analysis\nResults show a small error."
    );
    assert_eq!(sections.get("introduction").unwrap(), "Intro text.");
    assert_eq!(sections.get("results").unwrap(), "Result text.");
    assert_eq!(
        sections.get("conclusion").unwrap(),
        "We have described a novel method,\nand a summary of it."
    );
    assert_eq!(sections.get("method"), None);

    let starts = |line: &str, kind: &str| {
        let text = format!("Introduction\nIntro.\n{line}\nBody.");
        SectionSplitter.split(&text).get(kind).map(str::to_owned)
    };
    for (line, kind) in [
        ("2. Materials and Methods", "method"),
        ("2 Experimental methods", "method"),
        ("## **METHODS**", "method"),
        ("1 | METHOD", "method"),
        ("■ RESULTS", "results"),
        ("Results and discussion", "results_discussion"),
        ("Discussion and conclusions", "conclusion"),
        ("Conclusions.", "conclusion"),
        ("6. Conclusion and Future Work", "conclusion"),
        ("Related Work", "background"),
    ] {
        assert_eq!(
            starts(line, kind).as_deref().map(str::trim),
            Some("Body."),
            "{line}"
        );
    }
    for (line, body) in [
        ("Abstract—We show", "We show\nBody."),
        ("ABSTRACT Free-space optics", "Free-space optics\nBody."),
        ("**Abstract:** We show", "We show\nBody."),
    ] {
        assert_eq!(starts(line, "abstract").as_deref(), Some(body), "{line}");
    }
    for line in [
        "method that uses successive measurements",
        "The results are shown in Fig. 3.",
        "Results of this are good, and",
        "Our method",
        "[2] Analysis of beams",
        "Y. Yang, “Performance analysis for relay",
        "Satellite Observation",
        "Methods Guidance",
    ] {
        for kind in ["method", "results", "discussion"] {
            assert_eq!(starts(line, kind), None, "{line}");
        }
    }
}

#[test]
#[ignore = "Requires the local M1 corpus oracle"]
fn corpus_cases_match_python() {
    let path = std::env::var_os("SASOO_M1_CORPUS_ORACLE")
        .expect("set SASOO_M1_CORPUS_ORACLE to the corpus oracle JSON");
    let oracle = load(&PathBuf::from(path));
    let mut failures = Vec::new();
    let cases = oracle["cases"].as_array().unwrap();
    for case in cases {
        let bytes = std::fs::read(case["full_text_path"].as_str().unwrap()).unwrap();
        let sha: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            sha,
            case["sha256"].as_str().unwrap(),
            "{} changed since the oracle ran",
            case["name"]
        );
        check_case(case, std::str::from_utf8(&bytes).unwrap(), &mut failures);
    }
    assert!(!cases.is_empty());
    assert!(failures.is_empty(), "mismatches: {failures:?}");
    eprintln!("corpus: {} cases match", cases.len());
}
