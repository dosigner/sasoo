//! Configure paid analysis for one PDF in an isolated development library.
//! No provider requests are made by this command.
use rust_decimal::Decimal;
use sasoo_backend::{
    analysis::config::{ConfigInput, resolve_config},
    http::papers::validate_isolated_root,
    providers::gemini::HELIUM,
    runtime::interactive,
    storage::{
        credentials::{CredentialManager, OsKeyStore, SecretUpdate},
        db::{Db, DbAccess, open_db},
        paths::RuntimePaths,
    },
    types::{KeyEpoch, ProviderId, SecretRef},
};
use secrecy::SecretString;
use serde::Serialize;
use std::{
    fs,
    io::{IsTerminal, Read, Write},
    path::Path,
    sync::Arc,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const USAGE: &str = "usage: ROOT set-key openai|gemini (pipe key via stdin)\n       ROOT approve PDF_SHA256 openai|gemini MAX_REQUESTS MAX_USD MAX_OUTPUT_TOKENS [screening=openai|gemini] [citation=openai|gemini] [deep_dive=openai|gemini]\n       ROOT approve-session PAPER_ID PURPOSE MODEL_ID MAX_REQUESTS MAX_USD MAX_OUTPUT_TOKENS [IMAGE_MAX_USD]\n       ROOT revoke-session PAPER_ID PURPOSE";
const TEMPLATE: &[u8] = include_bytes!(
    "../../../docs/validation/rust-backend/remaining-work-20261117/task-d/config-openai-epoch1.json"
);

#[derive(Serialize)]
struct Approval {
    config: ConfigInput,
    approval_id: Uuid,
    max_requests: u32,
    max_usd: String,
    max_output_tokens: u32,
}

fn provider(name: &str) -> Result<ProviderId> {
    match name {
        "openai" => Ok(ProviderId::OpenAi),
        "gemini" => Ok(ProviderId::Gemini),
        _ => Err(USAGE.into()),
    }
}

fn approval(
    source: &str,
    id: ProviderId,
    assignments: &[&str],
    mut installed_epoch: impl FnMut(ProviderId) -> Result<KeyEpoch>,
    requests: &str,
    usd: &str,
    tokens: &str,
) -> Result<Approval> {
    if source.len() != 64
        || !source
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("Expected a lowercase PDF SHA-256".into());
    }
    let max_requests = requests.parse::<u32>()?;
    let max_output_tokens = tokens.parse::<u32>()?;
    let mut config: ConfigInput = serde_json::from_slice(TEMPLATE)?;
    for value in config.provider_roles.values_mut() {
        *value = id;
    }
    let mut seen = std::collections::BTreeSet::new();
    for assignment in assignments {
        let (role, name) = assignment.split_once('=').ok_or(USAGE)?;
        if !matches!(role, "screening" | "citation" | "deep_dive") || !seen.insert(role) {
            return Err(USAGE.into());
        }
        *config.provider_roles.get_mut(role).ok_or(USAGE)? = provider(name)?;
    }
    let min_requests = if id == ProviderId::Gemini { 9 } else { 6 };
    let max_tokens = if config
        .provider_roles
        .values()
        .any(|p| *p == ProviderId::Gemini)
    {
        65_536
    } else {
        128_000
    };
    if !(min_requests..=100).contains(&max_requests)
        || !(24_000..=max_tokens).contains(&max_output_tokens)
    {
        return Err(format!(
            "Expected {min_requests}..=100 requests and 24000..={max_tokens} output tokens"
        )
        .into());
    }
    if !usd.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || Decimal::from_str_exact(usd)? <= Decimal::ZERO
    {
        return Err("Expected a positive decimal USD budget".into());
    }
    for (i, byte) in config.pdf_identity.source_sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&source[2 * i..2 * i + 2], 16)?;
    }
    config.secret_refs.clear();
    let secondary = config.provider_roles.values().copied().find(|p| *p != id);
    for provider in std::iter::once(id).chain(secondary) {
        let epoch = installed_epoch(provider)?;
        if epoch.0 <= 0 {
            return Err(format!("Install the {provider:?} key first").into());
        }
        config.secret_refs.push(SecretRef { provider, epoch });
    }
    for (role, provider) in &config.provider_roles {
        let (model, effort) = match provider {
            ProviderId::OpenAi => ("gpt-6-luna", None),
            ProviderId::Gemini => (
                HELIUM,
                Some(sasoo_backend::analysis::model_registry::helium_effort(role).to_owned()),
            ),
            ProviderId::Anthropic => (
                sasoo_backend::providers::anthropic::MODEL,
                Some(sasoo_backend::analysis::model_registry::claude_effort(role).to_owned()),
            ),
        };
        config.models.insert(role.clone(), model.to_owned());
        config.efforts.insert(role.clone(), effort);
    }
    config.limits.insert("single_attempt".into(), 1);
    resolve_config(&config)?;
    Ok(Approval {
        config,
        approval_id: Uuid::new_v4(),
        max_requests,
        max_usd: usd.to_owned(),
        max_output_tokens,
    })
}

fn save(root: &Path, approval: &Approval) -> Result<()> {
    let dir = root.join("live-analysis");
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut private = builder;
        private.mode(0o700);
        private
    };
    if let Err(e) = builder.create(&dir)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    if !dir.symlink_metadata()?.is_dir() || dir.canonicalize()? != dir {
        return Err("Invalid live-analysis directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if dir.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err("The live-analysis directory must be private (0700)".into());
        }
    }
    let hash: String = approval
        .config
        .pdf_identity
        .source_sha256
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let bytes = serde_json::to_vec_pretty(approval)?;
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(dir.join(format!("{hash}.json")))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

fn read_key(input: impl Read) -> Result<SecretString> {
    let mut key = String::new();
    input.take(1025).read_to_string(&mut key)?;
    if key.len() > 1024 {
        return Err("Invalid credential length".into());
    }
    key.truncate(key.trim_end_matches(['\n', '\r']).len());
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Invalid credential format".into());
    }
    Ok(SecretString::from(key))
}

fn change_session(
    root: &Path,
    paper: i64,
    purpose: &str,
    grant: Option<interactive::Approval>,
) -> Result<()> {
    let path = root.join("interactive-approval.json");
    let mut sessions = match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() <= 64 * 1024 => {
            serde_json::from_slice::<interactive::Approvals>(&fs::read(&path)?)?
        }
        Ok(_) => return Err("Invalid interactive approval file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            interactive::Approvals { approvals: vec![] }
        }
        Err(error) => return Err(error.into()),
    };
    let existing = sessions
        .approvals
        .iter()
        .any(|p| p.paper_id == paper && p.purpose == purpose);
    match grant {
        Some(approval) => {
            if existing {
                return Err("Revoke the existing session before granting a new budget".into());
            }
            approval.reservation()?;
            sessions.approvals.push(approval);
        }
        None if existing => sessions
            .approvals
            .retain(|p| p.paper_id != paper || p.purpose != purpose),
        None => return Err("No matching interactive approval".into()),
    }
    let bytes = serde_json::to_vec_pretty(&sessions)?;
    if bytes.len() > 64 * 1024 {
        return Err("Approval file would exceed 64 KiB".into());
    }
    // The server owner lock serializes approval edits with the running application.
    let mut staged = tempfile::NamedTempFile::new_in(root)?;
    staged.write_all(&bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    Ok(())
}

fn interactive_command(root: &Path, db: &Db, args: &[&str]) -> Result<()> {
    if let ["revoke-session", paper, purpose] = args {
        return change_session(root, paper.parse()?, purpose, None);
    }
    let [
        "approve-session",
        paper,
        purpose,
        model,
        calls,
        usd,
        tokens,
        extra @ ..,
    ] = args
    else {
        return Err(USAGE.into());
    };
    let paper_id = paper.parse::<i64>()?;
    let exists = db.blocking_call(move |conn| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM papers WHERE id=?1)",
            [paper_id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(sasoo_backend::storage::db::db_sql_error)
    })?;
    if !exists {
        return Err("Paper does not exist in this development library".into());
    }
    let provider = match model.split_once('-') {
        Some(("gpt", _)) => ProviderId::OpenAi,
        Some(("gemini", _)) => ProviderId::Gemini,
        _ => return Err(USAGE.into()),
    };
    let credentials = CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root);
    let approval = interactive::Approval {
        approval_id: Uuid::new_v4(),
        paper_id,
        purpose: (*purpose).into(),
        model: (*model).into(),
        provider,
        credential_epoch: credentials.epoch(provider)?.0,
        max_requests: calls.parse()?,
        max_output_tokens: tokens.parse()?,
        max_usd: (*usd).into(),
        image_max_usd: match (*purpose, extra) {
            ("image", [amount]) => Some((*amount).into()),
            ("image", _) => return Err("Specify a USD reservation per image".into()),
            (_, []) => None,
            _ => return Err(USAGE.into()),
        },
    };
    let reserve = approval.reservation()?;
    if credentials.read_secret(provider)?.is_none() {
        return Err("Install the selected provider key first".into());
    }
    change_session(root, paper_id, purpose, Some(approval))?;
    println!(
        "Paper {paper_id}, {purpose}, {model}: up to {calls} calls, USD {usd} total, USD {reserve} reserved per call."
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [root, rest @ ..] = args.as_slice() else {
        return Err(USAGE.into());
    };
    let rest = rest
        .iter()
        .map(|s| s.to_str().ok_or(USAGE))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let root = validate_isolated_root(Path::new(root))?;
    let marker = root.join(".sasoo-rust-development");
    if !marker.symlink_metadata()?.is_file() || fs::read(marker)? != b"isolated-replay-v1\n" {
        return Err("A development library is required".into());
    }
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let db = open_db(&paths, DbAccess::ServerOwner)?;
    if matches!(rest.first(), Some(&"approve-session" | &"revoke-session")) {
        return interactive_command(&root, &db, &rest);
    }
    let id = match rest.as_slice() {
        ["set-key", name] | ["approve", _, name, _, _, _, ..] => provider(name)?,
        _ => return Err(USAGE.into()),
    };
    let credentials = CredentialManager::for_db(Arc::new(OsKeyStore), db, &root);
    if let ["approve", hash, _, requests, usd, tokens, assignments @ ..] = rest.as_slice() {
        let grant = approval(
            hash,
            id,
            assignments,
            |provider| {
                if credentials.read_secret(provider)?.is_none() {
                    return Err(format!("Install the {provider:?} key first").into());
                }
                Ok(credentials.epoch(provider)?)
            },
            requests,
            usd,
            tokens,
        )?;
        save(&root, &grant)?;
        println!(
            "Approved {:?} for PDF {hash} with at most {requests} requests, USD {usd}, and {tokens} output tokens.",
            grant.config.provider_roles
        );
    } else {
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            return Err("Pipe the credential from a secret manager".into());
        }
        let epoch = credentials.epoch(id)?;
        credentials.apply_secret_update(
            SecretUpdate::Set {
                provider: id,
                value: read_key(stdin.lock())?,
            },
            epoch,
        )?;
        println!("Stored {id:?} credential in the isolated development library.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ProviderId::*;

    fn single_approval(
        source: &str,
        id: ProviderId,
        epoch: KeyEpoch,
        requests: &str,
        usd: &str,
        tokens: &str,
    ) -> Result<Approval> {
        approval(
            source,
            id,
            &[],
            |p| {
                assert_eq!(p, id);
                Ok(epoch)
            },
            requests,
            usd,
            tokens,
        )
    }

    #[test]
    fn mixed_roles_keep_chain_together_and_bind_both_keys() {
        let mut reads = Vec::new();
        let grant = approval(
            &"ab".repeat(32),
            OpenAi,
            &["screening=gemini", "citation=openai", "deep_dive=gemini"],
            |provider| {
                reads.push(provider);
                Ok(KeyEpoch(if provider == OpenAi { 4 } else { 7 }))
            },
            "9",
            "1",
            "65536",
        )
        .unwrap();
        let config = grant.config;
        assert_eq!(reads, [OpenAi, Gemini]);
        assert_eq!(
            config.secret_refs,
            [
                SecretRef {
                    provider: OpenAi,
                    epoch: KeyEpoch(4)
                },
                SecretRef {
                    provider: Gemini,
                    epoch: KeyEpoch(7)
                }
            ]
        );
        for role in ["visual", "recipe", "synthesis", "citation"] {
            assert_eq!(config.provider_roles[role], OpenAi);
            assert_eq!(config.models[role], "gpt-6-luna");
            assert_eq!(config.efforts[role], None);
        }
        for (role, effort) in [("screening", "low"), ("deep_dive", "high")] {
            assert_eq!(config.provider_roles[role], Gemini);
            assert_eq!(config.models[role], HELIUM);
            assert_eq!(config.efforts[role].as_deref(), Some(effort));
        }
        let inverse = approval(
            &"ab".repeat(32),
            Gemini,
            &["citation=openai"],
            |_| Ok(KeyEpoch(1)),
            "9",
            "1",
            "65536",
        )
        .unwrap()
        .config;
        assert_eq!(inverse.efforts["citation"], None);
        assert_eq!(inverse.provider_roles["visual"], Gemini);
        assert_eq!(inverse.secret_refs[0].provider, Gemini);
    }

    #[test]
    fn rejects_invalid_assignments_missing_keys_and_excess_tokens() {
        let hash = "ab".repeat(32);
        for bad in [
            "visual=gemini",
            "recipe=openai",
            "synthesis=gemini",
            "deep_dive=x",
            "other=openai",
            "screening",
            "citation=",
        ] {
            assert!(
                approval(
                    &hash,
                    OpenAi,
                    &[bad],
                    |_| Ok(KeyEpoch(1)),
                    "9",
                    "1",
                    "24000"
                )
                .is_err()
            );
        }
        assert!(
            approval(
                &hash,
                OpenAi,
                &["citation=openai", "citation=gemini"],
                |_| Ok(KeyEpoch(1)),
                "9",
                "1",
                "24000"
            )
            .is_err()
        );
        assert!(
            approval(
                &hash,
                OpenAi,
                &["citation=gemini"],
                |_| Ok(KeyEpoch(1)),
                "9",
                "1",
                "65537"
            )
            .is_err()
        );
        assert!(
            approval(
                &hash,
                OpenAi,
                &["citation=gemini"],
                |p| Ok(KeyEpoch(if p == Gemini { 0 } else { 1 })),
                "9",
                "1",
                "24000"
            )
            .is_err()
        );
    }

    #[test]
    fn binds_all_roles_to_one_model_and_credential_epoch() {
        for (id, model, min, cap) in [
            (OpenAi, "gpt-6-luna", "6", "128000"),
            (Gemini, "gemini-helium", "9", "65536"),
        ] {
            let grant =
                single_approval(&"ab".repeat(32), id, KeyEpoch(4), min, "0.12345", cap).unwrap();
            assert!(!grant.approval_id.is_nil());
            let config = grant.config;
            assert_eq!(config.pdf_identity.source_sha256, [0xab; 32]);
            assert_eq!(
                config.secret_refs,
                [SecretRef {
                    provider: id,
                    epoch: KeyEpoch(4)
                }]
            );
            assert_eq!(config.limits["single_attempt"], 1);
            for role in [
                "citation",
                "screening",
                "recipe",
                "deep_dive",
                "visual",
                "synthesis",
            ] {
                assert_eq!(config.provider_roles[role], id);
                assert_eq!(config.models[role], model);
                let expected = match (id, role) {
                    (OpenAi, _) => None,
                    (Gemini, "screening" | "citation") => Some("low"),
                    (Gemini, "visual" | "deep_dive" | "synthesis") => Some("high"),
                    (Gemini, _) => Some("medium"),
                };
                assert_eq!(config.efforts[role].as_deref(), expected);
            }
        }
    }

    #[test]
    fn rejects_unbound_or_out_of_range_approval() {
        let hash = "ab".repeat(32);
        for (id, n, usd, tokens) in [
            (OpenAi, "5", "1", "24000"),
            (Gemini, "8", "1", "24000"),
            (OpenAi, "101", "1", "24000"),
            (Gemini, "100", "1", "65537"),
            (OpenAi, "6", "1", "128001"),
            (OpenAi, "6", "1", "23999"),
            (Gemini, "9", "0", "24000"),
            (OpenAi, "6", "-1", "24000"),
            (OpenAi, "6", "NaN", "24000"),
        ] {
            assert!(single_approval(&hash, id, KeyEpoch(1), n, usd, tokens).is_err());
        }
        for bad in ["../".to_string(), hash.to_uppercase(), "g".repeat(64)] {
            assert!(single_approval(&bad, OpenAi, KeyEpoch(1), "6", "1", "24000").is_err());
        }
        assert!(single_approval(&hash, OpenAi, KeyEpoch(0), "6", "1", "24000").is_err());
        assert!(provider("other").is_err());
    }

    #[test]
    fn key_input_is_bounded_and_single_line() {
        assert!(read_key("test-only\r\n".as_bytes()).is_ok());
        for bad in [
            "".to_owned(),
            "a\nb".to_owned(),
            " ".to_owned(),
            "x".repeat(1025),
        ] {
            assert!(read_key(bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn private_grant_cannot_be_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let hash = "ab".repeat(32);
        let grant = single_approval(&hash, Gemini, KeyEpoch(2), "100", "1.20", "24000").unwrap();
        save(&root, &grant).unwrap();
        let dir = root.join("live-analysis");
        let path = dir.join(format!("{hash}.json"));
        assert!(save(&root, &grant).is_err());
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["max_usd"], "1.20");
        assert_eq!(json["max_requests"], 100);
        assert_eq!(json["max_output_tokens"], 24000);
        assert_eq!(json["approval_id"], grant.approval_id.to_string());
        assert_eq!(json.as_object().unwrap().len(), 5);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::os::unix::fs::symlink(&root, root.join("live-analysis")).unwrap();
        let grant =
            single_approval(&"ab".repeat(32), OpenAi, KeyEpoch(1), "6", "1", "24000").unwrap();
        assert!(save(&root, &grant).is_err());
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    fn grant(paper_id: i64, purpose: &str) -> interactive::Approval {
        interactive::Approval {
            approval_id: Uuid::new_v4(),
            paper_id,
            purpose: purpose.into(),
            provider: ProviderId::OpenAi,
            model: "gpt-6-luna".into(),
            credential_epoch: 1,
            max_requests: 3,
            max_output_tokens: 4096,
            max_usd: "1".into(),
            image_max_usd: None,
        }
    }

    #[test]
    fn approval_is_scoped_to_paper_and_purpose_and_never_resets_an_existing_budget() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
        for (id, purpose) in [(1, "chat"), (1, "figure"), (2, "chat")] {
            change_session(&root, id, purpose, Some(grant(id, purpose))).unwrap();
        }
        assert!(change_session(&root, 1, "chat", Some(grant(1, "chat"))).is_err());
        assert!(interactive::enabled(&root, 1, "chat"));
        change_session(&root, 1, "chat", None).unwrap();
        assert!(!interactive::enabled(&root, 1, "chat"));
        assert!(interactive::enabled(&root, 1, "figure"));
        assert!(interactive::enabled(&root, 2, "chat"));
        assert!(!interactive::enabled(&root, 2, "figure"));
    }

    #[test]
    fn rejects_invalid_budget_and_preserves_unrecognized_files() {
        let root = tempfile::tempdir().unwrap();
        let mut session = grant(1, "chat");
        session.max_usd = "0".into();
        assert!(change_session(root.path(), 1, "chat", Some(session)).is_err());
        let file = root.path().join("interactive-approval.json");
        fs::write(&file, b"not-a-session").unwrap();
        assert!(change_session(root.path(), 1, "chat", Some(grant(1, "chat"))).is_err());
        assert_eq!(fs::read(file).unwrap(), b"not-a-session");
    }
}
