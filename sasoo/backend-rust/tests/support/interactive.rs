use super::*;
use crate::{
    providers::transport::{BoxFuture, HttpResponse, ResponseStream},
    storage::{
        db::{DbAccess, open_db},
        paths::RuntimePaths,
    },
};
use std::{fs, sync::Mutex};
use tempfile::TempDir;

fn policy(provider: ProviderId) -> Approval {
    Approval {
        approval_id: Uuid::new_v4(),
        paper_id: 1,
        purpose: "chat".into(),
        provider,
        model: development_model(provider).0.into(),
        credential_epoch: 1,
        max_requests: 1,
        max_output_tokens: 512,
        max_usd: "5.0".into(),
        image_max_usd: None,
    }
}

fn setup() -> (TempDir, Db, Ledger) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("sasoo.db");
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch(include_str!("../../migrations/0001_runtime.sql"))
        .unwrap();
    c.execute_batch("CREATE TABLE papers(id INTEGER PRIMARY KEY);
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);
        INSERT INTO papers VALUES(1); INSERT INTO runtime_credential_epochs VALUES('openai',1),('gemini',1);").unwrap();
    drop(c);
    let db = open_db(
        &RuntimePaths {
            app_data_root: root.clone(),
            db_path: path,
            config_path: root.join("config.json"),
            default_library_root: root.join("library"),
            library_root: root.join("library"),
            library_search_roots: vec![],
            owner_lock_path: root.join("owner"),
        },
        DbAccess::ServerOwner,
    )
    .unwrap();
    let ledger = Ledger::open(db.clone(), root.join("spool")).unwrap();
    (dir, db, ledger)
}

fn request(p: &Approval) -> HttpRequest {
    wire(
        InteractiveRequest::new(1, &p.purpose, "sensitive-prompt".into()),
        p,
        "fixture",
        true,
    )
    .unwrap()
}

#[test]
fn opt_in_is_paper_purpose_and_epoch_bound() {
    let (dir, db, _) = setup();
    let root = dir.path().canonicalize().unwrap();
    let mut p = policy(ProviderId::OpenAi);
    assert!(!enabled(&root, 1, "chat"));
    fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    fs::write(
        root.join("interactive-approval.json"),
        serde_json::to_vec(&Approvals {
            approvals: vec![p.clone()],
        })
        .unwrap(),
    )
    .unwrap();
    assert!(enabled(&root, 1, "chat"));
    assert!(!enabled(&root, 2, "chat"));
    assert!(!enabled(&root, 1, "figure"));
    p.credential_epoch = 2;
    assert!(matches!(
        admit(&db, &p, &request(&p)),
        Err(SasooError::BudgetBlocked(_))
    ));
    p.credential_epoch = 1;
    db.blocking_call(|c| {
        c.execute("INSERT INTO settings VALUES('ai_provider','gemini')", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        admit(&db, &p, &request(&p)),
        Err(SasooError::BudgetBlocked(_))
    ));
}

struct Stream(Mutex<Option<ResponseStream>>);
impl Transport for Stream {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        unreachable!()
    }
    fn send_stream(&self, req: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        let body: Json = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        let rx = self.0.lock().unwrap().take().unwrap();
        Box::pin(async move { Ok((200, rx)) })
    }
}

fn state(db: &Db) -> (String, String, String) {
    db.blocking_call(|c| c.query_row("SELECT p.state,r.spec_json,COALESCE(u.payload_json,'') FROM runtime_permits p JOIN runtime_requests r USING(request_id) LEFT JOIN runtime_usage_events u USING(request_id)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(db_sql_error)).unwrap()
}

#[tokio::test]
async fn disconnect_keeps_slot_until_late_usage_then_session_is_exhausted() {
    let (_dir, db, ledger) = setup();
    let p = policy(ProviderId::OpenAi);
    let (tx, rx) = mpsc::channel(4);
    let (tokens, mut consumer) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let db2 = db.clone();
    let p2 = p.clone();
    let task = tokio::spawn(async move {
        dispatch(
            &db2,
            p2.clone(),
            request(&p2),
            ledger,
            Arc::new(Stream(Mutex::new(Some(rx)))),
            stop,
            Some(tokens),
        )
        .await
    });
    tx.send(Ok(
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"private-answer\"}\r\n\r\n"
            .to_vec(),
    ))
    .await
    .unwrap();
    assert_eq!(consumer.recv().await.unwrap(), "private-answer");
    cancel.cancel();
    assert!(matches!(
        task.await.unwrap(),
        Err(SasooError::OutcomeUnknown(_))
    ));
    drop(consumer);
    assert_eq!(state(&db).0, "reserved");
    let other = policy(ProviderId::Gemini);
    assert!(admit(&db.owner_peer().unwrap(), &other, &request(&other)).is_err());
    tx.send(Ok(b"data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":8,\"output_tokens\":3}}}\n\n".to_vec())).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while state(&db).0 == "reserved" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (permit, spec, event) = state(&db);
    assert_eq!(permit, "settled_known");
    assert!(!spec.contains("sensitive-prompt") && !event.contains("private-answer"));
    let usage: Json = serde_json::from_str(&event).unwrap();
    assert_eq!(usage["usage"]["tokens_out"], 3);
    assert!(usage["content"]["cost_usd"].is_string());
    assert!(admit(&db, &p, &request(&p)).is_err());
    assert!(admit(&db, &other, &request(&other)).is_ok());
}

#[tokio::test]
async fn gemini_stream_handles_split_utf8_and_missing_terminal() {
    for done in [true, false] {
        let (_dir, db, ledger) = setup();
        let p = policy(ProviderId::Gemini);
        let (tx, rx) = mpsc::channel(512);
        let (tokens, mut consumer) = mpsc::channel(1);
        let mut data="data: {\"event_type\":\"step.delta\",\"delta\":{\"type\":\"text\",\"text\":\"답변\"}}\n\n".to_owned();
        if done {
            data.push_str("data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"status\":\"completed\",\"usage\":{\"total_input_tokens\":8,\"total_output_tokens\":2,\"total_thought_tokens\":1}}}\n\n");
        }
        for b in data.bytes() {
            tx.try_send(Ok(vec![b])).unwrap();
        }
        drop(tx);
        let result = dispatch(
            &db,
            p.clone(),
            request(&p),
            ledger,
            Arc::new(Stream(Mutex::new(Some(rx)))),
            CancellationToken::new(),
            Some(tokens),
        )
        .await;
        assert_eq!(consumer.recv().await.unwrap(), "답변");
        if done {
            let value = result.unwrap();
            assert_eq!(value["tokens_out"], 3);
            assert_eq!(value["text"], "답변");
        } else {
            assert!(matches!(result, Err(SasooError::OutcomeUnknown(_))));
            assert_eq!(state(&db).0, "remote_unknown");
            assert!(admit(&db.owner_peer().unwrap(), &p, &request(&p)).is_err());
        }
    }
}

#[tokio::test]
async fn anthropic_stream_builds_usage_from_parts_and_rejects_a_cut_answer() {
    for stop in ["end_turn", "max_tokens"] {
        let (_dir, db, ledger) = setup();
        db.blocking_call(|conn| {
            conn.execute(
                "INSERT INTO runtime_credential_epochs VALUES('anthropic',1)",
                [],
            )
            .map_err(db_sql_error)
        })
        .unwrap();
        let p = policy(ProviderId::Anthropic);
        let mut req = request(&p);
        let body: Json = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["output_config"]["effort"], "medium");
        // The shared fake transport also checks a field of the other providers.
        let mut fake = body;
        fake["store"] = json!(false);
        req.body = serde_json::to_vec(&fake).unwrap();
        let (tx, rx) = mpsc::channel(8);
        let (tokens, mut consumer) = mpsc::channel(4);
        for event in [
            json!({"type":"message_start","message":{"id":"msg_1","model":p.model,"content":[],"stop_reason":null,"usage":{"input_tokens":8,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":1}}}),
            json!({"type":"ping"}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"답변"}}),
            json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":5}}),
            json!({"type":"message_stop"}),
        ] {
            tx.try_send(Ok(format!("event: x\ndata: {event}\n\n").into_bytes()))
                .unwrap();
        }
        drop(tx);
        let result = dispatch(
            &db,
            p,
            req,
            ledger,
            Arc::new(Stream(Mutex::new(Some(rx)))),
            CancellationToken::new(),
            Some(tokens),
        )
        .await;
        assert_eq!(consumer.recv().await.unwrap(), "답변");
        if stop == "end_turn" {
            let value = result.unwrap();
            assert_eq!(value["text"], "답변");
            assert_eq!(
                (&value["tokens_in"], &value["tokens_out"]),
                (&json!(8), &json!(5))
            );
            // 8 input tokens at $2 and 5 output tokens at $10 per million.
            assert_eq!(value["cost_usd"], 0.000066);
        } else {
            assert!(result.is_err());
        }
    }
}

#[test]
fn images_bind_provider_and_validate_usage_breakdown() {
    for provider in [ProviderId::OpenAi, ProviderId::Gemini] {
        let mut p = policy(provider);
        p.purpose = "figure".into();
        let mut req = InteractiveRequest::new(1, "figure", "describe".into());
        req.images.push(("image/png".into(), vec![1, 2, 3]));
        let body = wire(req, &p, "fixture", false).unwrap().body;
        let value: Json = serde_json::from_slice(&body).unwrap();
        let image = &value["input"][0]["content"][1];
        if provider == ProviderId::OpenAi {
            assert_eq!(image["image_url"], "data:image/png;base64,AQID");
        } else {
            assert_eq!(image["data"], "AQID");
        }
    }
    let mut p = policy(ProviderId::Anthropic);
    p.purpose = "figure".into();
    let mut req = InteractiveRequest::new(1, "figure", "describe".into());
    req.images.push(("image/png".into(), vec![1, 2, 3]));
    let body: Json =
        serde_json::from_slice(&wire(req, &p, "fixture", false).unwrap().body).unwrap();
    assert_eq!(
        body["messages"][0]["content"],
        json!([{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AQID"}},
               {"type":"text","text":"describe"}])
    );
    assert!(body.get("input").is_none());
    let mut p = policy(ProviderId::OpenAi);
    p.purpose = "image".into();
    p.image_max_usd = Some("1.00".into());
    for model in ["gpt-image-2.6-flare", "gpt-image-2.6-sunburst"] {
        p.model = model.into();
        assert!(p.reservation().is_ok());
        let req = wire(
            InteractiveRequest::new(1, "image", "render".into()),
            &p,
            "fixture",
            false,
        )
        .unwrap();
        assert_eq!(req.url, openai::IMAGES_URL);
        let body: Json = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["model"], model);
    }
    let mut p = policy(ProviderId::Gemini);
    p.purpose = "image".into();
    p.model = IMAGE_MODEL.into();
    p.image_max_usd = Some("1.00".into());
    let req = wire(
        InteractiveRequest::new(1, "image", "render".into()),
        &p,
        "fixture",
        false,
    )
    .unwrap();
    let body: Json = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(req.url, gemini::INTERACTIONS_BETA_URL);
    assert_eq!(
        body["response_format"],
        json!({"type":"image","mime_type":"image/png","aspect_ratio":"3:2","image_size":"2K"})
    );
    assert_eq!(body["generation_config"]["thinking_level"], "high");
    let mut usage = json!({"input_tokens":100,"output_tokens":1000,"input_tokens_details":{"text_tokens":100,"image_tokens":0}});
    assert_eq!(image_cost(&usage), Some("0.0305".parse().unwrap()));
    usage["input_tokens"] = json!(101);
    assert_eq!(image_cost(&usage), None);
}

#[test]
fn analysis_reservations_and_changed_session_limits_block_dispatch() {
    let (_dir, db, ledger) = setup();
    let mut p = policy(ProviderId::OpenAi);
    p.max_requests = 3;
    assert_eq!(p.reservation().unwrap(), "0.262884".parse().unwrap());
    db.blocking_call(|conn| {
        conn.execute("INSERT INTO runtime_permits(request_id,class,policy_version,state,created_at_ms) VALUES('other','live_validation','other','reserved',1)",[]).unwrap();
        Ok(())
    }).unwrap();
    assert!(admit(&db, &p, &request(&p)).is_err());
    db.blocking_call(|conn| {
        conn.execute(
            "UPDATE runtime_permits SET state='settled_known' WHERE request_id='other'",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let id = admit(&db, &p, &request(&p)).unwrap();
    let reply=openai::parse_response(&p.model,200,br#"{"status":"completed","usage":{"input_tokens":3,"output_tokens":1},"output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]}"#,now_ms());
    settle(&ledger, id, &p, reply).unwrap();
    p.max_requests = 4;
    assert!(admit(&db, &p, &request(&p)).is_err());
    p.max_requests = 3;
    assert!(admit(&db, &p, &request(&p)).is_ok());
}

#[test]
fn interrupted_permit_commit_replays_once_without_reopening_recovered_request() {
    let (_dir, db, ledger) = setup();
    let p = policy(ProviderId::OpenAi);
    let id = admit(&db, &p, &request(&p)).unwrap();
    db.blocking_call(|c| {
        c.execute_batch("CREATE TRIGGER fail_settlement BEFORE UPDATE ON runtime_permits BEGIN SELECT RAISE(ABORT,'injected exit'); END;").unwrap();
        Ok(())
    }).unwrap();
    let reply=openai::parse_response(&p.model,200,br#"{"status":"completed","usage":{"input_tokens":3,"output_tokens":1},"output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]}"#,now_ms());
    assert!(settle(&ledger, id, &p, reply).is_err());
    assert_eq!(state(&db).0, "reserved");
    assert_eq!(state(&db).2, "");
    db.blocking_call(|c| {
        c.execute_batch(
            "DROP TRIGGER fail_settlement;
            UPDATE runtime_requests SET state='recovery_unknown';
            UPDATE runtime_permits SET state='remote_unknown';",
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let spool = fs::read_dir(ledger.spool_root())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let reopened = Ledger::open(db.clone(), ledger.spool_root().to_owned()).unwrap();
    assert!(reopened.replay_spool(&spool).unwrap().inserted);
    assert!(!reopened.replay_spool(&spool).unwrap().inserted);
    assert_eq!(state(&db).0, "settled_known");
    let row:(String,i64,i64)=db.blocking_call(|c| c.query_row("SELECT state,(SELECT count(*) FROM runtime_permits),(SELECT count(*) FROM runtime_usage_events) FROM runtime_requests",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(db_sql_error)).unwrap();
    assert_eq!(row, ("recovery_unknown".into(), 1, 1));
    assert!(admit(&db, &p, &request(&p)).is_err());
}

#[test]
fn incomplete_usage_in_spool_cannot_release_a_reservation() {
    let (_dir, db, ledger) = setup();
    let p = policy(ProviderId::OpenAi);
    let id = admit(&db, &p, &request(&p)).unwrap();
    let bytes=serde_json::to_vec(&json!({
        "request_id":id,"remote_id":null,"terminal":"complete","content":null,
        "usage":{"state":"reported","tokens_in":1},"raw_response_b64":"","permit":["interactive","settled_known"]
    })).unwrap();
    let spool = ledger
        .spool_root()
        .join(format!("{}-{:x}.json", id.0, Sha256::digest(&bytes)));
    fs::write(&spool, bytes).unwrap();
    assert!(matches!(
        ledger.replay_spool(&spool),
        Err(SasooError::Incomplete(_))
    ));
    assert_eq!(state(&db).0, "reserved");
    assert_eq!(state(&db).2, "");
}

#[tokio::test]
async fn reading_purposes_settle_on_the_ledger_with_their_stage_effort() {
    for (purpose, effort) in [("quiz", "medium"), ("grade", "low"), ("explain", "medium")] {
        let (_dir, db, ledger) = setup();
        let mut p = policy(ProviderId::OpenAi);
        p.purpose = purpose.into();
        let wire = request(&p);
        let body: Json = serde_json::from_slice(&wire.body).unwrap();
        assert_eq!(body["reasoning"]["effort"], effort);
        let (tx, rx) = mpsc::channel(1);
        tx.try_send(Ok(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":8,\"output_tokens\":3}}}\n\n".to_vec())).unwrap();
        drop(tx);
        let (tokens, _consumer) = mpsc::channel(8);
        let result = dispatch(
            &db,
            p,
            wire,
            ledger,
            Arc::new(Stream(Mutex::new(Some(rx)))),
            CancellationToken::new(),
            Some(tokens),
        )
        .await
        .unwrap();
        assert!(result["cost_usd"].is_number());
        let settled: i64 = db
            .blocking_call(|c| {
                c.query_row(
                    "SELECT count(*) FROM runtime_permits WHERE state='settled_known'",
                    [],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)
            })
            .unwrap();
        assert_eq!(settled, 1);
    }
}
