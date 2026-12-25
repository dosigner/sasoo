//! Explicit one-shot OpenAI access for the isolated development calculator.
use crate::{
    analysis::{calculator, config::ConfigSnapshot, graph::ProviderGateway},
    error::{Result, SasooError},
    providers::{
        openai,
        transport::{BoxFuture, HttpsTransport, Transport},
        types::{InputPart, NewRequestSpec, ProviderOutcome},
    },
    runtime::{gateway::LedgerGateway, ledger::LiveBudget},
    storage::{
        credentials::{CredentialManager, OsKeyStore},
        db::{Db, db_sql_error},
    },
    types::{CommitScope, Hash256, KeyEpoch, LocalRequestId, ProviderId},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};
use uuid::Uuid;

pub const FILE: &str = "live-calculator.json";
pub const CONFIG_KEY: &str = "development_live_calculator_approval";
const MODEL: &str = "gpt-6-luna";
const MAX_INPUT: usize = 1024;
const MAX_OUTPUT: u32 = 1500;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    version: u32,
    pub approval_id: Uuid,
    pub source_sha256: Hash256,
    pub request_sha256: Hash256,
    pub credential_epoch: KeyEpoch,
    root_sha256: Hash256,
}

fn blocked() -> SasooError {
    SasooError::BudgetBlocked("Calculator request does not match the live approval".into())
}

fn wire_hash(spec: &NewRequestSpec) -> Result<Hash256> {
    let body = openai::build_request(spec, "validation")?.body;
    Ok(Sha256::digest(body).into())
}

fn root_hash(root: &Path) -> Hash256 {
    Sha256::digest(root.as_os_str().as_encoded_bytes()).into()
}

impl Approval {
    pub fn new(
        root: &Path,
        snapshot: &ConfigSnapshot,
        text: &str,
        credential_epoch: KeyEpoch,
    ) -> Result<Self> {
        let spec = calculator::request(snapshot, text)?;
        let approval = Self {
            version: 1,
            approval_id: Uuid::new_v4(),
            source_sha256: snapshot.snapshot().pdf_identity.source_sha256,
            request_sha256: wire_hash(&spec)?,
            credential_epoch,
            root_sha256: root_hash(root),
        };
        approval.check_request(root, snapshot, text)?;
        Ok(approval)
    }

    pub(super) fn check_request(
        &self,
        root: &Path,
        snapshot: &ConfigSnapshot,
        text: &str,
    ) -> Result<()> {
        let spec = calculator::request(snapshot, text)?;
        let body = openai::build_request(&spec, "validation")?.body;
        if self.version != 1
            || self.approval_id.is_nil()
            || self.credential_epoch.0 <= 0
            || self.root_sha256 != root_hash(root)
            || self.source_sha256 != snapshot.snapshot().pdf_identity.source_sha256
            || self.request_sha256.as_slice() != Sha256::digest(&body).as_slice()
            || spec.provider != ProviderId::OpenAi
            || spec.model != MODEL
            || body.len() > MAX_INPUT
            || !spec.single_attempt
            || spec.store
            || spec.max_output_tokens != Some(MAX_OUTPUT)
            || spec.service_tier.is_some()
        {
            return Err(blocked());
        }
        Ok(())
    }

    fn policy_version(&self) -> String {
        format!("{:x}", Sha256::digest(self.approval_id.as_bytes()))
    }

    pub(super) fn check_unused(&self, db: &Db) -> Result<()> {
        let policy = self.policy_version();
        let used = db.blocking_call(move |conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_permits WHERE policy_version=?1)",
                [policy],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_sql_error)
        })?;
        if used {
            return Err(SasooError::BudgetBlocked(
                "Calculator live approval was already used".into(),
            ));
        }
        Ok(())
    }
}

/// Read credential metadata without decrypting a key or loading another library.
pub fn installed_epoch(db: &Db) -> Result<Option<KeyEpoch>> {
    db.blocking_call(|conn| {
        conn.query_row("SELECT epoch FROM runtime_credential_epochs WHERE provider='openai' AND epoch>0 AND EXISTS(
            SELECT 1 FROM settings WHERE key='openai_api_key' AND value LIKE 'enc:v1:%' AND value!='enc:v1:synthetic')",
            [], |r| r.get::<_, i64>(0)).optional().map(|epoch| epoch.map(KeyEpoch)).map_err(db_sql_error)
    })
}

pub(super) fn wrap(
    offline: Arc<LedgerGateway>,
    db: &Db,
    root: &Path,
    dir: &Path,
    snapshot: &ConfigSnapshot,
    text: &str,
    replay: &super::replay_input::ReplayTransport,
) -> Result<Arc<dyn ProviderGateway>> {
    let Some(expected) = snapshot.snapshot().prompt_schema_hashes.get(CONFIG_KEY) else {
        return Ok(offline);
    };
    if super::synthetic_server::read_file(root, ".sasoo-rust-development", 64)?
        != b"isolated-replay-v1\n"
        || !calculator::enabled(snapshot, text)
    {
        return Err(blocked());
    }
    let raw = super::synthetic_server::read_file(dir, FILE, 4096)?;
    if expected.as_slice() != Sha256::digest(&raw).as_slice() {
        return Err(blocked());
    }
    let approval: Approval = serde_json::from_slice(&raw).map_err(|_| blocked())?;
    approval.check_request(root, snapshot, text)?;
    approval.check_unused(db)?;
    replay.ignore_approved_response(&approval.request_sha256)?;
    let epoch = installed_epoch(db)?
        .filter(|epoch| {
            *epoch == approval.credential_epoch
                && snapshot
                    .snapshot()
                    .secret_refs
                    .iter()
                    .any(|entry| entry.provider == ProviderId::OpenAi && entry.epoch == *epoch)
        })
        .ok_or_else(|| {
            SasooError::CredentialUnavailable("The isolated OpenAI credential changed".into())
        })?;
    let budget = LiveBudget {
        policy_version: approval.policy_version(),
        config_sha256: snapshot.sha256(),
        source_sha256: approval.source_sha256,
        provider: ProviderId::OpenAi,
        model: MODEL.into(),
        max_requests: 1,
        max_input_tokens: MAX_INPUT as u64,
        max_output_tokens: MAX_OUTPUT,
        input_usd_per_million: "0.125".parse().unwrap(),
        output_usd_per_million: "0.50".parse().unwrap(),
        max_usd: "0.001".parse().unwrap(),
        one_shot_epoch: Some(epoch),
        production: false,
    };
    let credentials = Arc::new(CredentialManager::for_db(
        Arc::new(OsKeyStore),
        db.clone(),
        root,
    ));
    let transport = Arc::new(HttpsTransport::single_attempt()?);
    Ok(Arc::new(CalculatorGateway {
        offline,
        budget,
        request: approval.request_sha256,
        credentials,
        transport,
    }))
}

struct CalculatorGateway {
    offline: Arc<LedgerGateway>,
    budget: LiveBudget,
    request: Hash256,
    credentials: Arc<CredentialManager>,
    transport: Arc<dyn Transport>,
}

impl ProviderGateway for CalculatorGateway {
    fn scope(&self) -> CommitScope {
        self.offline.scope()
    }

    fn call(
        &self,
        spec: NewRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
        Box::pin(async move {
            if spec.provider != ProviderId::OpenAi
                || spec.model != MODEL
                || spec.max_output_tokens != Some(MAX_OUTPUT)
                || !spec.single_attempt
                || spec.store
                || spec.schema.is_none()
                || spec.source_identity != Some(self.budget.source_sha256)
                || !matches!(spec.input.parts.as_slice(), [InputPart::Text(_)])
                || wire_hash(&spec)? != self.request
            {
                return self.offline.call(spec).await;
            }
            let credentials = self.credentials.clone();
            let expected = self.budget.one_shot_epoch;
            let key = tokio::task::spawn_blocking(move || {
                if Some(credentials.epoch(ProviderId::OpenAi)?) != expected {
                    return Err(SasooError::CredentialUnavailable(
                        "OpenAI credential changed".into(),
                    ));
                }
                credentials.read_secret(ProviderId::OpenAi)?.ok_or_else(|| {
                    SasooError::CredentialUnavailable(
                        "Isolated OpenAI credential is missing".into(),
                    )
                })
            })
            .await
            .map_err(|_| {
                SasooError::CredentialUnavailable("OpenAI credential read failed".into())
            })??;
            LedgerGateway {
                ledger: self.offline.ledger.clone(),
                scope: self.offline.scope.clone(),
                keys: [(ProviderId::OpenAi, key)].into(),
                cancel: self.offline.cancel.clone(),
                owner_id: self.offline.owner_id.clone(),
                worker_instance_id: self.offline.worker_instance_id,
                transport: self.transport.clone(),
                live_budget: Some(self.budget.clone()),
            }
            .call(spec)
            .await
        })
    }
}
