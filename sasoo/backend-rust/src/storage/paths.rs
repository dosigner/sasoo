use std::{
    collections::{BTreeMap, HashSet},
    path::{Component, Path, PathBuf},
};

use crate::error::{Result, SasooError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    pub fn setting_key(self) -> &'static str {
        match self {
            Self::MacOs => "library_path_darwin",
            Self::Windows => "library_path_win32",
            Self::Linux => "library_path_linux",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeKind {
    Server,
    Worker,
    ReadOnly,
}

#[derive(Clone, Debug)]
pub struct RuntimeEnv {
    pub app_data_root: Option<PathBuf>,
    pub home: PathBuf,
    pub appdata: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub production: bool,
    pub backend_source_dir: PathBuf,
    pub settings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimePaths {
    pub app_data_root: PathBuf,
    pub db_path: PathBuf,
    pub config_path: PathBuf,
    pub default_library_root: PathBuf,
    pub library_root: PathBuf,
    pub library_search_roots: Vec<PathBuf>,
    pub owner_lock_path: PathBuf,
}

fn join(base: &Path, part: &str, platform: Platform) -> PathBuf {
    if platform == Platform::Windows {
        PathBuf::from(format!(
            "{}\\{}",
            base.to_string_lossy().trim_end_matches(['\\', '/']),
            part.replace('/', "\\")
        ))
    } else if cfg!(windows) {
        // Preserve POSIX separators when evaluating a POSIX path on Windows.
        PathBuf::from(format!(
            "{}/{}",
            base.to_string_lossy().trim_end_matches('/'),
            part
        ))
    } else {
        base.join(part)
    }
}

fn foreign_windows_syntax(text: &str) -> bool {
    text.contains('\\')
        || text
            .as_bytes()
            .windows(3)
            .any(|w| w[0].is_ascii_alphabetic() && w[1] == b':' && matches!(w[2], b'/' | b'\\'))
}

fn is_absolute(text: &str, platform: Platform) -> bool {
    if platform == Platform::Windows {
        let bytes = text.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\');
        let unc = text.starts_with("\\\\") || text.starts_with("//");
        drive
            || unc
                && text
                    .trim_start_matches(['\\', '/'])
                    .split(['\\', '/'])
                    .filter(|part| !part.is_empty())
                    .count()
                    >= 2
    } else {
        text.starts_with('/') && !foreign_windows_syntax(text)
    }
}

fn expand_home(text: &str, home: &Path, platform: Platform) -> String {
    if text == "~" {
        return home.to_string_lossy().into_owned();
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| {
        if platform == Platform::Windows {
            text.strip_prefix("~\\")
        } else {
            None
        }
    }) {
        return join(home, rest, platform).to_string_lossy().into_owned();
    }
    text.to_owned()
}

fn normalize_absolute(text: &str, platform: Platform) -> PathBuf {
    if platform == Platform::Windows {
        let text = text.replace('/', "\\");
        let (prefix, body, protected) = if text.starts_with("\\\\") {
            ("\\\\".to_owned(), text.trim_start_matches('\\'), 2)
        } else {
            (text[..3].to_owned(), &text[3..], 0)
        };
        let mut parts = Vec::new();
        for part in body.split('\\') {
            match part {
                "" | "." => {}
                ".." if parts.len() > protected => {
                    parts.pop();
                }
                ".." => {}
                other => parts.push(other),
            }
        }
        PathBuf::from(format!("{prefix}{}", parts.join("\\")))
    } else {
        let mut parts = Vec::new();
        for part in text.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        PathBuf::from(format!("/{}", parts.join("/")))
    }
}

fn is_host_platform(platform: Platform) -> bool {
    matches!(
        (platform, std::env::consts::OS),
        (Platform::MacOs, "macos") | (Platform::Windows, "windows") | (Platform::Linux, "linux")
    )
}

fn resolve_host_path(path: &Path, active_links: &mut HashSet<PathBuf>) -> Result<PathBuf> {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match std::fs::symlink_metadata(&resolved) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        let link = resolved.clone();
                        if !active_links.insert(link.clone()) {
                            return Err(SasooError::InvalidInput(
                                "App data root contains a symbolic-link cycle".into(),
                            ));
                        }
                        let target = std::fs::read_link(&link)?;
                        let target = if target.is_absolute() {
                            target
                        } else {
                            link.parent().unwrap_or(Path::new("/")).join(target)
                        };
                        resolved = resolve_host_path(&target, active_links)?;
                        active_links.remove(&link);
                    }
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            other => resolved.push(other.as_os_str()),
        }
    }
    Ok(resolved)
}

pub fn usable_library_path(raw: &str, home: &Path, platform: Platform) -> Option<PathBuf> {
    let text = expand_home(raw.trim(), home, platform);
    is_absolute(&text, platform).then(|| PathBuf::from(text))
}

/// Resolve path syntax without opening a database or creating directories.
pub fn resolve_paths(
    env: &RuntimeEnv,
    platform: Platform,
    _mode: ModeKind,
) -> Result<RuntimePaths> {
    let explicit = env
        .app_data_root
        .as_ref()
        .filter(|value| !value.to_string_lossy().trim().is_empty());
    let app_data_root = if let Some(explicit) = explicit {
        let text = expand_home(explicit.to_string_lossy().trim(), &env.home, platform);
        if !is_absolute(&text, platform) {
            return Err(SasooError::InvalidInput(
                "SASOO_APP_DATA_ROOT must be an absolute path for this platform".into(),
            ));
        }
        if is_host_platform(platform) {
            resolve_host_path(Path::new(&text), &mut HashSet::new())?
        } else {
            normalize_absolute(&text, platform)
        }
    } else if env.production {
        let base = match platform {
            Platform::MacOs => join(&env.home, "Library/Application Support", platform),
            Platform::Windows => env
                .appdata
                .clone()
                .unwrap_or_else(|| join(&env.home, "AppData/Roaming", platform)),
            Platform::Linux => env
                .xdg_data_home
                .clone()
                .unwrap_or_else(|| join(&env.home, ".local/share", platform)),
        };
        join(&base, "Sasoo", platform)
    } else {
        join(&env.backend_source_dir, "library", platform)
    };
    if !is_absolute(&app_data_root.to_string_lossy(), platform) {
        return Err(SasooError::InvalidInput(
            "Resolved app data root must be absolute".into(),
        ));
    }
    let default_library_root = if env.production {
        join(&app_data_root, "library", platform)
    } else {
        join(&env.backend_source_dir, "library", platform)
    };
    let library_root = [platform.setting_key(), "library_path"]
        .into_iter()
        .find_map(|key| usable_library_path(env.settings.get(key)?, &env.home, platform))
        .unwrap_or_else(|| default_library_root.clone());
    let mut library_search_roots = vec![library_root.clone()];
    if default_library_root != library_root {
        library_search_roots.push(default_library_root.clone());
    }
    Ok(RuntimePaths {
        db_path: join(&app_data_root, "sasoo.db", platform),
        config_path: join(&app_data_root, "config.json", platform),
        owner_lock_path: join(&app_data_root, "sasoo.db.runtime-owner.lock", platform),
        app_data_root,
        default_library_root,
        library_root,
        library_search_roots,
    })
}

pub fn host_platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Linux
    }
}

fn ensure_private_dir(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(SasooError::Forbidden(
                    "Production directory must be a non-symlink directory".into(),
                ));
            }
            return Ok(());
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    #[allow(unused_mut)]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let mut builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut b = builder;
        b.mode(0o700);
        b
    };
    builder.recursive(true).create(path)?;
    Ok(())
}

fn reject_symlink(path: &Path, label: &str) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(SasooError::Forbidden(format!(
            "{label} cannot be a symbolic link"
        ))),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn read_library_settings(db_path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(conn) =
        rusqlite::Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return map;
    };
    let has_settings: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='settings')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !has_settings {
        return map;
    }
    let Ok(mut stmt) = conn.prepare(
        "SELECT key, value FROM settings WHERE key IN ('library_path','library_path_darwin','library_path_win32','library_path_linux')",
    ) else {
        return map;
    };
    if let Ok(rows) = stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
    }) {
        for row in rows.flatten() {
            if let Some(val) = row.1 {
                map.insert(row.0, val);
            }
        }
    }
    map
}

fn host_home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| SasooError::InvalidInput("HOME directory is not set".into()))
}

/// Paths as the user sees them, without the Windows verbatim prefix.
pub fn clean_path_string(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return rest.to_owned();
        }
    }
    raw
}

/// Check a library folder chosen by the user and return the path to save.
pub fn checked_library_dir(raw: &str) -> Result<String> {
    let parsed = usable_library_path(raw, &host_home()?, host_platform())
        .ok_or_else(|| SasooError::InvalidInput("Library path must be absolute.".into()))?;
    let meta = std::fs::symlink_metadata(&parsed)
        .map_err(|_| SasooError::InvalidInput("Library directory does not exist.".into()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(SasooError::InvalidInput(
            "Library path must be a non-symlink directory.".into(),
        ));
    }
    Ok(clean_path_string(&parsed.canonicalize()?))
}

/// The production app data root with its default library, before saved settings apply.
fn production_base_from_env() -> Result<(RuntimeEnv, RuntimePaths)> {
    let mut env = RuntimeEnv {
        app_data_root: std::env::var_os("SASOO_APP_DATA_ROOT").map(PathBuf::from),
        home: host_home()?,
        appdata: std::env::var_os("APPDATA").map(PathBuf::from),
        xdg_data_home: std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        production: true,
        backend_source_dir: std::env::current_dir()?,
        settings: BTreeMap::new(),
    };
    let initial = resolve_paths(&env, host_platform(), ModeKind::Server)?;
    ensure_private_dir(&initial.app_data_root)?;
    let app_data_root = initial.app_data_root.canonicalize()?;
    for name in [
        "sasoo.db",
        "sasoo.db-wal",
        "sasoo.db-shm",
        "sasoo.db-journal",
        "sasoo.db.runtime-owner.lock",
    ] {
        reject_symlink(&app_data_root.join(name), name)?;
    }
    let default_raw = app_data_root.join("library");
    ensure_private_dir(&default_raw)?;
    let library = default_raw.canonicalize()?;
    env.app_data_root = Some(app_data_root.clone());
    let paths = RuntimePaths {
        db_path: app_data_root.join("sasoo.db"),
        config_path: app_data_root.join("config.json"),
        owner_lock_path: app_data_root.join("sasoo.db.runtime-owner.lock"),
        app_data_root,
        default_library_root: library.clone(),
        library_root: library.clone(),
        library_search_roots: vec![library],
    };
    Ok((env, paths))
}

/// Resolve and prepare production runtime paths from standard OS environment variables.
pub fn resolve_production_paths_from_env() -> Result<RuntimePaths> {
    let (mut env, mut paths) = production_base_from_env()?;
    if paths.db_path.is_file() {
        env.settings = read_library_settings(&paths.db_path);
    }
    let saved = resolve_paths(&env, host_platform(), ModeKind::Server)?.library_root;
    if saved != paths.default_library_root {
        let missing = |err: std::io::Error| {
            SasooError::LibraryUnavailable(format!(
                "설정된 보관함 폴더를 찾을 수 없습니다 ({}): {err}",
                saved.display()
            ))
        };
        let meta = std::fs::symlink_metadata(&saved).map_err(missing)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(SasooError::LibraryUnavailable(format!(
                "설정된 보관함 경로가 올바른 폴더가 아닙니다: {}",
                saved.display()
            )));
        }
        let library = saved.canonicalize().map_err(missing)?;
        if library != paths.default_library_root {
            paths.library_search_roots.insert(0, library.clone());
            paths.library_root = library;
        }
    }
    Ok(paths)
}

/// Save another library folder while no server runs. The server refuses to start without its
/// folder, so the settings screen cannot repair this.
pub fn save_production_library_from_env(folder: &str) -> Result<()> {
    let library = checked_library_dir(folder)?;
    let (_, paths) = production_base_from_env()?;
    let db = super::db::open_db(&paths, super::db::DbAccess::ServerOwner)?;
    super::settings::apply_settings(
        &db,
        &BTreeMap::from([
            (host_platform().setting_key().into(), library.clone()),
            ("library_path".into(), library),
        ]),
    )
}
