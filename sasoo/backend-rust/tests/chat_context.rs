use sasoo_backend::analysis::{
    chat_context::{Phase, PhaseState, assemble_context},
    chat_retrieval::Document,
    selection_context::Selection,
};

#[test]
fn sends_excerpts_and_snapshots_metadata_and_analysis_version() {
    let document = Document {
        parser_version: "v1".into(),
        full_text: "--- Page 1 ---\n\nTable 1 Shows clear results from three benchmark models."
            .into(),
    };
    let pages = vec!["Table 1 Shows clear results from three benchmark models.".into()];
    let phases = vec![
        Phase {
            name: "citation".into(),
            result_id: Some(17),
            state: PhaseState::Completed,
            text: "Analysis was completed.".into(),
        },
        Phase {
            name: "recipe".into(),
            result_id: Some(18),
            state: PhaseState::Partial,
            text: "DO NOT USE".into(),
        },
    ];
    let selection = Some(Selection {
        text: "clear results from three benchmark models".into(),
        page: 1,
        end_page: 1,
    });
    let context = assemble_context(
        &document,
        "Table 1 citation",
        Some(&pages),
        selection,
        &phases,
    )
    .unwrap();
    assert!(context.model_material.contains("clear results"));
    assert!(!context.model_material.contains("DO NOT USE"));
    let snapshot = serde_json::to_string(&context.sources).unwrap();
    assert!(!snapshot.contains("clear results"));
    assert!(!snapshot.contains("Analysis was completed."));
    assert!(snapshot.contains("17"));
    assert!(!snapshot.contains("DO NOT USE"));
    assert_eq!(context.phase_states["recipe"], "partial");
}
#[test]
fn unavailable_pdf_and_failed_phase_are_explicit() {
    let document = Document {
        parser_version: "v1".into(),
        full_text: "--- Page 2 ---\n\nTable 2 Valid sample with sufficient words here.".into(),
    };
    let phase = Phase {
        name: "citation".into(),
        result_id: Some(8),
        state: PhaseState::Error,
        text: "wrong".into(),
    };
    let ctx = assemble_context(&document, "Table 2", None, None, &[phase]).unwrap();
    assert!(
        ctx.sources
            .iter()
            .any(|s| s["key"] == "retrieved" && s["page"].is_null())
    );
    assert_eq!(ctx.phase_states["citation"], "error");
    assert!(!ctx.model_material.contains("wrong"));
}

#[test]
fn unrelated_completed_phase_is_not_sent_but_remains_completed() {
    let document = Document {
        parser_version: "v1".into(),
        full_text: "--- Page 1 ---\n\nTable 1 Clear results on several sample models.".into(),
    };
    let phase = Phase {
        name: "citation".into(),
        result_id: Some(11),
        state: PhaseState::Completed,
        text: "bibliography data".into(),
    };
    let result = assemble_context(&document, "Explain Table 1", None, None, &[phase]).unwrap();
    assert_eq!(result.phase_states["citation"], "completed");
    assert!(!result.model_material.contains("bibliography data"));
    assert!(!result.sources.iter().any(|s| s["result_id"] == 11));
}

fn retrieved(doc: &Document, question: &str, pages: &[String]) -> Vec<serde_json::Value> {
    let context = assemble_context(doc, question, Some(pages), None, &[]).unwrap();
    let material: Vec<serde_json::Value> = serde_json::from_str(&context.model_material).unwrap();
    material
        .into_iter()
        .filter(|row| row["key"] == "retrieved")
        .collect()
}

#[test]
fn korean_query_finds_english_paper_and_confirmed_selection_supplies_query_context() {
    let pages = vec![
        "The infrared wavelength was tuned during calibration.".into(),
        "Both loss objectives have identical gradients for all model parameters.".into(),
    ];
    let doc = Document {
        parser_version: "v3".into(),
        full_text: format!("--- Page 1 ---\n{}\n--- Page 2 ---\n{}", pages[0], pages[1]),
    };
    let result = retrieved(&doc, "두 목적 함수의 기울기가 동일한 이유는?", &pages);
    assert_eq!(result[0]["page"], 2);
    let context = assemble_context(
        &doc,
        "이 문장이 무슨 뜻이야?",
        Some(&pages),
        Some(Selection {
            text: "loss objectives have identical gradients".into(),
            page: 2,
            end_page: 2,
        }),
        &[],
    )
    .unwrap();
    assert_eq!(context.sources[0]["page"], 2);
    assert_eq!(context.sources[1]["page"], 2);
    assert!(
        !serde_json::to_string(&context.sources)
            .unwrap()
            .contains("identical gradients")
    );
}

#[test]
fn caption_takes_priority_and_table_preserves_header_row_value_and_units() {
    let pages=vec!["Table 2 shows the experiment.\nFigure 30. Wrong number".into(),
        "Table 2. Link budget\n\n| Link | Power (mW) | Mass (kg) |\n|---|---|---|\n| Optical | 10.5 | 0.9 |\n| RF | 20 | 2.1 |\n\nFig. 3: Beam divergence at the receiver.".into()];
    let doc = Document {
        parser_version: "v3".into(),
        full_text: format!("--- Page 1 ---\n{}\n--- Page 2 ---\n{}", pages[0], pages[1]),
    };
    let table = retrieved(&doc, "표 2에서 Optical 행의 전력과 질량은?", &pages);
    assert_eq!(table.len(), 1);
    assert_eq!(table[0]["page"], 2);
    let evidence = table[0]["excerpt"].as_str().unwrap();
    assert!(
        evidence.contains("Power (mW) | Mass (kg)") && evidence.contains("Optical | 10.5 | 0.9")
    );
    let figure = retrieved(&doc, "그림 3 설명해 줘", &pages);
    assert_eq!(figure[0]["page"], 2);
    assert!(retrieved(&doc, "표 20", &pages).is_empty());
    let mut wrong = pages.clone();
    wrong[1] = wrong[1].replace("mW", "MW");
    assert!(retrieved(&doc, "표 2", &wrong)[0]["page"].is_null());
    wrong[1] = pages[1].replace("20 | 2.1", "2 | 02.1");
    assert!(retrieved(&doc, "표 2", &wrong)[0]["page"].is_null());
}

#[test]
#[ignore = "Needs hash-matched local P01/P06/P09 native extraction and independent physical pages"]
fn local_three_paper_english_evidence() {
    let root = std::path::PathBuf::from(std::env::var("SASOO_D_EVIDENCE").unwrap());
    let baseline: serde_json::Value = serde_json::from_str(include_str!(
        "../../../docs/validation/rust-backend/remaining-work-20261117/task-c/HASHES.json"
    ))
    .unwrap();
    for (id, question, page, needles) in [
        (
            1,
            "표 I에서 GEO-LEO 광학 링크 전력과 RF 전력 비교",
            3,
            vec!["Link Optical RF", "GEO-LEO", "Power 93.8 W (1.0) 213.9 W"],
        ),
        (
            6,
            "표 1에서 CIFAR-10의 FM w/ OT 행의 FID 수치는?",
            8,
            vec!["CIFAR-10", "NLL↓ FID↓ NFE↓", "FM w/ OT 2.99 6.35 142"],
        ),
        (
            9,
            "표 2의 풍속과 단위, 선행각 값은?",
            5,
            vec![
                "Parameter (units) Symbol Values",
                "speeds (m/s) (20, 45), (20, 60)",
                "PAA 2.2, 5.4, 10.8",
            ],
        ),
        (
            6,
            "그림 6에서 잡음 제거 경로를 비교해줘",
            8,
            vec!["Figure 6: Sample paths"],
        ),
        (
            6,
            "두 목적함수의 기울기가 동일한 이유는?",
            4,
            vec!["identical gradients"],
        ),
        (
            1,
            "그림 3에서 빔 발산을 비교해줘",
            3,
            vec!["Comparison of optical and RF beam divergence"],
        ),
    ] {
        let folder = root.join(id.to_string());
        let receipt: serde_json::Value =
            serde_json::from_slice(&std::fs::read(folder.join("receipt.json")).unwrap()).unwrap();
        assert_eq!(
            receipt["source_sha256"],
            baseline["papers"][id as usize - 1]["pdf_sha256"]
        );
        let doc = Document {
            parser_version: "v3".into(),
            full_text: std::fs::read_to_string(folder.join("full-text.txt")).unwrap(),
        };
        let pages: Vec<String> =
            serde_json::from_slice(&std::fs::read(folder.join("physical.json")).unwrap()).unwrap();
        if id == 6 && page == 4 {
            for selected_page in [4, 5] {
                let selection = Selection {
                    text: "objectives have identical gradients".into(),
                    page: selected_page,
                    end_page: selected_page,
                };
                let selected = assemble_context(
                    &doc,
                    "이 구절이 무슨 뜻이야?",
                    Some(&pages),
                    Some(selection),
                    &[],
                )
                .unwrap();
                assert_eq!(
                    selected.sources[0]["page"].as_u64(),
                    (selected_page == 4).then_some(4)
                );
                assert_eq!(
                    selected.model_material.contains("CFM (equation 9)"),
                    selected_page == 4
                );
            }
        }
        let results = retrieved(&doc, question, &pages);
        let page_ids = results
            .iter()
            .map(|r| r["page"].clone())
            .collect::<Vec<_>>();
        assert!(
            results.iter().any(|r| r["page"] == page
                && needles
                    .iter()
                    .all(|s| r["excerpt"].as_str().unwrap().contains(s))),
            "P{id} {question} {page_ids:?}"
        );
    }
}
