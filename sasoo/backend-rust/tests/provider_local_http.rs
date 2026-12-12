//! Provider wire smoke against a loopback server. No request can reach an external host.
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use sasoo_backend::{
    error::{Result, SasooError},
    providers::{
        gemini, openai,
        transport::{BoxFuture, HttpRequest, HttpResponse, ResponseStream, Transport},
        types::{InputPart, NewRequestSpec, PdfPart, ProviderInput, RequestOutcome, UsageState},
    },
    types::ProviderId,
};
use secrecy::SecretString;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Default)]
struct Seen {
    openai: AtomicUsize,
    gemini: AtomicUsize,
    upload: AtomicUsize,
    poll: AtomicUsize,
}

struct LocalOnly {
    base: String,
    client: reqwest::Client,
}
impl Transport for LocalOnly {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            let path = req
                .url
                .strip_prefix("https://api.openai.com")
                .filter(|p| *p == "/v1/responses")
                .or_else(|| {
                    req.url
                        .strip_prefix("https://generativelanguage.googleapis.com")
                        .filter(|p| {
                            *p == "/v1beta/interactions"
                                || p.starts_with("/upload/v1beta/files")
                                || p.starts_with("/v1beta/files/")
                        })
                })
                .ok_or_else(|| {
                    SasooError::Forbidden("Only the local provider fake is reachable".into())
                })?;
            let method = reqwest::Method::from_bytes(req.method.as_bytes())
                .map_err(|_| SasooError::InvalidInput("Invalid fake request method".into()))?;
            let mut send = self
                .client
                .request(method, format!("{}{path}", self.base))
                .body(req.body);
            for (name, value) in req.headers {
                send = send.header(name, value);
            }
            let response = send
                .send()
                .await
                .map_err(|_| SasooError::Incomplete("Local fake request failed".into()))?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(k, v)| Some((k.as_str().into(), v.to_str().ok()?.into())))
                .collect();
            let body = response
                .bytes()
                .await
                .map_err(|_| SasooError::Incomplete("Local fake body failed".into()))?
                .to_vec();
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        })
    }
    fn send_stream(&self, _: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        Box::pin(async { Err(SasooError::Unsupported("Fake streaming is unused".into())) })
    }
}

fn spec(
    provider: ProviderId,
    model: &str,
    parts: Vec<InputPart>,
    previous: Option<&str>,
) -> NewRequestSpec {
    NewRequestSpec {
        provider,
        single_attempt: true,
        model: model.into(),
        input: ProviderInput { parts },
        instructions: Some("fixture".into()),
        schema: None,
        strict_schema: false,
        effort: None,
        previous_id: previous.map(str::to_owned),
        store: true,
        max_output_tokens: Some(100),
        service_tier: None,
        source_identity: None,
    }
}

async fn openai_handler(
    State(seen): State<Arc<Seen>>,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["model"], "gpt-fixture");
    assert!(
        value["input"][0]["content"][0]["file_data"]
            .as_str()
            .unwrap()
            .starts_with("data:application/pdf;base64,")
    );
    let index = seen.openai.fetch_add(1, Ordering::SeqCst);
    if index == 1 {
        assert_eq!(value["previous_response_id"], "resp_1");
    }
    (
        StatusCode::OK,
        Json(
            serde_json::json!({"id":format!("resp_{}",index+1),"status":"completed","usage":{"input_tokens":4,"output_tokens":5},"output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]}),
        ),
    )
}

async fn gemini_handler(
    State(seen): State<Arc<Seen>>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["model"], gemini::HYDROGEN);
    assert_eq!(headers.get("api-revision").unwrap(), "2026-05-20");
    assert!(headers.contains_key("x-goog-api-key"));
    assert_eq!(value["generation_config"]["max_output_tokens"], 100);
    let index = seen.gemini.fetch_add(1, Ordering::SeqCst);
    if index == 0 {
        assert_eq!(value["input"][0]["content"][0]["uri"], "files/abc");
        assert_eq!(value["input"][0]["content"][1]["text"], "read PDF");
    } else {
        assert_eq!(value["input"], "follow up");
        assert_eq!(value["previous_interaction_id"], "interaction_1");
    }
    (
        StatusCode::OK,
        Json(
            serde_json::json!({"id":format!("interaction_{}",index+1),"status":"completed","usage":{"total_input_tokens":4,"total_output_tokens":5,"total_thought_tokens":0},"steps":[{"type":"model_output","content":[{"type":"text","text":"ok"}]}]}),
        ),
    )
}

async fn upload_handler(
    State(seen): State<Arc<Seen>>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, HeaderMap, Bytes) {
    let index = seen.upload.fetch_add(1, Ordering::SeqCst);
    let mut response_headers = HeaderMap::new();
    if index == 0 {
        assert_eq!(headers.get("x-goog-upload-command").unwrap(), "start");
        assert!(serde_json::from_slice::<serde_json::Value>(&body).is_ok());
        response_headers.insert(
            "x-goog-upload-url",
            "https://generativelanguage.googleapis.com/upload/v1beta/files?upload_id=fixture"
                .parse()
                .unwrap(),
        );
        (StatusCode::OK, response_headers, Bytes::new())
    } else {
        assert_eq!(
            headers.get("x-goog-upload-command").unwrap(),
            "upload, finalize"
        );
        assert!(body.starts_with(b"%PDF-"));
        (
            StatusCode::OK,
            response_headers,
            Bytes::from_static(br#"{"file":{"name":"files/abc","uri":"files/abc"}}"#),
        )
    }
}

async fn poll_handler(State(seen): State<Arc<Seen>>) -> Json<serde_json::Value> {
    let index = seen.poll.fetch_add(1, Ordering::SeqCst);
    Json(
        serde_json::json!({"name":"files/abc","state":if index == 0 { "PROCESSING" } else { "ACTIVE" }}),
    )
}

#[tokio::test]
async fn openai_pdf_gemini_upload_poll_chain_and_usage_stay_on_loopback() {
    let seen = Arc::new(Seen::default());
    let app = Router::new()
        .route("/v1/responses", post(openai_handler))
        .route("/v1beta/interactions", post(gemini_handler))
        .route("/upload/v1beta/files", post(upload_handler))
        .route("/v1beta/files/abc", get(poll_handler))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let transport = LocalOnly {
        base: format!("http://{address}"),
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
    };
    let pdf = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/provider/tiny.pdf");
    let hash = Sha256::digest(std::fs::read(&pdf).unwrap()).into();
    let first = spec(
        ProviderId::OpenAi,
        "gpt-fixture",
        vec![InputPart::Pdf(PdfPart::Inline {
            source_sha256: hash,
            path: pdf.clone(),
        })],
        None,
    );
    let key = "fixture-only";
    let response = transport
        .send(openai::build_request(&first, key).unwrap())
        .await
        .unwrap();
    let outcome = openai::parse_response(&first.model, response.status, &response.body, 1);
    assert_eq!(outcome.terminal, RequestOutcome::Completed);
    assert!(matches!(outcome.usage, UsageState::Known(_)));
    let mut second = first.clone();
    second.previous_id = outcome.remote_id;
    let response = transport
        .send(openai::build_request(&second, key).unwrap())
        .await
        .unwrap();
    assert_eq!(
        openai::parse_response(&second.model, response.status, &response.body, 2).terminal,
        RequestOutcome::Completed
    );

    let file = gemini::upload_pdf(&pdf, &hash, &transport, &SecretString::from(key))
        .await
        .unwrap();
    gemini::poll_pdf_ready(
        "files/abc",
        2,
        Duration::ZERO,
        &transport,
        &SecretString::from(key),
    )
    .await
    .unwrap();
    let first = spec(
        ProviderId::Gemini,
        gemini::HYDROGEN,
        vec![
            InputPart::Pdf(PdfPart::File(file)),
            InputPart::Text("read PDF".into()),
        ],
        None,
    );
    let response = transport
        .send(gemini::build_request(&first, key).unwrap())
        .await
        .unwrap();
    let outcome = gemini::parse_response(&first.model, response.status, &response.body, 3);
    assert_eq!(outcome.terminal, RequestOutcome::Completed);
    assert!(matches!(outcome.usage, UsageState::Known(_)));
    let mut second = first.clone();
    second.previous_id = outcome.remote_id;
    second.input.parts = vec![InputPart::Text("follow up".into())];
    let response = transport
        .send(gemini::build_request(&second, key).unwrap())
        .await
        .unwrap();
    assert_eq!(
        gemini::parse_response(&second.model, response.status, &response.body, 4).terminal,
        RequestOutcome::Completed
    );
    assert_eq!(
        (
            seen.openai.load(Ordering::SeqCst),
            seen.gemini.load(Ordering::SeqCst),
            seen.upload.load(Ordering::SeqCst),
            seen.poll.load(Ordering::SeqCst)
        ),
        (2, 2, 2, 2)
    );
    server.abort();
}
