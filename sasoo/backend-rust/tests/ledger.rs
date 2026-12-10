use sasoo_backend::{
    analysis::pricing::KnownUsage,
    error::SasooError,
    providers::types::{
        NewRequestSpec, ProviderInput, ProviderOutcome, RequestOutcome, UsageState,
    },
    runtime::ledger::Ledger,
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{
        AttemptId, CommitScope, ExecutionId, Generation, LocalRequestId, PaperId, ProviderId,
        PublicationScope,
    },
};
use tempfile::TempDir;
use uuid::Uuid;

struct Fixture {
    _dir: TempDir,
    db: Db,
    ledger: Ledger,
    scope: PublicationScope,
}

fn fixture() -> Fixture {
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
        default_library_root: root.join("library"),
        library_root: root.join("library"),
        library_search_roots: vec![root.join("library")],
        owner_lock_path: root.join("owner.lock"),
    };
    let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before-runtime.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let ledger = Ledger::open(db.clone(), root.join("ledger-spool")).unwrap();
    let scope = PublicationScope::Analysis(CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(Uuid::new_v4()),
        attempt_id: AttemptId(Uuid::new_v4()),
        generation: Generation(3),
    });
    Fixture {
        _dir: dir,
        db,
        ledger,
        scope,
    }
}

fn spec() -> NewRequestSpec {
    NewRequestSpec {
        provider: ProviderId::OpenAi,
        single_attempt: false,
        model: "gpt-fixture".into(),
        input: ProviderInput { parts: vec![] },
        instructions: Some("system".into()),
        schema: None,
        strict_schema: false,
        effort: Some("low".into()),
        previous_id: None,
        store: false,
        max_output_tokens: None,
        service_tier: None,
        source_identity: None,
    }
}

fn outcome(text: &str, terminal: RequestOutcome, usage: UsageState) -> ProviderOutcome {
    ProviderOutcome {
        remote_id: Some("resp_1".into()),
        terminal,
        content: Some(serde_json::json!({"text": text})),
        usage,
        raw_response: br#"{"id":"resp_1"}"#.to_vec(),
        received_at: 1_000,
    }
}

fn known(tokens_in: u64, tokens_out: u64) -> UsageState {
    UsageState::Known(KnownUsage {
        tokens_in,
        tokens_out,
        tokens_cached: None,
        tokens_cache_write: None,
    })
}

fn row(db: &Db, id: LocalRequestId) -> (String, Option<String>, Option<String>, i64) {
    let request = id.0.to_string();
    db.blocking_call(move |conn| {
        Ok(conn
            .query_row(
                "SELECT state,terminal,remote_id,(SELECT COUNT(*) FROM runtime_usage_events e WHERE e.request_id=r.request_id) FROM runtime_requests r WHERE request_id=?1",
                [request],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap())
    })
    .unwrap()
}

fn set_state(db: &Db, id: LocalRequestId, state: &'static str) {
    let request = id.0.to_string();
    db.blocking_call(move |conn| {
        conn.execute(
            "UPDATE runtime_requests SET state=?1 WHERE request_id=?2",
            [state, request.as_str()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
}

#[test]
fn prepare_issues_one_id_and_stores_scope_columns() {
    let f = fixture();
    let a = f.ledger.prepare_request(&f.scope, spec()).unwrap();
    let b = f.ledger.prepare_request(&f.scope, spec()).unwrap();
    assert_ne!(a.spec.id, b.spec.id);
    assert_eq!(a.spec.new.model, "gpt-fixture");
    let request = a.spec.id.0.to_string();
    let (paper, generation, state, spec_json): (i64, i64, String, String) = f
        .db
        .blocking_call(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT paper_id,generation,state,spec_json FROM runtime_requests WHERE request_id=?1",
                    [request],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap())
        })
        .unwrap();
    assert_eq!((paper, generation, state.as_str()), (1, 3, "prepared"));
    assert!(spec_json.contains("\"gpt-fixture\""));
}

#[test]
fn dispatch_is_granted_once() {
    let f = fixture();
    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(id).unwrap();
    assert!(matches!(
        f.ledger.mark_dispatched(id),
        Err(SasooError::Conflict(_))
    ));
    assert!(matches!(
        f.ledger.mark_dispatched(LocalRequestId(Uuid::new_v4())),
        Err(SasooError::NotFound(_))
    ));
}

#[test]
fn outcome_before_dispatch_is_rejected_without_spool() {
    let f = fixture();
    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    let err = f
        .ledger
        .append_outcome(id, &outcome("a", RequestOutcome::Completed, known(1, 2)))
        .unwrap_err();
    assert!(matches!(err, SasooError::Incomplete(_)));
    assert_eq!(std::fs::read_dir(f.ledger.spool_root()).unwrap().count(), 0);
}

#[test]
fn identical_outcome_is_idempotent_and_settles() {
    let f = fixture();
    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(id).unwrap();
    let o = outcome("a", RequestOutcome::Completed, known(0, 0));
    f.ledger.append_outcome(id, &o).unwrap();
    let mut later = o.clone();
    later.received_at = 9_999;
    f.ledger.append_outcome(id, &later).unwrap();
    assert_eq!(
        row(&f.db, id),
        (
            "settled".into(),
            Some("complete".into()),
            Some("resp_1".into()),
            1
        )
    );
}

#[test]
fn different_second_outcome_is_conflicting() {
    let f = fixture();
    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(id).unwrap();
    f.ledger
        .append_outcome(id, &outcome("a", RequestOutcome::Completed, known(1, 2)))
        .unwrap();
    f.ledger
        .append_outcome(id, &outcome("b", RequestOutcome::Completed, known(1, 2)))
        .unwrap();
    assert_eq!(
        row(&f.db, id),
        (
            "outcome_unknown".into(),
            Some("conflicting".into()),
            Some("resp_1".into()),
            2
        )
    );
}

#[test]
fn unknown_outcome_and_incomplete_map_to_shared_vocabulary() {
    let f = fixture();
    let unknown = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(unknown).unwrap();
    f.ledger
        .append_outcome(
            unknown,
            &outcome(
                "",
                RequestOutcome::OutcomeUnknown,
                UsageState::Unknown {
                    reason: "timeout".into(),
                },
            ),
        )
        .unwrap();
    assert_eq!(row(&f.db, unknown).0, "outcome_unknown");
    assert_eq!(row(&f.db, unknown).1.as_deref(), Some("incomplete"));

    let failed = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(failed).unwrap();
    f.ledger
        .append_outcome(
            failed,
            &outcome(
                "",
                RequestOutcome::Incomplete,
                UsageState::Unknown {
                    reason: "missing_usage".into(),
                },
            ),
        )
        .unwrap();
    assert_eq!(row(&f.db, failed).0, "settled");
    assert_eq!(row(&f.db, failed).1.as_deref(), Some("incomplete"));

    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    assert!(matches!(
        f.ledger
            .append_outcome(id, &outcome("", RequestOutcome::InFlight, known(1, 1))),
        Err(SasooError::InvalidInput(_))
    ));
}

#[test]
fn recovery_unknown_is_not_overwritten() {
    let f = fixture();
    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(id).unwrap();
    set_state(&f.db, id, "recovery_unknown");
    f.ledger
        .append_outcome(id, &outcome("a", RequestOutcome::Completed, known(1, 2)))
        .unwrap();
    assert_eq!(row(&f.db, id).0, "recovery_unknown");
    assert_eq!(row(&f.db, id).3, 1);
}

#[test]
fn replay_records_a_spool_written_before_a_crash() {
    let f = fixture();
    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(id).unwrap();
    f.ledger
        .append_outcome(id, &outcome("a", RequestOutcome::Completed, known(5, 6)))
        .unwrap();
    let file = std::fs::read_dir(f.ledger.spool_root())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "json"))
        .unwrap();
    // Simulate a crash after the spool fsync and before the DB transaction.
    let request = id.0.to_string();
    f.db.blocking_call(move |conn| {
        conn.execute(
            "DELETE FROM runtime_usage_events WHERE request_id=?1",
            [&request],
        )
        .unwrap();
        conn.execute(
            "UPDATE runtime_requests SET state='dispatched',terminal=NULL WHERE request_id=?1",
            [&request],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let receipt = f.ledger.replay_spool(&file).unwrap();
    assert!(receipt.inserted);
    assert_eq!(receipt.request_id, id);
    assert!(!f.ledger.replay_spool(&file).unwrap().inserted);
    assert_eq!(row(&f.db, id).0, "settled");

    let renamed = f
        .ledger
        .spool_root()
        .join(format!("{}-{}.json", id.0, "0".repeat(64)));
    std::fs::copy(&file, &renamed).unwrap();
    assert!(matches!(
        f.ledger.replay_spool(&renamed),
        Err(SasooError::Incomplete(_))
    ));
    let outside = TempDir::new().unwrap();
    let copy = outside.path().join(file.file_name().unwrap());
    std::fs::copy(&file, &copy).unwrap();
    assert!(matches!(
        f.ledger.replay_spool(&copy),
        Err(SasooError::Forbidden(_))
    ));
}

#[test]
fn spool_never_contains_request_secrets() {
    let f = fixture();
    let id = f.ledger.prepare_request(&f.scope, spec()).unwrap().spec.id;
    f.ledger.mark_dispatched(id).unwrap();
    f.ledger
        .append_outcome(id, &outcome("a", RequestOutcome::Completed, known(1, 2)))
        .unwrap();
    for entry in std::fs::read_dir(f.ledger.spool_root()).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!text.to_ascii_lowercase().contains("authorization"));
        assert!(!text.contains("x-goog-api-key"));
    }
}

mod gateway_tests {
    use super::*;
    use rust_decimal::Decimal;
    use sasoo_backend::{
        analysis::graph::ProviderGateway,
        providers::{
            gemini,
            transport::{BoxFuture, HttpRequest, HttpResponse, ResponseStream, Transport},
        },
        runtime::{
            gateway::{GeminiFilesTransport, LedgerGateway},
            ledger::LiveBudget,
        },
    };
    use secrecy::SecretString;
    use sha2::Digest;
    use std::{
        collections::{HashMap, VecDeque},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio_util::sync::CancellationToken;

    struct Replay {
        responses: Mutex<VecDeque<Option<u16>>>,
        calls: AtomicUsize,
    }
    impl Transport for Replay {
        fn send(
            &self,
            _: HttpRequest,
        ) -> BoxFuture<'_, sasoo_backend::error::Result<HttpResponse>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                match self.responses.lock().unwrap().pop_front().unwrap() {
                    Some(status) => Ok(HttpResponse {
                        status,
                        headers: vec![],
                        body: br#"{"error":"synthetic"}"#.to_vec(),
                    }),
                    None => Err(SasooError::OutcomeUnknown(
                        "synthetic transport error".into(),
                    )),
                }
            })
        }
        fn send_stream(
            &self,
            _: HttpRequest,
        ) -> BoxFuture<'_, sasoo_backend::error::Result<(u16, ResponseStream)>> {
            unreachable!()
        }
    }
    fn gateway(f: &Fixture, responses: Vec<Option<u16>>) -> (LedgerGateway, Arc<Replay>) {
        let PublicationScope::Analysis(scope) = &f.scope else {
            unreachable!()
        };
        let scope = scope.clone();
        let instance = Uuid::new_v4();
        let owner: String =
            f.db.blocking_call(|c| {
                Ok(c.query_row(
                    "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                    [],
                    |r| r.get(0),
                )
                .unwrap())
            })
            .unwrap();
        let identity = serde_json::json!({"owner_id":owner,"pid":std::process::id(),"instance_id":instance.to_string()}).to_string();
        let s = scope.clone();
        f.db.blocking_call(move |c| {
            c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','synthetic','analyzing')", []).unwrap();
            c.execute("INSERT INTO analysis_runs(paper_id,status,generation,cancel_requested,attempts) VALUES(1,'running',?1,0,1)", [s.generation.0]).unwrap();
            c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![vec![7u8;32],s.execution_id.0.to_string()]).unwrap();
            c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) VALUES(?1,1,1,?2,'synthetic',?3,?2,0,'running',?4,?5,1)", rusqlite::params![s.execution_id.0.to_string(),vec![7u8;32],b"synthetic".as_slice(),s.attempt_id.0.to_string(),s.generation.0]).unwrap();
            c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) VALUES(?1,?2,1,?3,'running','','synthetic',?4,1)", rusqlite::params![s.attempt_id.0.to_string(),s.execution_id.0.to_string(),s.generation.0,identity]).unwrap();
            Ok(())
        }).unwrap();
        let transport = Arc::new(Replay {
            responses: Mutex::new(responses.into()),
            calls: AtomicUsize::new(0),
        });
        let gateway = LedgerGateway {
            ledger: Arc::new(
                Ledger::open(f.db.clone(), f.ledger.spool_root().to_path_buf()).unwrap(),
            ),
            scope,
            transport: transport.clone(),
            keys: HashMap::from([(ProviderId::OpenAi, SecretString::from("synthetic"))]),
            cancel: CancellationToken::new(),
            owner_id: owner,
            worker_instance_id: instance,
            live_budget: None,
        };
        (gateway, transport)
    }
    fn request(single_attempt: bool) -> NewRequestSpec {
        let mut s = spec();
        s.single_attempt = single_attempt;
        s.input
            .parts
            .push(sasoo_backend::providers::types::InputPart::Text(
                "synthetic".into(),
            ));
        s
    }
    fn requests(db: &Db) -> Vec<(String, String)> {
        db.blocking_call(|c| {
            let mut st = c
                .prepare("SELECT request_id,state FROM runtime_requests ORDER BY rowid")
                .unwrap();
            let out = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            Ok(out)
        })
        .unwrap()
    }

    #[tokio::test]
    async fn unknown_outcome_is_never_resent_and_has_its_own_ledger_entry() {
        let f = fixture();
        let (gateway, transport) = gateway(&f, vec![None]);
        assert!(matches!(
            gateway.call(request(false)).await,
            Err(SasooError::ProviderTransport(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        assert_eq!(requests(&f.db)[0].1, "outcome_unknown");
    }
    #[tokio::test]
    async fn single_attempt_and_lost_fence_never_resend() {
        let f = fixture();
        let (gateway, transport) = gateway(&f, vec![Some(503)]);
        assert_eq!(
            gateway.call(request(true)).await.unwrap().1.terminal,
            RequestOutcome::Failed
        );
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        f.db.blocking_call(|c| {
            c.execute("UPDATE runtime_executions SET cancel_requested=1", [])
                .unwrap();
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            gateway.call(request(false)).await,
            Err(SasooError::FenceLost(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        assert_eq!(requests(&f.db)[1].1, "prepared");
    }
    #[tokio::test]
    async fn received_response_is_replayed_from_spool_without_provider_recall() {
        let f = fixture();
        let (gateway, transport) = gateway(&f, vec![Some(503)]);
        f.db.blocking_call(|c| {c.execute_batch("CREATE TRIGGER fail_usage BEFORE INSERT ON runtime_usage_events BEGIN SELECT RAISE(ABORT, 'synthetic storage failure'); END;").unwrap(); Ok(())}).unwrap();
        assert!(gateway.call(request(false)).await.is_err());
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        let files: Vec<_> = std::fs::read_dir(f.ledger.spool_root())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1);
        f.db.blocking_call(|c| {
            c.execute_batch("DROP TRIGGER fail_usage;").unwrap();
            Ok(())
        })
        .unwrap();
        f.ledger.replay_spool(&files[0]).unwrap();
        assert_eq!(requests(&f.db)[0].1, "settled");
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn retries_explicit_http_failures_with_distinct_ledger_ids() {
        let f = fixture();
        let (gateway, transport) = gateway(&f, vec![Some(503), Some(429), Some(400)]);
        assert_eq!(
            gateway.call(request(false)).await.unwrap().1.terminal,
            RequestOutcome::Failed
        );
        assert_eq!(transport.calls.load(Ordering::SeqCst), 3);
        let rows = requests(&f.db);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|(_, state)| state == "settled"));
        assert_ne!(rows[0].0, rows[1].0);
        assert_ne!(rows[1].0, rows[2].0);
    }

    fn budget(max_requests: u32, max_usd: &str) -> LiveBudget {
        LiveBudget {
            one_shot_epoch: None,
            policy_version: "a".repeat(64),
            config_sha256: [7; 32],
            source_sha256: [7; 32],
            provider: ProviderId::OpenAi,
            model: "gpt-fixture".into(),
            max_requests,
            max_input_tokens: 1_000_000,
            max_output_tokens: 1_000_000,
            input_usd_per_million: Decimal::ONE,
            output_usd_per_million: Decimal::ONE,
            max_usd: max_usd.parse().unwrap(),
        }
    }

    #[tokio::test]
    async fn live_budget_reserves_before_dispatch_and_keeps_unknown() {
        let f = fixture();
        let (mut gateway, transport) = gateway(&f, vec![None]);
        gateway.live_budget = Some(budget(2, "3"));
        let mut first = request(true);
        first.max_output_tokens = Some(1_000_000);
        assert!(matches!(
            gateway.call(first.clone()).await,
            Err(SasooError::ProviderTransport(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        let state: (String, String) =
            f.db.blocking_call(|c| {
                c.query_row(
                    "SELECT p.state,p.reservation_decimal FROM runtime_permits p",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(sasoo_backend::storage::db::db_sql_error)
            })
            .unwrap();
        assert_eq!(state, ("remote_unknown".into(), "2".into()));
        assert!(matches!(
            gateway.call(first).await,
            Err(SasooError::BudgetBlocked(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        assert_eq!(requests(&f.db).len(), 1);
    }

    #[tokio::test]
    async fn calculator_approval_is_consumed_across_executions_and_checks_key_epoch() {
        let f = fixture();
        let (mut gateway, transport) = gateway(&f, vec![Some(400)]);
        let mut policy = budget(1, "2");
        policy.one_shot_epoch = Some(sasoo_backend::types::KeyEpoch(3));
        gateway.live_budget = Some(policy);
        let mut spec = request(true);
        spec.max_output_tokens = Some(1_000_000);
        assert!(matches!(
            gateway.call(spec.clone()).await,
            Err(SasooError::BudgetBlocked(_))
        ));
        f.db.blocking_call(|c| {
            c.execute(
                "INSERT INTO runtime_credential_epochs(provider,epoch) VALUES('openai',3)",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        assert!(gateway.call(spec.clone()).await.is_ok());
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);

        let execution = gateway.scope.execution_id.0.to_string();
        let replacement = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        let scope = gateway.scope.clone();
        let identity = serde_json::json!({"owner_id":gateway.owner_id,"pid":std::process::id(),"instance_id":gateway.worker_instance_id}).to_string();
        f.db.blocking_call(move |c| {
            c.execute("UPDATE runtime_executions SET state='failed' WHERE execution_id=?1",[&execution]).unwrap();
            c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) SELECT ?2,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,'running',?3,generation,created_at_ms FROM runtime_executions WHERE execution_id=?1",rusqlite::params![execution,replacement.to_string(),attempt.to_string()]).unwrap();
            c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) VALUES(?1,?2,1,?3,'running','','synthetic',?4,1)",rusqlite::params![attempt.to_string(),replacement.to_string(),scope.generation.0,identity]).unwrap();
            c.execute("UPDATE runtime_paper_epochs SET current_execution_id=?1 WHERE paper_id=1",[replacement.to_string()]).unwrap();
            Ok(())
        }).unwrap();
        gateway.scope.execution_id = sasoo_backend::types::ExecutionId(replacement);
        gateway.scope.attempt_id = sasoo_backend::types::AttemptId(attempt);
        assert!(matches!(
            gateway.call(spec).await,
            Err(SasooError::BudgetBlocked(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn live_budget_requires_single_attempt_and_frozen_identity() {
        let f = fixture();
        let (mut gateway, transport) = gateway(&f, vec![]);
        gateway.live_budget = Some(budget(1, "2"));
        let mut req = request(false);
        req.max_output_tokens = Some(1_000_000);
        assert!(matches!(
            gateway.call(req.clone()).await,
            Err(SasooError::BudgetBlocked(_))
        ));
        req.single_attempt = true;
        gateway.live_budget.as_mut().unwrap().config_sha256 = [8; 32];
        assert!(matches!(
            gateway.call(req).await,
            Err(SasooError::FenceLost(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
        assert!(requests(&f.db).is_empty());
    }

    struct Pending {
        entered: Arc<tokio::sync::Notify>,
    }
    impl Transport for Pending {
        fn send(
            &self,
            _: HttpRequest,
        ) -> BoxFuture<'_, sasoo_backend::error::Result<HttpResponse>> {
            Box::pin(async move {
                self.entered.notify_one();
                std::future::pending().await
            })
        }
        fn send_stream(
            &self,
            _: HttpRequest,
        ) -> BoxFuture<'_, sasoo_backend::error::Result<(u16, ResponseStream)>> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn cancellation_during_send_records_unknown_without_resend() {
        let f = fixture();
        let (mut gateway, _) = gateway(&f, vec![]);
        let entered = Arc::new(tokio::sync::Notify::new());
        gateway.transport = Arc::new(Pending {
            entered: entered.clone(),
        });
        let cancel = gateway.cancel.clone();
        let ready = entered.notified();
        let task = tokio::spawn(async move { gateway.call(request(false)).await });
        tokio::time::timeout(std::time::Duration::from_secs(2), ready)
            .await
            .unwrap();
        cancel.cancel();
        assert!(matches!(
            task.await.unwrap(),
            Err(SasooError::ProviderTransport(_))
        ));
        assert_eq!(requests(&f.db).len(), 1);
        assert_eq!(requests(&f.db)[0].1, "outcome_unknown");
    }

    #[tokio::test]
    async fn gemini_files_requests_are_counted_before_each_http_send() {
        let f = fixture();
        let (mut gateway, transport) = gateway(&f, vec![Some(200), Some(200), None]);
        let mut policy = budget(3, "6");
        policy.provider = ProviderId::Gemini;
        gateway.live_budget = Some(policy);
        let files = GeminiFilesTransport::new(Arc::new(gateway), 2, 1).unwrap();
        for _ in 0..2 {
            files
                .send(HttpRequest {
                    method: "POST".into(),
                    url: gemini::UPLOAD_URL.into(),
                    headers: vec![],
                    body: vec![],
                })
                .await
                .unwrap();
        }
        assert!(matches!(
            files
                .send(HttpRequest {
                    method: "POST".into(),
                    url: gemini::UPLOAD_URL.into(),
                    headers: vec![],
                    body: vec![]
                })
                .await,
            Err(SasooError::BudgetBlocked(_))
        ));
        assert!(
            files
                .send(HttpRequest {
                    method: "GET".into(),
                    url: format!("{}/abc", gemini::FILES_URL),
                    headers: vec![],
                    body: vec![]
                })
                .await
                .is_err()
        );
        assert_eq!(transport.calls.load(Ordering::SeqCst), 3);
        assert_eq!(requests(&f.db).len(), 3);
        assert_eq!(requests(&f.db)[2].1, "outcome_unknown");
    }

    #[tokio::test]
    async fn reported_usage_above_reservation_stops_later_live_dispatch() {
        let f = fixture();
        let (mut gateway, transport) = gateway(&f, vec![Some(200)]);
        gateway.live_budget = Some(budget(2, "4"));
        let mut req = request(true);
        req.max_output_tokens = Some(1_000_000);
        let prepared = f
            .ledger
            .prepare_admit_live(
                &gateway.scope,
                &gateway.owner_id,
                gateway.worker_instance_id,
                req.clone(),
                gateway.live_budget.as_ref().unwrap(),
                [1; 32],
            )
            .unwrap();
        let id = prepared.spec.id;
        let excess = outcome("x", RequestOutcome::Completed, known(1_000_001, 0));
        f.ledger.append_outcome(id, &excess).unwrap();
        assert!(matches!(
            f.ledger
                .settle_live_permit(id, &excess, gateway.live_budget.as_ref().unwrap()),
            Err(SasooError::BudgetBlocked(_))
        ));
        assert!(matches!(
            gateway.call(req).await,
            Err(SasooError::BudgetBlocked(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    }

    struct LoopbackOnly {
        base: String,
        client: reqwest::Client,
    }
    impl Transport for LoopbackOnly {
        fn send(
            &self,
            req: HttpRequest,
        ) -> BoxFuture<'_, sasoo_backend::error::Result<HttpResponse>> {
            Box::pin(async move {
                if req.url != sasoo_backend::providers::openai::RESPONSES_URL {
                    return Err(SasooError::Forbidden(
                        "External host is blocked in this test".into(),
                    ));
                }
                let response = self
                    .client
                    .post(format!("{}/v1/responses", self.base))
                    .body(req.body)
                    .send()
                    .await
                    .map_err(|_| {
                        SasooError::OutcomeUnknown("Local HTTP connection failed".into())
                    })?;
                let status = response.status().as_u16();
                let body = response
                    .bytes()
                    .await
                    .map_err(|_| SasooError::OutcomeUnknown("Local HTTP body failed".into()))?
                    .to_vec();
                Ok(HttpResponse {
                    status,
                    headers: vec![],
                    body,
                })
            })
        }
        fn send_stream(
            &self,
            _: HttpRequest,
        ) -> BoxFuture<'_, sasoo_backend::error::Result<(u16, ResponseStream)>> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn local_http_receive_then_cancel_keeps_unknown_reservation_and_never_resends() {
        use axum::{Router, body::Bytes, extract::State, routing::post};
        let f = fixture();
        let (mut gateway, _) = gateway(&f, vec![]);
        gateway.live_budget = Some(budget(2, "4"));
        let entered = Arc::new(tokio::sync::Notify::new());
        let received = Arc::new(AtomicUsize::new(0));
        let app = Router::new()
            .route(
                "/v1/responses",
                post({
                    move |State((entered, received)): State<(
                        Arc<tokio::sync::Notify>,
                        Arc<AtomicUsize>,
                    )>,
                          body: Bytes| async move {
                        assert!(!body.is_empty());
                        received.fetch_add(1, Ordering::SeqCst);
                        entered.notify_one();
                        std::future::pending::<()>().await;
                        "never"
                    }
                }),
            )
            .with_state((entered.clone(), received.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        gateway.transport = Arc::new(LoopbackOnly {
            base,
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        });
        let cancel = gateway.cancel.clone();
        let ready = entered.notified();
        let mut req = request(true);
        req.max_output_tokens = Some(1_000_000);
        let expected = sha2::Sha256::digest(
            &sasoo_backend::providers::openai::build_request(&req, "fixture")
                .unwrap()
                .body,
        )
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
        let task = tokio::spawn(async move { gateway.call(req).await });
        tokio::time::timeout(std::time::Duration::from_secs(2), ready)
            .await
            .unwrap();
        cancel.cancel();
        assert!(matches!(
            task.await.unwrap(),
            Err(SasooError::ProviderTransport(_))
        ));
        let row:(String,String,String)=f.db.blocking_call(|c| c.query_row("SELECT r.state,p.state,r.spec_json FROM runtime_requests r JOIN runtime_permits p ON p.request_id=r.request_id",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(sasoo_backend::storage::db::db_sql_error)).unwrap();
        assert_eq!(
            (&row.0[..], &row.1[..]),
            ("outcome_unknown", "remote_unknown")
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&row.2).unwrap()["request_sha256"],
            expected
        );
        assert_eq!(received.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[test]
    fn concurrent_live_admission_grants_exactly_one_permit() {
        let f = fixture();
        let (gateway, _) = gateway(&f, vec![]);
        let budget = budget(1, "2");
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let mut threads = vec![];
        for _ in 0..2 {
            let ledger = gateway.ledger.clone();
            let scope = gateway.scope.clone();
            let owner = gateway.owner_id.clone();
            let instance = gateway.worker_instance_id;
            let policy = budget.clone();
            let ready = barrier.clone();
            threads.push(std::thread::spawn(move || {
                let mut spec = request(true);
                spec.max_output_tokens = Some(1_000_000);
                ready.wait();
                ledger.prepare_admit_live(&scope, &owner, instance, spec, &policy, [1; 32])
            }));
        }
        barrier.wait();
        let outcomes = threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|r| matches!(r, Err(SasooError::BudgetBlocked(_))))
                .count(),
            1
        );
        assert_eq!(requests(&f.db).len(), 1);
        let permits: i64 =
            f.db.blocking_call(|c| {
                c.query_row("SELECT COUNT(*) FROM runtime_permits", [], |r| r.get(0))
                    .map_err(sasoo_backend::storage::db::db_sql_error)
            })
            .unwrap();
        assert_eq!(permits, 1);
    }

    #[tokio::test]
    async fn another_unreconciled_execution_blocks_live_dispatch() {
        let f = fixture();
        let (mut gateway, transport) = gateway(&f, vec![]);
        gateway.live_budget = Some(budget(2, "4"));
        f.db.blocking_call(|c| {c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,2,1,?2,'fixture',?3,?2,0,'needs_reconciliation',1)",rusqlite::params![Uuid::new_v4().to_string(),vec![8u8;32],b"fixture".as_slice()]).unwrap();Ok(())}).unwrap();
        let mut req = request(true);
        req.max_output_tokens = Some(1_000_000);
        assert!(matches!(
            gateway.call(req).await,
            Err(SasooError::BudgetBlocked(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
        assert!(requests(&f.db).is_empty());
    }

    #[tokio::test]
    async fn external_transport_cannot_use_synthetic_unbudgeted_gateway() {
        let f = fixture();
        let (mut gateway, _) = gateway(&f, vec![]);
        gateway.transport =
            Arc::new(sasoo_backend::providers::transport::HttpsTransport::new().unwrap());
        assert!(matches!(
            gateway.call(request(true)).await,
            Err(SasooError::Forbidden(_))
        ));
        assert!(requests(&f.db).is_empty());
    }
}
