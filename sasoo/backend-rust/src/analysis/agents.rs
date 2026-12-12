//! F04 agent .md profiles (port of services/agents/md_loader.py `parse_agent_md`) and
//! the stage persona (`_build_persona_prompt`, analysis_execution.py).
//!
//! shortcut: the frontmatter reader handles the forms the bundled agents use (plain,
//! "double"- and 'single'-quoted scalars, `[]`/`[a, b]` and `- item` lists, booleans).
//! Other YAML (block scalars `|`/`>`, anchors, nested maps) makes the profile invalid
//! instead of guessing; extend it if a user agent needs more.
use crate::error::{Result, SasooError};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProfile {
    pub agent_name: String,
    pub domain: String,
    pub personality: String,
    pub enabled: bool,
    /// Body sections keyed like Python: screening, visual, recipe, deepdive, ...
    pub prompts: HashMap<String, String>,
}

/// YAML that PyYAML itself rejects; Python then keeps an empty frontmatter.
const INVALID_YAML: &str = "invalid yaml";

#[derive(Debug, Clone, PartialEq)]
enum Yaml {
    Scalar(String),
    Bool(bool),
    Null,
    List(Vec<String>),
}

fn unquote(raw: &str) -> Result<Yaml> {
    let bad = || SasooError::InvalidInput(format!("Unsupported agent frontmatter value: {raw}"));
    let v = raw.trim();
    if let Some(inner) = v.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next().ok_or_else(bad)? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                _ => return Err(bad()),
            }
        }
        return Ok(Yaml::Scalar(out));
    }
    if let Some(inner) = v.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        return Ok(Yaml::Scalar(inner.replace("''", "'")));
    }
    if v.starts_with(['|', '>', '&', '*', '{', '!']) {
        return Err(bad());
    }
    if let Some(inner) = v.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        let items = inner
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| match unquote(s)? {
                Yaml::Scalar(s) => Ok(s),
                _ => Err(bad()),
            })
            .collect::<Result<_>>()?;
        return Ok(Yaml::List(items));
    }
    // Plain scalar: a trailing " #" starts a comment; ": " inside is a YAML error.
    let plain = v.split(" #").next().unwrap_or("").trim_end();
    if plain.contains(": ") || plain.ends_with(':') {
        return Err(SasooError::InvalidInput(INVALID_YAML.into()));
    }
    Ok(match plain {
        "" | "~" | "null" | "Null" | "NULL" => Yaml::Null,
        "true" | "True" | "TRUE" => Yaml::Bool(true),
        "false" | "False" | "FALSE" => Yaml::Bool(false),
        s => Yaml::Scalar(s.to_owned()),
    })
}

fn frontmatter(text: &str) -> Result<HashMap<String, Yaml>> {
    let mut out = HashMap::new();
    let mut list_key: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| (trimmed == "-").then_some(""))
        {
            let key = list_key
                .clone()
                .ok_or_else(|| SasooError::InvalidInput("List item without a key".into()))?;
            let value = match unquote(item)? {
                Yaml::Scalar(s) => s,
                Yaml::Bool(b) => {
                    if b {
                        "True".into()
                    } else {
                        "False".into()
                    }
                }
                _ => return Err(SasooError::InvalidInput("Unsupported list item".into())),
            };
            match out.entry(key).or_insert(Yaml::List(Vec::new())) {
                Yaml::List(items) => items.push(value),
                slot => *slot = Yaml::List(vec![value]),
            }
            continue;
        }
        if line.starts_with([' ', '\t']) {
            return Err(SasooError::InvalidInput(
                "Nested agent frontmatter is not supported".into(),
            ));
        }
        let (key, value) = trimmed
            .split_once(':')
            .ok_or_else(|| SasooError::InvalidInput("Frontmatter line has no key".into()))?;
        let key = key.trim().to_owned();
        let parsed = unquote(value)?;
        list_key = (parsed == Yaml::Null).then(|| key.clone());
        out.insert(key, parsed);
    }
    Ok(out)
}

fn section_key(heading: &str) -> String {
    match heading {
        "screening" | "visual" | "recipe" => heading.to_owned(),
        "deep dive" | "deep_dive" | "deepdive" => "deepdive".to_owned(),
        other => other.replace(' ', "_"),
    }
}

/// Python `str.strip()` set.
fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// Python str(): None -> "None", booleans -> "True"/"False".
fn as_text(value: Option<&Yaml>, default: &str) -> String {
    match value {
        None => default.to_owned(),
        Some(Yaml::Scalar(s)) => s.clone(),
        Some(Yaml::Bool(b)) => {
            if *b {
                "True".into()
            } else {
                "False".into()
            }
        }
        Some(Yaml::Null) => "None".into(),
        Some(Yaml::List(items)) => format!(
            "[{}]",
            items
                .iter()
                .map(|s| format!("'{s}'"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub fn parse_agent_md(text: &str) -> Result<AgentProfile> {
    parse_profile(text).map(|(profile, _)| profile)
}

fn parse_profile(text: &str) -> Result<(AgentProfile, HashMap<String, Yaml>)> {
    let mut meta = HashMap::new();
    let mut body = text;
    if text.starts_with("---") {
        let parts: Vec<&str> = text.splitn(3, "---").collect();
        if parts.len() >= 3 {
            meta = match frontmatter(parts[1]) {
                Ok(meta) => meta,
                Err(SasooError::InvalidInput(m)) if m == INVALID_YAML => HashMap::new(),
                Err(e) => return Err(e),
            };
            body = strip(parts[2]);
        }
    }
    let mut prompts = HashMap::new();
    let mut current: Option<String> = None;
    let mut lines: Vec<&str> = Vec::new();
    // Python str.splitlines() also splits on \r, \x0b, \x0c, \x1c-\x1e, \x85,  ,  .
    let splits = |c: char| {
        matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        )
    };
    let normalized = body.replace("\r\n", "\n");
    for line in normalized.split(splits) {
        if line.starts_with("# ") && !line.starts_with("## ") {
            if let Some(key) = current.take() {
                prompts.insert(key, strip(&lines.join("\n")).to_owned());
            }
            current = Some(section_key(&strip(&line[2..]).to_lowercase()));
            lines.clear();
        } else {
            lines.push(line);
        }
    }
    if let Some(key) = current {
        prompts.insert(key, strip(&lines.join("\n")).to_owned());
    }
    let enabled = match meta.get("enabled") {
        None => true,
        Some(Yaml::Bool(b)) => *b,
        Some(Yaml::Null) => false,
        Some(Yaml::Scalar(s)) => !s.is_empty(),
        Some(Yaml::List(items)) => !items.is_empty(),
    };
    Ok((
        AgentProfile {
            agent_name: as_text(meta.get("name"), ""),
            domain: as_text(meta.get("domain"), ""),
            personality: as_text(meta.get("personality"), ""),
            enabled,
            prompts,
        },
        meta,
    ))
}

/// `_build_persona_prompt(agent, stage)`: personality plus the stage overlay section.
pub fn persona_prompt(agent: &AgentProfile, stage: Option<&str>) -> String {
    let overlay = match stage {
        Some("visual") => agent.prompts.get("visual"),
        Some("recipe") => agent.prompts.get("recipe"),
        Some("deep_dive") => agent.prompts.get("deepdive"),
        _ => None,
    }
    .map(String::as_str)
    .unwrap_or("");
    [agent.personality.as_str(), overlay]
        .into_iter()
        .filter(|p| !strip(p).is_empty())
        .map(strip)
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) const DEVELOPMENT_POLICY: &str = "development-screening-domain-v1";

#[cfg(feature = "pdf-xberg-native")]
pub(crate) use development::{catalog, reader_settings};

#[cfg(feature = "pdf-xberg-native")]
mod development {
    use super::{Result, SasooError, Value, Yaml, as_text, parse_profile};
    use crate::{
        analysis::{config::FrozenAgent, prompts::parse_research_areas},
        storage::db::{Db, db_sql_error},
    };
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::{collections::BTreeMap, fs, io::Read, path::Path};

    const BUILTINS: [&str; 5] = [
        include_str!("../../../backend/agents/cell.md"),
        include_str!("../../../backend/agents/circuit.md"),
        include_str!("../../../backend/agents/general.md"),
        include_str!("../../../backend/agents/neural.md"),
        include_str!("../../../backend/agents/photon.md"),
    ];

    pub(crate) struct CatalogEntry {
        pub frozen: FrozenAgent,
        pub details: Value,
    }

    fn entry(raw_md: String, builtin: bool) -> Result<CatalogEntry> {
        let (profile, meta) = parse_profile(&raw_md)?;
        let name = profile.agent_name;
        if name.trim().is_empty() || name.contains(['/', '\\']) {
            return Err(SasooError::InvalidInput("Invalid agent name".into()));
        }
        let field = |key, default| as_text(meta.get(key), default);
        let list = |key| match meta.get(key) {
            Some(Yaml::List(items)) => items.clone(),
            _ => Vec::new(),
        };
        let keywords = list("keywords");
        let details = json!({
            "name":name,"domain":profile.domain,"personality":profile.personality,
            "display_name":field("display_name",""),"display_name_ko":field("display_name_ko",""),
            "domain_display":field("domain_display",""),"domain_display_ko":field("domain_display_ko",""),
            "quote":field("quote",""),"color":field("color","#6b7280"),"keywords":keywords,
            "weighted_keywords":list("weighted_keywords"),"recipe_parameters":list("recipe_parameters"),
            "openalex_subfields":list("openalex_subfields").iter().filter_map(|s|s.parse::<u32>().ok()).collect::<Vec<_>>(),
            "model":field("model","gemini-pro"),"enabled":profile.enabled,
            "builtin":builtin,"prompts":profile.prompts
        });
        let frozen = FrozenAgent {
            name,
            enabled: profile.enabled,
            keywords,
            sha256: Sha256::digest(raw_md.as_bytes()).into(),
            raw_md,
        };
        Ok(CatalogEntry { frozen, details })
    }

    pub(crate) fn catalog(root: &Path) -> Result<BTreeMap<String, CatalogEntry>> {
        let mut agents = BTreeMap::new();
        for raw in BUILTINS {
            let agent = entry(raw.to_owned(), true)?;
            agents.insert(agent.frozen.name.clone(), agent);
        }
        let dir = root.join("agents");
        let metadata = match dir.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(agents),
            other => other?,
        };
        if !metadata.is_dir() || dir.canonicalize()? != dir {
            return Err(SasooError::Forbidden("Invalid agent directory".into()));
        }
        let mut files = Vec::new();
        for file in fs::read_dir(&dir)? {
            let file = file?;
            if file.file_type()?.is_file() && file.path().extension().is_some_and(|e| e == "md") {
                files.push(file.path());
            }
        }
        files.sort();
        let mut remaining = 512 * 1024;
        for path in files {
            let mut raw = String::new();
            fs::File::open(path)?
                .take(remaining + 1)
                .read_to_string(&mut raw)?;
            remaining = remaining.checked_sub(raw.len() as u64).ok_or_else(|| {
                SasooError::InvalidInput("Agent catalog exceeds size limit".into())
            })?;
            if let Ok(agent) = entry(raw, false) {
                agents.insert(agent.frozen.name.clone(), agent);
            }
        }
        Ok(agents)
    }

    /// Read only fields that can be sent to the model. Never copy arbitrary settings.
    pub(crate) fn reader_settings(db: &Db) -> Result<Value> {
        db.blocking_call(|conn| {
            let mut query = conn
                .prepare(
                    "SELECT key,value FROM settings WHERE key IN (
             'default_explanation_level','research_areas','research_context',
             'field_expertise','reading_experience','research_role','agent_overrides')",
                )
                .map_err(db_sql_error)?;
            let rows = query
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(db_sql_error)?;
            let mut profile = json!({});
            for row in rows {
                let (key, value) = row.map_err(db_sql_error)?;
                match key.as_str() {
                    "default_explanation_level" => profile["explanation_level"] = json!(value),
                    "research_areas" => {
                        profile["research_areas"] = json!(parse_research_areas(&value))
                    }
                    "agent_overrides" => {
                        let overrides: BTreeMap<String, BTreeMap<String, String>> =
                            serde_json::from_str(&value).map_err(|_| {
                                SasooError::InvalidInput("Invalid agent overrides".into())
                            })?;
                        profile["agent_overrides"] = json!(overrides);
                    }
                    _ => profile[key] = json!(value),
                }
            }
            Ok(profile)
        })
    }
}

/// Keep user text separate from Markdown so headings cannot change another stage.
pub(crate) fn overrides<'a>(
    profile: &'a Value,
    name: &'a str,
) -> impl Iterator<Item = (&'static str, &'a str)> {
    [
        ("visual", "visual"),
        ("recipe", "recipe"),
        ("deep_dive", "deepdive"),
    ]
    .into_iter()
    .filter_map(move |(phase, key)| {
        profile["agent_overrides"][name][phase]
            .as_str()
            .map(|text| (key, text))
    })
}
