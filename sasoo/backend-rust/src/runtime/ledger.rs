//! W03 request ledger. One local ID per provider request, issued before dispatch.
//!
//! State vocabulary is shared with `figure_explain.rs`:
//! `state` is prepared, dispatched, settled, outcome_unknown or recovery_unknown;
//! `terminal` is complete, incomplete or conflicting.
use crate::{
    analysis::pricing::{KnownUsage, reported_usage},
    error::{Result, SasooError},
    providers::types::{NewRequestSpec, ProviderOutcome, RequestOutcome, RequestSpec, UsageState},
    storage::db::{Db, db_sql_error},
    types::{Json, LocalRequestId, PublicationScope, UtcMillis},
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub type RequestScope = PublicationScope;

pub struct PreparedRequest {
    pub spec: RequestSpec,
}

/// Frozen app-side ceiling for one approved validation run. PDF and image tokens
/// must be included in max_input_tokens before this policy can be used.
#[derive(Clone, Debug)]
pub struct LiveBudget {
    pub policy_version: String,
    pub config_sha256: [u8; 32],
    pub source_sha256: [u8; 32],
    pub provider: crate::types::ProviderId,
    pub model: String,
    pub max_requests: u32,
    pub max_input_tokens: u64,
    pub max_output_tokens: u32,
    pub input_usd_per_million: Decimal,
    pub output_usd_per_million: Decimal,
    pub max_usd: Decimal,
    pub one_shot_epoch: Option<crate::types::KeyEpoch>,
    pub production: bool,
}

#[derive(Clone, Copy)]
enum LiveAdmissionKind {
    Inference,
    GeminiFiles,
}

impl LiveBudget {
    pub(crate) fn check_reservation(&self, spec: &NewRequestSpec) -> Result<Decimal> {
        self.reservation(spec)
    }

    fn policy_is_valid(&self) -> bool {
        self.max_requests > 0
            && self.max_input_tokens > 0
            && self.max_output_tokens > 0
            && self.policy_version.len() == 64
            && self
                .policy_version
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && self.input_usd_per_million >= Decimal::ZERO
            && self.output_usd_per_million >= Decimal::ZERO
            && self.max_usd > Decimal::ZERO
    }

    fn files_reservation(&self, spec: &NewRequestSpec) -> Result<Decimal> {
        if !spec.single_attempt
            || spec.provider != crate::types::ProviderId::Gemini
            || self.provider != crate::types::ProviderId::Gemini
            || spec.model != self.model
            || spec.service_tier.is_some()
            || spec.max_output_tokens != Some(1)
            || spec.schema.is_some()
            || spec.effort.is_some()
            || !matches!(
                spec.instructions.as_deref(),
                Some("gemini_files_upload" | "gemini_files_poll")
            )
            || !self.policy_is_valid()
        {
            return Err(SasooError::BudgetBlocked(
                "Gemini Files request is outside the frozen budget policy".into(),
            ));
        }
        Ok(Decimal::ZERO)
    }

    fn reservation(&self, spec: &NewRequestSpec) -> Result<Decimal> {
        if !spec.single_attempt
            || spec.provider != self.provider
            || spec.model != self.model
            || spec.service_tier.is_some()
            || spec
                .max_output_tokens
                .is_none_or(|n| n == 0 || n > self.max_output_tokens)
            || !self.policy_is_valid()
        {
            return Err(SasooError::BudgetBlocked(
                "Live request is outside the frozen budget policy".into(),
            ));
        }
        let input = Decimal::from(self.max_input_tokens)
            .checked_mul(self.input_usd_per_million)
            .ok_or_else(|| SasooError::BudgetBlocked("Input reservation overflows".into()))?;
        let output = Decimal::from(self.max_output_tokens)
            .checked_mul(self.output_usd_per_million)
            .ok_or_else(|| SasooError::BudgetBlocked("Output reservation overflows".into()))?;
        input
            .checked_add(output)
            .and_then(|n| n.checked_div(Decimal::from(1_000_000)))
            .filter(|n| *n > Decimal::ZERO)
            .ok_or_else(|| SasooError::BudgetBlocked("Live reservation is unavailable".into()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayReceipt {
    pub request_id: LocalRequestId,
    /// False when the same spool bytes were already recorded.
    pub inserted: bool,
}

/// Immutable spool record. `received_at` stays out so a re-delivered
/// identical response hashes to the same event.
#[derive(Serialize, Deserialize)]
struct SpoolRecord {
    request_id: LocalRequestId,
    remote_id: Option<String>,
    terminal: String,
    content: Option<Json>,
    usage: Json,
    raw_response_b64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permit: Option<(String, String)>,
}

pub struct Ledger {
    db: Db,
    spool_root: PathBuf,
}

pub(crate) const DEFAULT_MONTHLY_BUDGET_USD: i64 = 50;

fn is_confirmed_http_error_event(
    req_state: &str,
    terminal: Option<&str>,
    permit_state: &str,
    payload_json: Option<&str>,
) -> bool {
    if req_state != "settled" || terminal != Some("incomplete") || permit_state == "remote_unknown"
    {
        return false;
    }
    let Some(payload) = payload_json.and_then(|s| serde_json::from_str::<Json>(s).ok()) else {
        return false;
    };
    let status = payload
        .get("content")
        .and_then(|c| c.get("http_status"))
        .and_then(Json::as_u64);
    let reason = payload
        .get("usage")
        .and_then(|u| u.get("reason"))
        .and_then(Json::as_str);
    matches!(status, Some(400..=599) if !matches!(status, Some(408 | 504)))
        && reason == Some("http_error")
}

/// Enforce the monthly USD ceiling (default $50 USD, or `settings.monthly_budget_usd`)
/// across legacy `analysis_results` and runtime `runtime_permits` for the current UTC month.
pub(crate) fn check_monthly_budget_tx(
    conn: &rusqlite::Connection,
    upcoming_reserve: Decimal,
) -> Result<()> {
    let has_settings: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='settings')",
            [],
            |r| r.get(0),
        )
        .map_err(db_sql_error)?;
    let raw_limit: Option<String> = if has_settings {
        conn.query_row(
            "SELECT value FROM settings WHERE key='monthly_budget_usd'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_sql_error)?
    } else {
        None
    };
    let limit = match raw_limit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(text) => {
            let parsed = text.parse::<Decimal>().map_err(|_| {
                SasooError::BudgetBlocked("월간 예산 한도 설정값이 올바르지 않습니다.".into())
            })?;
            if parsed <= Decimal::ZERO {
                return Err(SasooError::BudgetBlocked(
                    "월간 예산 한도 설정값은 0보다 커야 합니다.".into(),
                ));
            }
            parsed
        }
        None => Decimal::from(DEFAULT_MONTHLY_BUDGET_USD),
    };
    let month: String = conn
        .query_row("SELECT strftime('%Y-%m','now')", [], |r| r.get(0))
        .map_err(db_sql_error)?;
    let mut spent = Decimal::ZERO;

    let has_legacy: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='analysis_results')",
            [],
            |r| r.get(0),
        )
        .map_err(db_sql_error)?;
    if has_legacy {
        let legacy_sum: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(cost_usd), 0.0)
                 FROM analysis_results
                 WHERE phase != 'error'
                   AND COALESCE(input_hash, '') NOT GLOB 'rust-export:*'
                   AND cost_usd > 0
                   AND strftime('%Y-%m', created_at) = ?1",
                [&month],
                |r| r.get(0),
            )
            .map_err(db_sql_error)?;
        if legacy_sum.is_finite() && legacy_sum > 0.0 {
            let dec = Decimal::from_str_exact(&format!("{legacy_sum:.8}"))
                .unwrap_or_else(|_| Decimal::from(legacy_sum.ceil() as i64));
            spent = spent.checked_add(dec).ok_or_else(|| {
                SasooError::BudgetBlocked("월간 비용 합계가 범위를 초과했습니다.".into())
            })?;
        }
    }

    let has_permits: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runtime_permits')
             AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runtime_requests')",
            [],
            |r| r.get(0),
        )
        .map_err(db_sql_error)?;
    if has_permits {
        let mut stmt = conn
            .prepare(
                "SELECT r.request_id, p.reservation_decimal, p.state, r.state, r.terminal, r.spec_json,
                        (SELECT COUNT(*) FROM runtime_usage_events u WHERE u.request_id=r.request_id),
                        (SELECT u.usage_state FROM runtime_usage_events u WHERE u.request_id=r.request_id LIMIT 1),
                        (SELECT u.payload_json FROM runtime_usage_events u WHERE u.request_id=r.request_id LIMIT 1)
                 FROM runtime_permits p
                 JOIN runtime_requests r ON r.request_id = p.request_id
                 WHERE strftime('%Y-%m', COALESCE(r.dispatched_at_ms, r.created_at_ms)/1000.0, 'unixepoch') = ?1
                   AND NOT (
                     json_valid(r.spec_json)
                     AND json_extract(r.spec_json,'$.spec.instructions') IN ('gemini_files_upload','gemini_files_poll')
                   )",
            )
            .map_err(db_sql_error)?;
        let rows = stmt
            .query_map([&month], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            })
            .map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_sql_error)?;
        drop(stmt);
        for (
            req_id,
            amount,
            permit_state,
            req_state,
            terminal,
            spec_json,
            event_count,
            usage_state,
            payload_json,
        ) in rows
        {
            if is_confirmed_http_error_event(
                &req_state,
                terminal.as_deref(),
                &permit_state,
                (event_count == 1)
                    .then_some(payload_json.as_deref())
                    .flatten(),
            ) {
                continue;
            }
            let reserved = match amount.as_deref() {
                Some(text) => {
                    let v = text.parse::<Decimal>().map_err(|_| {
                        SasooError::BudgetBlocked("기존 요청 예약 금액이 올바르지 않습니다.".into())
                    })?;
                    if v < Decimal::ZERO {
                        return Err(SasooError::BudgetBlocked(
                            "기존 요청 예약 금액이 음수입니다.".into(),
                        ));
                    }
                    v
                }
                None => {
                    if matches!(
                        permit_state.as_str(),
                        "reserved" | "remote_unknown" | "settled_usage_unknown" | "over_budget"
                    ) {
                        return Err(SasooError::BudgetBlocked(
                            "기존 요청 예약 금액을 확인할 수 없어 월간 예산을 검증하지 못했습니다."
                                .into(),
                        ));
                    }
                    Decimal::ZERO
                }
            };
            let charged = if permit_state == "settled_known"
                && req_state == "settled"
                && terminal.as_deref() == Some("complete")
                && event_count == 1
                && usage_state.as_deref() == Some("reported")
            {
                payload_json
                    .as_deref()
                    .and_then(|p| settled_known_actual_cost(&req_id, &spec_json, p, reserved))
                    .unwrap_or(reserved)
            } else if matches!(
                permit_state.as_str(),
                "reserved" | "remote_unknown" | "settled_usage_unknown" | "over_budget"
            ) {
                reserved
            } else {
                Decimal::ZERO
            };
            spent = spent.checked_add(charged).ok_or_else(|| {
                SasooError::BudgetBlocked("월간 비용 합계가 범위를 초과했습니다.".into())
            })?;
        }
    }
    if spent >= limit
        || spent
            .checked_add(upcoming_reserve)
            .is_none_or(|t| t > limit)
    {
        return Err(SasooError::BudgetBlocked(format!(
            "월간 예산 한도(${limit:.2})를 초과하여 요청을 차단했습니다 (현재 사용량: ${spent:.2})."
        )));
    }
    Ok(())
}

impl Ledger {
    pub fn open(db: Db, spool_root: PathBuf) -> Result<Self> {
        if !spool_root.is_absolute() {
            return Err(SasooError::InvalidInput(
                "Ledger spool root must be absolute".into(),
            ));
        }
        fs::create_dir_all(&spool_root)?;
        let spool_root = spool_root.canonicalize()?;
        Ok(Self { db, spool_root })
    }

    pub fn spool_root(&self) -> &Path {
        &self.spool_root
    }

    pub fn prepare_request(
        &self,
        scope: &RequestScope,
        spec: NewRequestSpec,
    ) -> Result<PreparedRequest> {
        let id = LocalRequestId(Uuid::new_v4());
        let spec_json = serde_json::to_string(&json!({"scope": scope, "spec": &spec}))
            .map_err(|_| SasooError::InvalidInput("Request spec cannot be encoded".into()))?;
        let (paper, execution, attempt, operation, import, generation) = match scope {
            PublicationScope::Analysis(s) => (
                Some(s.paper_id.0),
                Some(s.execution_id.0.to_string()),
                Some(s.attempt_id.0.to_string()),
                None,
                None,
                Some(s.generation.0),
            ),
            PublicationScope::Operation(s) => (
                Some(s.paper_id.0),
                None,
                None,
                Some(s.operation_id.to_string()),
                None,
                None,
            ),
            PublicationScope::Import(s) => {
                (None, None, None, None, Some(s.import_id.to_string()), None)
            }
        };
        let created = now()?;
        self.db.blocking_call(move |conn| {
            conn.execute(
                "INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,operation_id,import_id,generation,state,spec_json,created_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,'prepared',?8,?9)",
                params![id.0.to_string(), paper, execution, attempt, operation, import, generation, spec_json, created],
            )
            .map_err(db_sql_error)?;
            Ok(())
        })?;
        Ok(PreparedRequest {
            spec: RequestSpec { id, new: spec },
        })
    }

    /// Insert, reserve, validate ownership, and dispatch in one SQLite transaction.
    /// Settled known inference requests reconcile to their verified actual cost;
    /// unknown, failed, or in-flight reservations are never released.
    /// Gemini Files upload/poll operations reserve $0 while remaining bounded by request limits.
    pub fn prepare_admit_live(
        &self,
        scope: &crate::types::CommitScope,
        owner: &str,
        worker_instance: Uuid,
        spec: NewRequestSpec,
        budget: &LiveBudget,
        wire_sha256: [u8; 32],
    ) -> Result<PreparedRequest> {
        self.prepare_admit_live_inner(
            scope,
            owner,
            worker_instance,
            spec,
            budget,
            wire_sha256,
            LiveAdmissionKind::Inference,
        )
    }

    pub(crate) fn prepare_admit_live_files(
        &self,
        scope: &crate::types::CommitScope,
        owner: &str,
        worker_instance: Uuid,
        spec: NewRequestSpec,
        budget: &LiveBudget,
        wire_sha256: [u8; 32],
    ) -> Result<PreparedRequest> {
        self.prepare_admit_live_inner(
            scope,
            owner,
            worker_instance,
            spec,
            budget,
            wire_sha256,
            LiveAdmissionKind::GeminiFiles,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_admit_live_inner(
        &self,
        scope: &crate::types::CommitScope,
        owner: &str,
        worker_instance: Uuid,
        spec: NewRequestSpec,
        budget: &LiveBudget,
        wire_sha256: [u8; 32],
        kind: LiveAdmissionKind,
    ) -> Result<PreparedRequest> {
        let reserve = match kind {
            LiveAdmissionKind::Inference => budget.reservation(&spec)?,
            LiveAdmissionKind::GeminiFiles => budget.files_reservation(&spec)?,
        };
        let id = LocalRequestId(Uuid::new_v4());
        let request = id.0.to_string();
        let scope_json = PublicationScope::Analysis(scope.clone());
        let wire_hex = wire_sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let spec_json = serde_json::to_string(&json!({"scope": scope_json, "spec": &spec, "request_sha256":wire_hex,
            "cached_input_usd_per_million":(spec.model==crate::providers::gemini::HELIUM).then_some(crate::analysis::pricing::HELIUM_CACHED_INPUT),
            "reservation_usd":reserve.to_string(),"input_usd_per_million":budget.input_usd_per_million.to_string(),
            "output_usd_per_million":budget.output_usd_per_million.to_string()}))
            .map_err(|_| SasooError::InvalidInput("Request spec cannot be encoded".into()))?;
        let scope = scope.clone();
        let owner = owner.to_owned();
        let instance = worker_instance.to_string();
        let policy = budget.clone();
        let created = now()?;
        self.db.blocking_call(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
            let valid: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_executions e JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.execution_id=?1 AND e.paper_id=?2 AND e.current_attempt_id=?3 AND e.generation=?4 AND e.state='running' AND e.cancel_requested=0 AND e.config_hash=?5 AND e.source_sha256=?6 AND a.execution_id=e.execution_id AND a.paper_id=e.paper_id AND a.generation=e.generation AND a.state='running' AND json_valid(a.worker_identity_json) AND json_extract(a.worker_identity_json,'$.owner_id')=?7 AND json_extract(a.worker_identity_json,'$.pid')=?8 AND json_extract(a.worker_identity_json,'$.instance_id')=?9 AND ar.generation=e.generation AND ar.status='running' AND ar.cancel_requested=0 AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 AND s.owner_id=?7 AND s.quiescing=0 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id))",
                params![scope.execution_id.0.to_string(),scope.paper_id.0,scope.attempt_id.0.to_string(),scope.generation.0,policy.config_sha256.as_slice(),policy.source_sha256.as_slice(),owner,std::process::id(),instance],
                |row| row.get(0),
            ).map_err(db_sql_error)?;
            if !valid { return Err(SasooError::FenceLost("Live admission lost execution ownership or frozen identity".into())); }
            if let Some(epoch) = policy.one_shot_epoch {
                let current: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_credential_epochs WHERE provider='openai' AND epoch=?1)",[epoch.0],|r|r.get(0)).map_err(db_sql_error)?;
                let unused: bool = tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM runtime_permits WHERE policy_version=?1)",[&policy.policy_version],|r|r.get(0)).map_err(db_sql_error)?;
                if !current || !unused {
                    return Err(SasooError::BudgetBlocked("The calculator approval was used or its credential changed".into()));
                }
            }
            let active: i64 = tx.query_row(
                if policy.production {
                    "SELECT COUNT(*) FROM runtime_executions e
                     LEFT JOIN analysis_runs ar ON ar.paper_id=e.paper_id
                     WHERE e.state IN ('claimed','running','cancelling','paused_for_quit')
                        OR (e.state IN ('recovery_pending','needs_reconciliation') AND ar.pid IS NOT NULL)"
                } else {
                    "SELECT COUNT(*) FROM runtime_executions WHERE state IN ('claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')"
                },
                [],
                |r| r.get(0),
            ).map_err(db_sql_error)?;
            if active != 1 { return Err(SasooError::BudgetBlocked("Live validation allows one active execution".into())); }
            let execution = scope.execution_id.0.to_string();
            // The validation worker has one live slot per DB. In production, a
            // remote_unknown permit only blocks its own execution (or unlinked permits)
            // so one interrupted paper never wedges unrelated papers.
            let occupied: bool = if policy.production {
                tx.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM runtime_permits p
                        LEFT JOIN runtime_requests r ON r.request_id = p.request_id
                        WHERE p.class = 'live_validation'
                          AND (
                            p.state = 'reserved'
                            OR (p.state = 'remote_unknown' AND (r.execution_id IS NULL OR r.execution_id = ?1))
                          )
                    )",
                    [&execution],
                    |r| r.get(0),
                )
            } else {
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime_permits
                     WHERE class IN ('live_validation','interactive') AND state IN ('reserved','remote_unknown'))",
                    [],
                    |r| r.get(0),
                )
            }
            .map_err(db_sql_error)?;
            if occupied {
                return Err(SasooError::BudgetBlocked("A live request is in flight or awaits reconciliation".into()));
            }
            let reused: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_permits p LEFT JOIN runtime_requests r ON r.request_id=p.request_id
                 WHERE p.policy_version=?1 AND r.execution_id IS NOT ?2)",
                params![policy.policy_version,execution], |r| r.get(0),
            ).map_err(db_sql_error)?;
            if reused {
                return Err(SasooError::BudgetBlocked("Live approval belongs to another execution".into()));
            }
            let blocked: bool = tx.query_row(
                if policy.production {
                    "SELECT EXISTS(SELECT 1 FROM runtime_requests r LEFT JOIN runtime_permits p ON p.request_id=r.request_id
                     WHERE r.execution_id=?1 AND (r.state IN ('outcome_unknown','recovery_unknown')
                     OR p.state IN ('over_budget','authentication_failed')))"
                } else {
                    "SELECT EXISTS(SELECT 1 FROM runtime_requests r LEFT JOIN runtime_permits p ON p.request_id=r.request_id
                     WHERE r.execution_id=?1 AND (r.state IN ('outcome_unknown','recovery_unknown')
                     OR p.state IN ('over_budget','authentication_failed','rate_limited')))"
                },
                [&execution], |r| r.get(0),
            ).map_err(db_sql_error)?;
            if blocked {
                return Err(SasooError::BudgetBlocked("A prior live request blocked this execution".into()));
            }
            if policy.production {
                check_monthly_budget_tx(&tx, reserve)?;
            }
            let mut stmt = tx.prepare(
                "SELECT p.request_id,p.reservation_decimal,p.policy_version,p.state,r.state,r.terminal,
                        CASE WHEN (p.state='settled_known' AND r.state='settled' AND r.terminal='complete')
                               OR (r.state='settled' AND r.terminal='incomplete' AND p.state!='remote_unknown')
                             THEN r.spec_json END
                 FROM runtime_permits p
                 JOIN runtime_requests r ON r.request_id=p.request_id
                 WHERE r.execution_id=?1"
            ).map_err(db_sql_error)?;
            let existing = stmt.query_map([&execution], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            }).map_err(db_sql_error)?
                .collect::<rusqlite::Result<Vec<_>>>().map_err(db_sql_error)?;
            drop(stmt);
            if existing.len() >= policy.max_requests as usize { return Err(SasooError::BudgetBlocked("Live request count limit reached".into())); }
            let mut spent = Decimal::ZERO;
            for (req_id, amount, version, permit_state, req_state, terminal, req_spec_json) in existing {
                if version != policy.policy_version { return Err(SasooError::BudgetBlocked("Live budget policy changed during this execution".into())); }
                let reserved = amount.ok_or_else(|| SasooError::BudgetBlocked("Existing live reservation is unknown".into()))?
                    .parse::<Decimal>().map_err(|_| SasooError::BudgetBlocked("Existing live reservation is invalid".into()))?;
                if reserved < Decimal::ZERO {
                    return Err(SasooError::BudgetBlocked("Existing live reservation is invalid".into()));
                }
                let charged = if policy.production
                    && req_state == "settled"
                    && terminal.as_deref() == Some("incomplete")
                    && permit_state != "remote_unknown"
                {
                    let event_count: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM runtime_usage_events WHERE request_id=?1",
                        [&req_id],
                        |r| r.get(0),
                    ).map_err(db_sql_error)?;
                    let payload = if event_count == 1 {
                        tx.query_row(
                            "SELECT payload_json FROM runtime_usage_events WHERE request_id=?1",
                            [&req_id],
                            |r| r.get::<_, Option<String>>(0),
                        ).optional().map_err(db_sql_error)?.flatten()
                    } else {
                        None
                    };
                    if is_confirmed_http_error_event(
                        &req_state,
                        terminal.as_deref(),
                        &permit_state,
                        payload.as_deref(),
                    ) {
                        Decimal::ZERO
                    } else {
                        reserved
                    }
                } else if permit_state == "settled_known"
                    && req_state == "settled"
                    && terminal.as_deref() == Some("complete")
                {
                    let event_count: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM runtime_usage_events WHERE request_id=?1",
                        [&req_id],
                        |r| r.get(0),
                    ).map_err(db_sql_error)?;
                    let event = if event_count == 1 {
                        tx.query_row(
                            "SELECT usage_state,payload_json FROM runtime_usage_events WHERE request_id=?1",
                            [&req_id],
                            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)),
                        ).optional().map_err(db_sql_error)?
                    } else {
                        None
                    };
                    match (req_spec_json.as_deref(), event) {
                        (Some(spec_text), Some((Some(usage_state), Some(payload_text))))
                            if usage_state == "reported" =>
                        {
                            settled_known_actual_cost(&req_id, spec_text, &payload_text, reserved)
                                .unwrap_or(reserved)
                        }
                        _ => reserved,
                    }
                } else {
                    reserved
                };
                spent = spent.checked_add(charged).ok_or_else(|| SasooError::BudgetBlocked("Live budget sum overflows".into()))?;
            }
            if spent.checked_add(reserve).is_none_or(|total| total > policy.max_usd) {
                return Err(SasooError::BudgetBlocked("Next live request exceeds the approved USD ceiling".into()));
            }
            tx.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json,created_at_ms,dispatched_at_ms) VALUES(?1,?2,?3,?4,?5,'dispatched',?6,?7,?7)",
                params![request,scope.paper_id.0,execution,scope.attempt_id.0.to_string(),scope.generation.0,spec_json,created]).map_err(db_sql_error)?;
            tx.execute("INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms) VALUES(?1,?2,'live_validation',?3,?4,'reserved',?5)",
                params![request,format!("{:?}",policy.provider).to_ascii_lowercase(),reserve.to_string(),policy.policy_version,created]).map_err(db_sql_error)?;
            tx.commit().map_err(db_sql_error)
        })?;
        Ok(PreparedRequest {
            spec: RequestSpec { id, new: spec },
        })
    }

    /// Keep the original reservation and the reported usage as separate durable
    /// records. A reported excess blocks every later request in this execution.
    pub fn settle_live_permit(
        &self,
        id: LocalRequestId,
        outcome: &ProviderOutcome,
        budget: &LiveBudget,
    ) -> Result<()> {
        let state = match &outcome.usage {
            _ if outcome.terminal == RequestOutcome::OutcomeUnknown => "remote_unknown",
            _ if outcome.terminal == RequestOutcome::Failed => {
                match crate::providers::types::http_status(outcome) {
                    Some(401 | 403) => "authentication_failed",
                    Some(429) => "rate_limited",
                    Some(408 | 504) => "remote_unknown",
                    _ => "settled_usage_unknown",
                }
            }
            UsageState::Known(usage) => {
                let output_cost = match &usage.output_modalities {
                    Some(m) if m.image_tokens > 0 => {
                        let image_rate = budget.output_usd_per_million.max(Decimal::from(30));
                        let text_thought =
                            m.text_tokens.checked_add(m.thought_tokens).ok_or_else(|| {
                                SasooError::BudgetBlocked(
                                    "Reported live usage cost overflows".into(),
                                )
                            })?;
                        Decimal::from(text_thought)
                            .checked_mul(budget.output_usd_per_million)
                            .and_then(|t| {
                                Decimal::from(m.image_tokens)
                                    .checked_mul(image_rate)
                                    .and_then(|img| t.checked_add(img))
                            })
                    }
                    _ => Decimal::from(usage.tokens_out).checked_mul(budget.output_usd_per_million),
                };
                let actual = Decimal::from(usage.tokens_in)
                    .checked_mul(budget.input_usd_per_million)
                    .and_then(|n| output_cost.and_then(|o| n.checked_add(o)))
                    .and_then(|n| n.checked_div(Decimal::from(1_000_000)))
                    .ok_or_else(|| {
                        SasooError::BudgetBlocked("Reported live usage cost overflows".into())
                    })?;
                let reserved = Decimal::from(budget.max_input_tokens)
                    .checked_mul(budget.input_usd_per_million)
                    .and_then(|n| {
                        Decimal::from(budget.max_output_tokens)
                            .checked_mul(budget.output_usd_per_million)
                            .and_then(|o| n.checked_add(o))
                    })
                    .and_then(|n| n.checked_div(Decimal::from(1_000_000)))
                    .ok_or_else(|| {
                        SasooError::BudgetBlocked("Live reservation overflows".into())
                    })?;
                if usage.tokens_in > budget.max_input_tokens
                    || usage.tokens_out > u64::from(budget.max_output_tokens)
                    || actual > reserved
                {
                    "over_budget"
                } else {
                    "settled_known"
                }
            }
            _ => "settled_usage_unknown",
        };
        self.append_with_permit(id, outcome, Some(("live_validation", state)))?;
        if state == "over_budget" {
            return Err(SasooError::BudgetBlocked(
                "Provider reported usage above the live reservation; stop further requests".into(),
            ));
        }
        Ok(())
    }

    /// Grants the single dispatch. A second call is a conflict, never a re-send.
    pub fn mark_dispatched(&self, id: LocalRequestId) -> Result<()> {
        let request = id.0.to_string();
        let at = now()?;
        self.db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            let state = request_state(&tx, &request)?;
            if state != "prepared" {
                return Err(SasooError::Conflict(format!(
                    "Request is {state}, not prepared"
                )));
            }
            tx.execute(
                "UPDATE runtime_requests SET state='dispatched',dispatched_at_ms=?1 WHERE request_id=?2 AND state='prepared'",
                params![at, request],
            )
            .map_err(db_sql_error)?;
            tx.commit().map_err(db_sql_error)
        })
    }

    /// Admit a provider attempt only while the server and worker still own the run.
    pub fn admit_analysis(
        &self,
        id: LocalRequestId,
        scope: &crate::types::CommitScope,
        owner: &str,
        worker_instance: Uuid,
    ) -> Result<()> {
        let owner = owner.to_owned();
        let pid = std::process::id();
        let scope = scope.clone();
        let request = id.0.to_string();
        let at = now()?;
        self.db.blocking_call(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
            let valid: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_requests r JOIN runtime_executions e ON e.execution_id=r.execution_id JOIN runtime_attempts a ON a.attempt_id=r.attempt_id JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 JOIN papers ON papers.id=e.paper_id WHERE r.request_id=?1 AND r.state='prepared' AND r.paper_id=?2 AND r.execution_id=?3 AND r.attempt_id=?4 AND r.generation=?5 AND s.owner_id=?6 AND s.quiescing=0 AND e.paper_id=r.paper_id AND e.current_attempt_id=r.attempt_id AND e.generation=r.generation AND e.state='running' AND e.cancel_requested=0 AND a.execution_id=e.execution_id AND a.paper_id=e.paper_id AND a.generation=e.generation AND a.state='running' AND json_extract(a.worker_identity_json,'$.owner_id')=?6 AND json_extract(a.worker_identity_json,'$.pid')=?7 AND json_extract(a.worker_identity_json,'$.instance_id')=?8 AND ar.generation=e.generation AND ar.status='running' AND ar.cancel_requested=0 AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id))",
                params![request,scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0,owner,pid,worker_instance.to_string()], |row| row.get(0),
            ).map_err(db_sql_error)?;
            if !valid { return Err(SasooError::FenceLost("Provider admission lost execution ownership".into())); }
            let changed = tx.execute("UPDATE runtime_requests SET state='dispatched',dispatched_at_ms=?1 WHERE request_id=?2 AND state='prepared'", params![at,request]).map_err(db_sql_error)?;
            if changed != 1 { return Err(SasooError::FenceLost("Provider request was already dispatched".into())); }
            tx.commit().map_err(db_sql_error)
        })
    }

    /// Writes the durable spool file first, then records it. A crash between
    /// the two is repaired by `replay_spool` on the same file.
    pub fn append_outcome(&self, id: LocalRequestId, outcome: &ProviderOutcome) -> Result<()> {
        self.append_with_permit(id, outcome, None)
    }

    // An interrupted waiter has no provider event. Leave the slot for a late report.
    pub(super) fn interrupt_waiter(&self, id: LocalRequestId) -> Result<()> {
        self.db.blocking_call(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
            let request = id.0.to_string();
            let changed = tx.execute("UPDATE runtime_requests SET state='outcome_unknown',terminal='incomplete' WHERE request_id=?1 AND state='dispatched'", [&request]).map_err(db_sql_error)?;
            if changed == 1 {
                tx.execute("UPDATE runtime_permits SET state='remote_unknown' WHERE request_id=?1 AND state='reserved'", [&request]).map_err(db_sql_error)?;
            }
            tx.commit().map_err(db_sql_error)
        })
    }

    pub(super) fn append_with_permit(
        &self,
        id: LocalRequestId,
        outcome: &ProviderOutcome,
        permit: Option<(&str, &str)>,
    ) -> Result<()> {
        let terminal = terminal_name(outcome.terminal)?;
        let request = id.0.to_string();
        let state = self
            .db
            .blocking_call(move |conn| request_state(conn, &request))?;
        if state == "prepared" {
            return Err(SasooError::Incomplete(
                "Outcome has no recorded dispatch".into(),
            ));
        }
        let record = SpoolRecord {
            request_id: id,
            remote_id: outcome.remote_id.clone(),
            terminal: terminal.into(),
            content: outcome.content.clone(),
            usage: usage_json(&outcome.usage),
            raw_response_b64: B64.encode(&outcome.raw_response),
            permit: permit.map(|(class, state)| (class.into(), state.into())),
        };
        let bytes = serde_json::to_vec(&record)
            .map_err(|_| SasooError::InvalidInput("Outcome cannot be encoded".into()))?;
        let path = self.write_immutable(&format!("{}-{}.json", id.0, hex(&bytes)), &bytes)?;
        self.ingest(&path, Some(outcome.received_at))?;
        Ok(())
    }

    /// Records one spool file again after a restart. Idempotent per file.
    pub fn replay_spool(&self, path: &Path) -> Result<ReplayReceipt> {
        self.ingest(path, None)
    }

    fn ingest(&self, path: &Path, received_at: Option<UtcMillis>) -> Result<ReplayReceipt> {
        let path = path.canonicalize()?;
        if path.parent() != Some(self.spool_root.as_path()) || !path.is_file() {
            return Err(SasooError::Forbidden(
                "Outcome must be a ledger spool file".into(),
            ));
        }
        let bytes = fs::read(&path)?;
        let record: SpoolRecord = serde_json::from_slice(&bytes)
            .map_err(|_| SasooError::Incomplete("Spool record is invalid".into()))?;
        let event = hex(&bytes);
        let name = format!("{}-{event}.json", record.request_id.0);
        if path.file_name().and_then(|s| s.to_str()) != Some(name.as_str()) {
            return Err(SasooError::Incomplete(
                "Spool event hash does not match its bytes".into(),
            ));
        }
        let payload = String::from_utf8(bytes)
            .map_err(|_| SasooError::Incomplete("Spool is not UTF-8".into()))?;
        let usage_state = record
            .usage
            .get("state")
            .and_then(Json::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let id = record.request_id;
        let received = match received_at {
            Some(at) => at,
            None => now()?,
        };
        let settled = now()?;
        self.db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            let request = id.0.to_string();
            let state = request_state(&tx, &request)?;
            if state == "prepared" {
                return Err(SasooError::Incomplete(
                    "Outcome has no recorded dispatch".into(),
                ));
            }
            let inserted = tx
                .execute(
                    "INSERT INTO runtime_usage_events(event_id,request_id,event_hash,payload_json,usage_state,received_at_ms) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(request_id,event_hash) DO NOTHING",
                    params![Uuid::new_v4().to_string(), request, event, payload, usage_state, received],
                )
                .map_err(db_sql_error)?;
            if inserted == 0 {
                tx.commit().map_err(db_sql_error)?;
                return Ok(ReplayReceipt { request_id: id, inserted: false });
            }
            let count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM runtime_usage_events WHERE request_id=?1",
                    [&request],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)?;
            let terminal = if count > 1 { "conflicting" } else { record.terminal.as_str() };
            if count > 1 {
                tx.execute(
                    "UPDATE runtime_usage_events SET usage_state='conflicting' WHERE request_id=?1",
                    [&request],
                )
                .map_err(db_sql_error)?;
                tx.execute("UPDATE runtime_permits SET state='remote_unknown' WHERE request_id=?1 AND class IN ('interactive','live_validation')", [&request]).map_err(db_sql_error)?;
            } else if let Some((class, target)) = record.permit {
                // Replay must commit usage, request and reservation together.
                if !matches!(class.as_str(), "interactive" | "live_validation")
                    || !matches!(target.as_str(), "remote_unknown" | "settled_known" | "settled_usage_unknown" | "failed" | "authentication_failed" | "rate_limited" | "over_budget")
                    || (record.terminal == "unknown" && target != "remote_unknown")
                    || (target == "settled_known" && (usage_state != "reported" || reported_usage(&record.usage).is_err())) {
                    return Err(SasooError::Incomplete("Invalid permit outcome".into()));
                }
                // A user may reconcile a request before its late response arrives. The response can
                // correct the charge, but it must not lock the request again or stop startup.
                let changed = tx.execute("UPDATE runtime_permits SET state=CASE WHEN state='settled_usage_unknown' AND ?1='remote_unknown' THEN state ELSE ?1 END
                    WHERE request_id=?2 AND class=?3 AND state IN ('reserved','remote_unknown','settled_usage_unknown')",params![target,request,class]).map_err(db_sql_error)?;
                if changed != 1 {
                    return Err(SasooError::Conflict("Permit is missing or already settled".into()));
                }
            }
            let next = if terminal == "conflicting"
                || (record.terminal == "unknown" && state != "settled")
            {
                "outcome_unknown"
            } else {
                "settled"
            };
            let stored_terminal = if terminal == "unknown" { "incomplete" } else { terminal };
            let changed = tx
                .execute(
                    "UPDATE runtime_requests SET state=CASE WHEN state='recovery_unknown' THEN state ELSE ?1 END,terminal=?2,remote_id=COALESCE(remote_id,?3),response_ref=COALESCE(response_ref,?4),settled_at_ms=?5 WHERE request_id=?6",
                    params![next, stored_terminal, record.remote_id, name, settled, request],
                )
                .map_err(db_sql_error)?;
            if changed != 1 {
                return Err(SasooError::Conflict("Ledger request disappeared".into()));
            }
            tx.commit().map_err(db_sql_error)?;
            Ok(ReplayReceipt { request_id: id, inserted: true })
        })
    }

    fn write_immutable(&self, name: &str, bytes: &[u8]) -> Result<PathBuf> {
        let target = self.spool_root.join(name);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(SasooError::Forbidden(
                    "Spool target is not a regular file".into(),
                ));
            }
            if fs::read(&target)? != bytes {
                return Err(SasooError::Conflict(
                    "Immutable spool bytes conflict".into(),
                ));
            }
            return Ok(target);
        }
        let pending = self.spool_root.join(format!(".pending-{}", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        match fs::hard_link(&pending, &target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if fs::read(&target)? != bytes {
                    fs::remove_file(&pending)?;
                    return Err(SasooError::Conflict(
                        "Immutable spool bytes conflict".into(),
                    ));
                }
            }
            Err(e) => return Err(e.into()),
        }
        fs::remove_file(pending)?;
        crate::storage::durability::sync_directory(&self.spool_root)?;
        Ok(target)
    }
}

fn settled_known_actual_cost(
    request_id: &str,
    spec_json: &str,
    payload_json: &str,
    reserved: Decimal,
) -> Option<Decimal> {
    let spec: Json = serde_json::from_str(spec_json).ok()?;
    let payload: Json = serde_json::from_str(payload_json).ok()?;
    if payload.get("request_id").and_then(Json::as_str) != Some(request_id)
        || payload.get("terminal").and_then(Json::as_str) != Some("complete")
    {
        return None;
    }
    let model = spec
        .get("spec")
        .and_then(|s| s.get("model"))
        .and_then(Json::as_str)?;
    let usage_value = payload.get("usage")?;
    if usage_value.get("state").and_then(Json::as_str) != Some("reported") {
        return None;
    }
    let usage = reported_usage(usage_value).ok()?;
    let parse_rate = |name: &str| -> Option<Decimal> {
        let rate = match spec.get(name)? {
            Json::String(s) => Decimal::from_str_exact(s).ok()?,
            Json::Number(n) => Decimal::from_str_exact(&n.to_string()).ok()?,
            _ => return None,
        };
        (rate >= Decimal::ZERO).then_some(rate)
    };
    let input_rate = parse_rate("input_usd_per_million")?;
    let output_rate = parse_rate("output_usd_per_million")?;
    let cached = if model == crate::providers::gemini::HELIUM {
        usage.tokens_cached.unwrap_or(0)
    } else {
        0
    };
    let ordinary_in = usage.tokens_in.checked_sub(cached)?;
    let mut input_cost = Decimal::from(ordinary_in).checked_mul(input_rate)?;
    if cached > 0 {
        let cached_rate = parse_rate("cached_input_usd_per_million")?;
        input_cost = input_cost.checked_add(Decimal::from(cached).checked_mul(cached_rate)?)?;
    }
    let parsed_modalities = match usage_value.get("output_modalities") {
        None | Some(Json::Null) => None,
        Some(value) => {
            let obj = value.as_object()?;
            let total_output_tokens = obj.get("total_output_tokens")?.as_u64()?;
            let thought_tokens = obj.get("thought_tokens")?.as_u64()?;
            let text_tokens = obj.get("text_tokens")?.as_u64()?;
            let image_tokens = obj.get("image_tokens")?.as_u64()?;
            if text_tokens.checked_add(image_tokens)? != total_output_tokens
                || total_output_tokens.checked_add(thought_tokens)? != usage.tokens_out
            {
                return None;
            }
            Some((text_tokens, thought_tokens, image_tokens))
        }
    };
    let modalities = match (&usage.output_modalities, parsed_modalities) {
        (Some(a), Some((text, thought, image))) => {
            if a.text_tokens != text || a.thought_tokens != thought || a.image_tokens != image {
                return None;
            }
            Some((text, thought, image))
        }
        (Some(a), None) => Some((a.text_tokens, a.thought_tokens, a.image_tokens)),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let output_cost = match modalities {
        Some((text_tokens, thought_tokens, image_tokens)) if image_tokens > 0 => {
            let image_rate = output_rate.max(Decimal::from(30));
            let text_thought = text_tokens.checked_add(thought_tokens)?;
            Decimal::from(text_thought)
                .checked_mul(output_rate)?
                .checked_add(Decimal::from(image_tokens).checked_mul(image_rate)?)?
        }
        _ => Decimal::from(usage.tokens_out).checked_mul(output_rate)?,
    };
    let actual = input_cost
        .checked_add(output_cost)?
        .checked_div(Decimal::from(1_000_000))?;
    (actual >= Decimal::ZERO && actual <= reserved).then_some(actual)
}

fn request_state(conn: &rusqlite::Connection, request: &str) -> Result<String> {
    conn.query_row(
        "SELECT state FROM runtime_requests WHERE request_id=?1",
        [request],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_sql_error)?
    .ok_or_else(|| SasooError::NotFound("Ledger request ID is not registered".into()))
}

/// Spool name of a terminal outcome. "unknown" is stored as terminal=incomplete
/// with state=outcome_unknown.
fn terminal_name(outcome: RequestOutcome) -> Result<&'static str> {
    match outcome {
        RequestOutcome::Completed => Ok("complete"),
        RequestOutcome::Incomplete | RequestOutcome::Failed => Ok("incomplete"),
        RequestOutcome::OutcomeUnknown => Ok("unknown"),
        RequestOutcome::NotDispatched | RequestOutcome::InFlight => Err(SasooError::InvalidInput(
            "Only a terminal outcome can be appended".into(),
        )),
    }
}

fn usage_json(usage: &UsageState) -> Json {
    match usage {
        UsageState::Known(KnownUsage {
            tokens_in,
            tokens_out,
            tokens_cached,
            tokens_cache_write,
            output_modalities,
        }) => {
            let mut value = json!({
                "state": "reported",
                "tokens_in": tokens_in,
                "tokens_out": tokens_out,
                "tokens_cached": tokens_cached,
                "tokens_cache_write": tokens_cache_write,
            });
            if let Some(m) = output_modalities {
                value["output_modalities"] = json!({
                    "total_output_tokens": m.total_output_tokens,
                    "thought_tokens": m.thought_tokens,
                    "text_tokens": m.text_tokens,
                    "image_tokens": m.image_tokens,
                });
            }
            value
        }
        UsageState::Unknown { reason } => json!({"state": "unknown", "reason": reason}),
        UsageState::Conflicting { event_ids } => {
            json!({"state": "conflicting", "event_ids": event_ids})
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn now() -> Result<UtcMillis> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SasooError::Internal("Clock predates the Unix epoch".into()))?
            .as_millis(),
    )
    .map_err(|_| SasooError::Internal("Clock is outside the supported range".into()))
}
