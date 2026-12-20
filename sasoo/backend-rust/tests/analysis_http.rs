use sasoo_backend::{
    analysis::config::{ConfigInput, FrozenAgent, PdfIdentity, resolve_config},
    http::{ApiState, analysis::AnalysisService, build_analysis_router},
    runtime::{
        accept::{AcceptInput, PdfPreparationReceipt},
        publish::{AnalysisPublisher, AnalysisReader, ArtifactProvenance, ArtifactValidator},
    },
    storage::{
        db::{DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{
        AttemptId, CommitScope, ExecutionId, Generation, KeyEpoch, PaperEpoch, PaperId, ProviderId,
        SecretRef, StageVerdict,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};
use tempfile::TempDir;
struct Valid;
impl ArtifactValidator for Valid {
    fn validate(&self, _: &Value) -> StageVerdict {
        StageVerdict::Valid
    }
}

struct Partial;
impl ArtifactValidator for Partial {
    fn validate(&self, _: &Value) -> StageVerdict {
        StageVerdict::Partial {
            reason: "transport".into(),
        }
    }
}

fn config_input() -> ConfigInput {
    let agent = "# photon\n합성 원문".to_string();
    let hash = Sha256::digest(agent.as_bytes()).into();
    ConfigInput {
        schema_version: 1,
        provider_roles: BTreeMap::from([
            ("screening".into(), ProviderId::OpenAi),
            ("image".into(), ProviderId::OpenAi),
        ]),
        models: BTreeMap::from([
            ("screening".into(), "frozen-text-model".into()),
            ("image".into(), "frozen-image-model".into()),
        ]),
        efforts: BTreeMap::from([
            ("screening".into(), Some("high".into())),
            ("image".into(), None),
        ]),
        prompt_schema_hashes: BTreeMap::from([
            ("screening-prompt".into(), [2; 32]),
            ("screening-schema".into(), [3; 32]),
        ]),
        raw_agent_hash: None,
        frozen_agent_catalog: vec![FrozenAgent {
            name: "photon".into(),
            enabled: true,
            keywords: vec!["광학".into()],
            raw_md: agent,
            sha256: hash,
        }],
        agent_selection_policy_version: "legacy-policy-v1".into(),
        profile: json!({"role":"연구자","preferences":{"b":2,"a":1}}),
        focus: json!({"question":"검증"}),
        pdf_identity: PdfIdentity {
            source_sha256: [7; 32],
            engine: "legacy-explicit".into(),
            engine_revision: "fixture-v1".into(),
            options_hash: [8; 32],
        },
        limits: BTreeMap::from([("max_output_tokens".into(), 8192)]),
        cache_version: "legacy-v1".into(),
        secret_refs: vec![SecretRef {
            provider: ProviderId::OpenAi,
            epoch: KeyEpoch(4),
        }],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn isolated_loopback_accepts_once_and_reads_verified_results() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    std::fs::create_dir(root.join("library")).unwrap();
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
    conn.execute(
        "INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','one','completed')",
        [],
    )
    .unwrap();
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    db.blocking_call(|c| {
        c.execute(
            "INSERT INTO runtime_credential_epochs(provider,epoch) VALUES('openai',4)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO settings(key,value) VALUES('openai_api_key','enc:v1:synthetic')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256) VALUES(1,3,?1)",
            [vec![7u8; 32]],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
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
    let pub_db = open_db(&paths, DbAccess::Worker).unwrap();
    let instance = uuid::Uuid::new_v4();
    let publisher =
        AnalysisPublisher::open(pub_db, root.join("artifacts"), owner, instance).unwrap();
    let reader_db = open_db(&paths, DbAccess::ReadOnly).unwrap();
    let reader = AnalysisReader::open(reader_db, root.join("artifacts")).unwrap();
    let config = resolve_config(&config_input()).unwrap();
    let config_hash = config.sha256();
    let service = AnalysisService::new(
        db.clone(),
        reader,
        Arc::new(move |paper_id| {
            Ok(AcceptInput {
                paper_id,
                pdf_receipt: PdfPreparationReceipt {
                    paper_id,
                    paper_epoch: PaperEpoch(3),
                    source_sha256: [7; 32],
                    extraction_version: "fixture-v1".into(),
                    ready: true,
                },
                config: config.clone(),
                settings_revision: 0,
            })
        }),
    )
    .unwrap();
    let state = ApiState {
        api_token: Some("fixture-token".into()),
        shutdown_token: None,
        production: false,
        library_path: root.join("library"),
        shutdown_signal: None,
        library: None,
        paper_service: None,
        #[cfg(feature = "pdf-xberg-native")]
        pdf_candidate: None,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, build_analysis_router(state, Arc::new(service)))
            .await
            .unwrap()
    });
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/api/analysis/1");
    let request = |suffix: &str| {
        client
            .post(format!("{url}/{suffix}"))
            .bearer_auth("fixture-token")
    };
    let accepted = request("run").send().await.unwrap();
    assert_eq!(accepted.status(), 202);
    let body: Value = accepted.json().await.unwrap();
    assert_eq!(body["status"], "started");
    assert_eq!(request("run").send().await.unwrap().status(), 409);
    let status: Value = client
        .get(format!("{url}/status"))
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["overall_status"], "running");
    assert_eq!(status["runtime_state"], "queued");
    assert_eq!(status["progress_pct"], 0.0);
    let results: Value = client
        .get(format!("{url}/results"))
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(results["screening"].is_null());
    assert_eq!(results["status"]["runtime_state"], "queued");
    // Set a synthetic claimed attempt so the real publisher can exercise its fence.
    let execution = uuid::Uuid::parse_str(body["execution_id"].as_str().unwrap()).unwrap();
    let attempt = uuid::Uuid::new_v4();
    let scope = CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(execution),
        attempt_id: AttemptId(attempt),
        generation: Generation(1),
    };
    db.blocking_call(move |c| {
        c.execute("UPDATE runtime_executions SET state='running', current_attempt_id=?1, generation=1 WHERE execution_id=?2", rusqlite::params![attempt.to_string(),execution.to_string()]).unwrap();
        c.execute("UPDATE analysis_runs SET status='running',generation=1,pid=?1 WHERE paper_id=1", [std::process::id()]).unwrap();
        c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) SELECT ?1,?2,1,1,'running','fixture','fixture',json_object('owner_id',owner_id,'pid',?3,'instance_id',?4),1 FROM runtime_server_state WHERE singleton=1", rusqlite::params![attempt.to_string(),execution.to_string(),std::process::id(),instance.to_string()]).unwrap();
        Ok(())
    }).unwrap();
    let row = json!({"phase":"screening","result":"{\"domain\":\"synthetic\"}","tokens_in":2,"tokens_out":3,"cost_usd":0.0});
    let bytes = serde_json::to_vec(&row).unwrap();
    let staged = publisher
        .stage_artifact(
            &scope,
            "analysis/screening",
            &bytes,
            ArtifactProvenance {
                source_sha256: [7; 32],
                config_sha256: config_hash,
                text_sha256: [8; 32],
                input_sha256: [9; 32],
            },
            &Valid,
        )
        .unwrap();
    let version = publisher.publish_checkpoint(&staged, &Valid).unwrap();
    // A seeded pointer models a previously published result for the HTTP reader test.
    db.blocking_call(move |c| { c.execute("INSERT INTO runtime_latest(paper_id,resource_key,version_id) VALUES(1,'analysis/screening',?1)", [version.0.to_string()]).unwrap(); Ok(()) }).unwrap();
    let results: Value = client
        .get(format!("{url}/results"))
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(results["screening"]["domain"], "synthetic");
    assert_eq!(results["status"]["progress_pct"], 12.5);
    // Multiple versions of the same stage must contribute once.
    publisher
        .publish_checkpoint(
            &publisher
                .stage_artifact(
                    &scope,
                    "analysis/screening",
                    &bytes,
                    ArtifactProvenance {
                        source_sha256: [7; 32],
                        config_sha256: config_hash,
                        text_sha256: [8; 32],
                        input_sha256: [11; 32],
                    },
                    &Valid,
                )
                .unwrap(),
            &Valid,
        )
        .unwrap();
    for (phase, input, output, cost) in [("synthesis", 5, 7, 0.5), ("review_map", 11, 13, 0.25)] {
        let row = json!({"phase":phase,"result":"{}","tokens_in":input,"tokens_out":output,"cost_usd":cost});
        let staged = publisher
            .stage_artifact(
                &scope,
                &format!("analysis/{phase}"),
                &serde_json::to_vec(&row).unwrap(),
                ArtifactProvenance {
                    source_sha256: [7; 32],
                    config_sha256: config_hash,
                    text_sha256: [8; 32],
                    input_sha256: [12; 32],
                },
                &Valid,
            )
            .unwrap();
        publisher.publish_checkpoint(&staged, &Valid).unwrap();
    }
    let status_url = format!("{url}/status");
    let status: Value = client
        .get(&status_url)
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["total_tokens_in"], 18);
    assert_eq!(status["total_tokens_out"], 23);
    assert_eq!(status["total_cost_usd"], 0.75);
    assert_eq!(status["usage_unknown"], false);
    let partial_usage = json!({"phase":"review_map","result":"{}","tokens_in":11,"tokens_out":13,"cost_usd":0.25,"usage_complete":false});
    let staged = publisher
        .stage_artifact(
            &scope,
            "analysis/review_map",
            &serde_json::to_vec(&partial_usage).unwrap(),
            ArtifactProvenance {
                source_sha256: [7; 32],
                config_sha256: config_hash,
                text_sha256: [8; 32],
                input_sha256: [13; 32],
            },
            &Valid,
        )
        .unwrap();
    publisher.publish_checkpoint(&staged, &Valid).unwrap();
    let status: Value = client
        .get(&status_url)
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["usage_unknown"], true);
    assert!(status["total_cost_usd"].is_null());
    let complete_usage =
        json!({"phase":"review_map","result":"{}","tokens_in":11,"tokens_out":13,"cost_usd":0.25});
    let staged = publisher
        .stage_artifact(
            &scope,
            "analysis/review_map",
            &serde_json::to_vec(&complete_usage).unwrap(),
            ArtifactProvenance {
                source_sha256: [7; 32],
                config_sha256: config_hash,
                text_sha256: [8; 32],
                input_sha256: [14; 32],
            },
            &Valid,
        )
        .unwrap();
    publisher.publish_checkpoint(&staged, &Valid).unwrap();
    db.blocking_call(|c| { c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,state,spec_json) VALUES('other-usage',2,'other-execution','outcome_unknown','{}')", []).unwrap(); Ok(()) }).unwrap();
    let status: Value = client
        .get(&status_url)
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["usage_unknown"], false);
    let execution_id = scope.execution_id.0.to_string();
    db.blocking_call(move |c| { c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,state,spec_json) VALUES('usage-test',1,?1,'dispatched','{}')", [execution_id]).unwrap(); Ok(()) }).unwrap();
    let status: Value = client
        .get(&status_url)
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["usage_unknown"], true);
    assert!(status["total_cost_usd"].is_null());
    assert!(status["total_tokens_in"].is_null());
    assert!(status["total_tokens_out"].is_null());
    db.blocking_call(|c| { c.execute("UPDATE runtime_requests SET state='settled',terminal='complete' WHERE request_id='usage-test'", []).unwrap(); c.execute("INSERT INTO runtime_usage_events(event_id,request_id,event_hash,payload_json,usage_state,received_at_ms) VALUES('usage-event','usage-test','hash','{}','reported',1)", []).unwrap(); Ok(()) }).unwrap();
    let status: Value = client
        .get(&status_url)
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["usage_unknown"], true);
    assert!(status["total_cost_usd"].is_null());
    for state in ["unknown", "conflicting"] {
        db.blocking_call(move |c| {
            c.execute(
                "UPDATE runtime_usage_events SET usage_state=?1 WHERE request_id='usage-test'",
                [state],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        let status: Value = client
            .get(&status_url)
            .bearer_auth("fixture-token")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["usage_unknown"], true, "{state}");
    }
    db.blocking_call(|c| {
        c.execute(
            "UPDATE runtime_usage_events SET usage_state='reported' WHERE request_id='usage-test'",
            [],
        )
        .unwrap();
        c.execute(
            "UPDATE runtime_requests SET state='outcome_unknown' WHERE request_id='usage-test'",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let status: Value = client
        .get(&status_url)
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["usage_unknown"], true);
    let failure = json!({"phase":"synthesis","model_used":"system","result":"{\"error\":\"synthetic transport failure\"}","tokens_in":null,"tokens_out":null,"cost_usd":null,"interaction_id":null});
    let staged_error = publisher
        .stage_artifact(
            &scope,
            "analysis/synthesis",
            &serde_json::to_vec(&failure).unwrap(),
            ArtifactProvenance {
                source_sha256: [7; 32],
                config_sha256: config_hash,
                text_sha256: [8; 32],
                input_sha256: [10; 32],
            },
            &Partial,
        )
        .unwrap();
    publisher
        .publish_synthesis_transport_error(&staged_error, &Partial)
        .unwrap();
    let results: Value = client
        .get(format!("{url}/results"))
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        results["current_results"]["synthesis"]["error"],
        "synthetic transport failure"
    );
    assert_eq!(results["screening"]["domain"], "synthetic");
    assert_eq!(results["status"]["completion_checks"][5]["status"], "error");
    assert!(results["status"]["total_tokens_in"].is_null());
    assert!(results["status"]["total_tokens_out"].is_null());
    assert!(results["status"]["total_cost_usd"].is_null());
    assert_eq!(results["status"]["usage_unknown"], true);
    std::fs::write(
        root.join(format!("artifacts/results/{}.json", version.0)),
        b"tampered",
    )
    .unwrap();
    assert_eq!(
        client
            .get(format!("{url}/results"))
            .bearer_auth("fixture-token")
            .send()
            .await
            .unwrap()
            .status(),
        503
    );
    server.abort();
}

#[path = "support/synthetic_replay.rs"]
mod synthetic_replay;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_to_real_replay_worker_and_back() {
    use sasoo_backend::runtime::supervisor::{QueuePolicy, claim_next, spawn_replay_claim};
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    std::fs::create_dir(root.join("library")).unwrap();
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
    conn.execute(
        "INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','one','completed')",
        [],
    )
    .unwrap();
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let config = synthetic_replay::config();
    let source = config.snapshot().pdf_identity.source_sha256;
    db.blocking_call(move |c| {
        c.execute(
            "INSERT INTO runtime_credential_epochs(provider,epoch) VALUES('openai',0)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO settings(key,value) VALUES('openai_api_key','enc:v1:synthetic')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256) VALUES(1,3,?1)",
            [source.as_slice()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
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
    let publisher = AnalysisPublisher::open(
        open_db(&paths, DbAccess::Worker).unwrap(),
        root.join("analysis-artifacts"),
        owner,
        uuid::Uuid::new_v4(),
    )
    .unwrap();
    drop(publisher);
    let reader = AnalysisReader::open(
        open_db(&paths, DbAccess::ReadOnly).unwrap(),
        root.join("analysis-artifacts"),
    )
    .unwrap();
    let previous_version = uuid::Uuid::new_v4();
    let previous_path = format!("results/{previous_version}.json");
    let previous_bytes = serde_json::to_vec(
        &json!({"phase":"screening","result":"{\"summary\":\"Previous success\"}"}),
    )
    .unwrap();
    let previous_hash = Sha256::digest(&previous_bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    std::fs::write(
        root.join("analysis-artifacts").join(&previous_path),
        &previous_bytes,
    )
    .unwrap();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO runtime_artifact_versions(version_id,paper_id,execution_id,resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms) VALUES(?1,1,'previous-execution','analysis/screening',?2,?3,'ready','{\"verdict\":\"Valid\",\"publication\":\"latest\"}',1)", rusqlite::params![previous_version.to_string(),previous_hash,previous_path]).unwrap();
        c.execute("INSERT INTO runtime_latest(paper_id,resource_key,version_id) VALUES(1,'analysis/screening',?1)",[previous_version.to_string()]).unwrap();
        Ok(())
    }).unwrap();
    let prepared_config = config.clone();
    let service = AnalysisService::new(
        db.clone(),
        reader,
        Arc::new(move |paper_id| {
            Ok(AcceptInput {
                paper_id,
                pdf_receipt: PdfPreparationReceipt {
                    paper_id,
                    paper_epoch: PaperEpoch(3),
                    source_sha256: source,
                    extraction_version: "fixture-v1".into(),
                    ready: true,
                },
                config: prepared_config.clone(),
                settings_revision: 0,
            })
        }),
    )
    .unwrap();
    let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
    let finished_tx = Arc::new(std::sync::Mutex::new(Some(finished_tx)));
    let worker_db = db.clone();
    let worker_root = root.clone();
    let worker_config = config.clone();
    let supervisor = Arc::new(
        move |accepted: sasoo_backend::runtime::accept::AcceptedRun| {
            let db = worker_db.clone();
            let root = worker_root.clone();
            let config = worker_config.clone();
            let finished_tx = finished_tx.clone();
            Box::pin(async move {
                let policy = QueuePolicy {
                    max_active: 1,
                    max_attempts: 3,
                    backoff_ms: 100,
                    lease_ms: 30_000,
                    boot_id: "fixture-boot".into(),
                };
                let lease = claim_next(&db, 1_000, &policy).await.unwrap().unwrap();
                assert_eq!(lease.scope.execution_id, accepted.execution_id);
                synthetic_replay::prepare(&root, lease.scope.clone(), config).await;
                let mut child = spawn_replay_claim(
                    &db,
                    &lease,
                    std::path::Path::new(env!("CARGO_BIN_EXE_sasoo-backend")),
                )
                .await
                .unwrap();
                let owner_stdin = child.stdin.take().unwrap();
                let (status, stderr) = tokio::task::spawn_blocking(move || {
                    let status = child.wait().unwrap();
                    drop(owner_stdin);
                    let mut stderr = String::new();
                    use std::io::Read;
                    child
                        .stderr
                        .take()
                        .unwrap()
                        .read_to_string(&mut stderr)
                        .unwrap();
                    (status, stderr)
                })
                .await
                .unwrap();
                finished_tx
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send((status, stderr))
                    .unwrap();
            }) as sasoo_backend::providers::transport::BoxFuture<'static, ()>
        },
    );
    let service = service.with_supervisor(supervisor);
    let state = ApiState {
        api_token: Some("fixture-token".into()),
        shutdown_token: None,
        production: false,
        library_path: root.join("library"),
        shutdown_signal: None,
        library: None,
        paper_service: None,
        #[cfg(feature = "pdf-xberg-native")]
        pdf_candidate: None,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, build_analysis_router(state, Arc::new(service)))
            .await
            .unwrap()
    });
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/api/analysis/1");
    let response = client
        .post(format!("{url}/run"))
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let accepted: Value = response.json().await.unwrap();
    assert!(accepted["execution_id"].is_string());
    let (status, stderr) = tokio::time::timeout(std::time::Duration::from_secs(10), finished_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "replay child failed: {status}: {stderr}");
    let response = client
        .get(format!("{url}/results"))
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let result: Value = response.json().await.unwrap();
    assert_eq!(result["status"]["runtime_state"], "partial");
    assert_eq!(result["screening"]["summary"], "Previous success");
    assert_eq!(
        result["previous_results"]["screening"]["summary"],
        "Previous success"
    );
    assert_eq!(
        result["current_results"]["screening"]["summary"],
        "Synthetic test."
    );
    assert_eq!(result["current_results"]["recipe"]["skipped"], true);
    assert_eq!(result["current_results"]["deep_dive"]["skipped"], true);
    server.abort();
}
