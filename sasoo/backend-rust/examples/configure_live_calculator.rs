//! Configure an explicit one-shot approval in an isolated development library.
use sasoo_backend::{
    analysis::{
        calculator,
        config::{ConfigInput, resolve_config},
    },
    http::papers::validate_isolated_root,
    providers::openai,
    runtime::calculator_live::{Approval, FILE, installed_epoch},
    storage::{
        credentials::{CredentialManager, OsKeyStore, SecretUpdate},
        db::{DbAccess, open_db},
        paths::RuntimePaths,
    },
    types::ProviderId,
};
use secrecy::SecretString;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{IsTerminal, Read, Write},
    path::Path,
    sync::Arc,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [root, command, rest @ ..] = args.as_slice() else {
        return Err("usage: ROOT set-key | ROOT preview PDF_SHA256 | ROOT approve PDF_SHA256 REQUEST_SHA256".into());
    };
    let root = validate_isolated_root(Path::new(root))?;
    if fs::read(root.join(".sasoo-rust-development"))? != b"isolated-replay-v1\n" {
        return Err("A development library is required".into());
    }
    // Open the owner lock so the app cannot start while configuration is being written.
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
    let credentials = CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), &root);
    if command == "set-key" && rest.is_empty() {
        if std::io::stdin().is_terminal() {
            return Err(
                "Pipe the credential from a secret manager; terminal input is disabled".into(),
            );
        }
        let mut secret = String::new();
        std::io::stdin().take(1025).read_to_string(&mut secret)?;
        if secret.len() > 1024 || secret.trim().is_empty() {
            return Err("Missing or invalid OpenAI credential".into());
        }
        let keep = secret.trim_end_matches(['\n', '\r']).len();
        secret.truncate(keep);
        if secret.chars().any(char::is_whitespace) {
            return Err("Invalid credential format".into());
        }
        let epoch = credentials.epoch(ProviderId::OpenAi)?;
        credentials.apply_secret_update(
            SecretUpdate::Set {
                provider: ProviderId::OpenAi,
                value: SecretString::from(secret),
            },
            epoch,
        )?;
        println!("OpenAI credential stored in the isolated development library.");
        return Ok(());
    }
    let source = rest
        .first()
        .and_then(|s| s.to_str())
        .ok_or("A PDF SHA-256 is required")?;
    if source.len() != 64
        || !source
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("Expected a lowercase PDF SHA-256".into());
    }
    let dir = root.join("synthetic").join("uploads").join(source);
    if dir.canonicalize()? != dir {
        return Err("The fixture directory must remain inside the development library".into());
    }
    let config: ConfigInput = serde_json::from_slice(&read(&dir, "config.json", 1024 * 1024)?)?;
    if config.limits.get(calculator::MODE_LIMIT) != Some(&1)
        || config.limits.get("synthetic_pdf_input") != Some(&1)
        || hex(&config.pdf_identity.source_sha256) != source
    {
        return Err("The fixture must enable the calculator and match the PDF SHA-256".into());
    }
    let snapshot = resolve_config(&config)?;
    let text = String::from_utf8(read(&dir, "full_text.txt", 32 * 1024 * 1024)?)?;
    let epoch = installed_epoch(&db)?
        .ok_or("Install the OpenAI key in the isolated development library first")?;
    let approval = Approval::new(&root, &snapshot, &text, epoch)?;
    let request = openai::build_request(&calculator::request(&snapshot, &text)?, "unused")?;
    let hash = hex(&Sha256::digest(&request.body));
    if command == "preview" && rest.len() == 1 {
        println!(
            "Request SHA-256: {hash}\nOne request, no retries, reservation USD 0.000878, ceiling USD 0.001."
        );
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::from_slice::<serde_json::Value>(
                &request.body
            )?)?
        );
    } else if command == "approve" && rest.len() == 2 && rest[1].to_str() == Some(hash.as_str()) {
        let path = dir.join(FILE);
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        file.write_all(&serde_json::to_vec_pretty(&approval)?)?;
        file.sync_all()?;
        println!("Approved one live calculator request for SHA-256 {hash}.");
    } else {
        return Err("Expected preview or approve with the matching request SHA-256".into());
    }
    Ok(())
}

fn read(dir: &Path, name: &str, max: u64) -> std::io::Result<Vec<u8>> {
    let path = dir.join(name);
    if path.canonicalize()? != path || !path.is_file() {
        return Err(std::io::Error::other(
            "Fixture file must be inside the fixture directory",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other("Fixture file exceeds size limit"));
    }
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
