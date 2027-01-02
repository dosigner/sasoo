use crate::error::{Result, SasooError};
use std::time::Duration;
use std::{future::Future, pin::Pin};
use tokio::sync::mpsc;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type ResponseStream = mpsc::Receiver<Result<Vec<u8>>>;

// Headers can contain credentials and must not be logged or persisted.
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub trait Transport: Send + Sync {
    fn is_external(&self) -> bool {
        false
    }
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>>;
    fn send_stream(&self, req: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>>;
}

/// Production HTTPS transport (reqwest + rustls, webpki roots).
pub struct HttpsTransport {
    client: reqwest::Client,
}

// Leave headroom above the image payload limit. Never buffer an unlimited response.
const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;
/// Strict allowlist of approved external provider endpoints.
/// Regular Interactions use GA `v1`; only documented `v1beta`-only surfaces
/// (Files, Decisions, and beta Interactions image fields) are allowlisted.
pub fn is_allowed_provider_url(url: &str) -> bool {
    url == super::openai::RESPONSES_URL
        || url == super::anthropic::MESSAGES_URL
        || url == super::openai::IMAGES_URL
        || url == super::gemini::INTERACTIONS_URL
        || url == super::gemini::INTERACTIONS_BETA_URL
        || url == super::gemini::DECISIONS_URL
        || super::gemini::is_upload_url(url)
        || super::gemini::is_poll_url(url)
}

impl HttpsTransport {
    pub fn new() -> Result<Self> {
        Self::with_timeout(Duration::from_secs(600))
    }

    pub(crate) fn single_attempt() -> Result<Self> {
        Self::with_timeout(Duration::from_secs(90))
    }

    fn with_timeout(timeout: Duration) -> Result<Self> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            // The ledger must admit and count every wire attempt.
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| SasooError::Internal("Could not initialize HTTPS client".into()))?;
        Ok(Self { client })
    }

    fn request(&self, req: HttpRequest) -> Result<reqwest::RequestBuilder> {
        let allowed = match req.method.as_str() {
            "POST" => is_allowed_provider_url(&req.url) && !super::gemini::is_poll_url(&req.url),
            "GET" => super::gemini::is_poll_url(&req.url),
            _ => false,
        };
        if !allowed {
            return Err(crate::error::SasooError::Forbidden(
                "Provider URL is outside the approved API endpoints".into(),
            ));
        }
        let method = reqwest::Method::from_bytes(req.method.as_bytes())
            .map_err(|_| crate::error::SasooError::InvalidInput("HTTP method is invalid".into()))?;
        let mut builder = self.client.request(method, &req.url).body(req.body);
        for (name, value) in req.headers {
            builder = builder.header(name, value);
        }
        Ok(builder)
    }
}

fn transport_error(e: reqwest::Error) -> crate::error::SasooError {
    // A resumable upload URL contains a private session identifier.
    let message = if e.is_timeout() {
        "Provider request timed out"
    } else {
        "Provider connection failed"
    };
    SasooError::OutcomeUnknown(message.into())
}

fn account_bytes(total: &mut usize, size: usize) -> Result<()> {
    *total = total
        .checked_add(size)
        .filter(|n| *n <= RESPONSE_LIMIT)
        .ok_or_else(|| {
            SasooError::OutcomeUnknown("Provider response exceeded the size limit".into())
        })?;
    Ok(())
}

fn headers_of(map: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    map.iter()
        .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
        .collect()
}

impl Transport for HttpsTransport {
    fn is_external(&self) -> bool {
        true
    }
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            let mut response = self.request(req)?.send().await.map_err(transport_error)?;
            let status = response.status().as_u16();
            let headers = headers_of(response.headers());
            let mut body = Vec::new();
            let mut total = 0;
            while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
                account_bytes(&mut total, chunk.len())?;
                body.extend_from_slice(&chunk);
            }
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        })
    }

    fn send_stream(&self, req: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        Box::pin(async move {
            let mut response = self.request(req)?.send().await.map_err(transport_error)?;
            let status = response.status().as_u16();
            let (sender, receiver) = mpsc::channel(32);
            tokio::spawn(async move {
                let mut total = 0;
                loop {
                    let chunk = tokio::select! {
                        _ = sender.closed() => break,
                        chunk = response.chunk() => chunk,
                    };
                    let item = match chunk {
                        Ok(Some(chunk)) => {
                            account_bytes(&mut total, chunk.len()).map(|_| chunk.to_vec())
                        }
                        Ok(None) => break,
                        Err(e) => Err(transport_error(e)),
                    };
                    let stop = item.is_err();
                    if sender.send(item).await.is_err() || stop {
                        break;
                    }
                }
            });
            Ok((status, receiver))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_responses_cannot_cross_the_cap() {
        let mut total = 0;
        account_bytes(&mut total, RESPONSE_LIMIT - 1).unwrap();
        account_bytes(&mut total, 1).unwrap();
        for size in [1, usize::MAX] {
            assert!(matches!(
                account_bytes(&mut total, size),
                Err(SasooError::OutcomeUnknown(_))
            ));
        }
    }

    #[tokio::test]
    async fn timeout_hides_the_upload_session_and_preserves_uncertainty() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/?upload_id=fixture",
            listener.local_addr().unwrap()
        );
        let error = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(url)
            .timeout(Duration::from_millis(100))
            .send()
            .await
            .unwrap_err();
        assert!(error.is_timeout());
        let error = transport_error(error);
        assert!(matches!(error, SasooError::OutcomeUnknown(_)));
        assert!(!error.to_string().contains("fixture"));
    }
}
