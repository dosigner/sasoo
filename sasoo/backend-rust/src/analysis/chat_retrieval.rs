//! Question-specific retrieval over a versioned extracted document.
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Deserialize)]
pub struct Document {
    #[serde(default)]
    pub parser_version: String,
    pub full_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Chunk {
    pub text: String,
    pub page: Option<usize>,
    pub section: Option<String>,
    pub extraction_version: String,
    pub text_sha256: String,
    pub chunk_sha256: String,
    pub extraction_status: String,
    pub truncated: bool,
}

fn re(slot: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    slot.get_or_init(|| Regex::new(pattern).expect("valid static retrieval pattern"))
}
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
pub(crate) fn words(s: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    re(&RE, r"[a-zA-Z]{3,}|[가-힣]{2,}|\d+(?:\.\d+)*")
        .find_iter(s)
        .map(|m| m.as_str().to_owned())
        .collect()
}
pub(crate) fn is_stop(s: &str) -> bool {
    matches!(
        s,
        "the"
            | "and"
            | "what"
            | "how"
            | "which"
            | "does"
            | "this"
            | "that"
            | "with"
            | "from"
            | "table"
            | "figure"
            | "section"
            | "fig"
            | "sec"
            | "논문"
            | "무엇"
            | "설명해줘"
            | "어떤"
            | "에서"
            | "있어"
    )
}

pub fn chunks(document: &Document) -> Vec<Chunk> {
    static PAGE: OnceLock<Regex> = OnceLock::new();
    static HEADING: OnceLock<Regex> = OnceLock::new();
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    let text = &document.full_text;
    if text.trim().is_empty() {
        return vec![];
    }
    let page_re = re(&PAGE, r"(?m)^--- Page (\d+) ---\s*$");
    let markers: Vec<_> = page_re.captures_iter(text).collect();
    let mut pieces: Vec<(Option<usize>, &str)> = vec![];
    if markers.is_empty() {
        pieces.push((None, text));
    } else {
        let first = markers[0].get(0).unwrap();
        if !text[..first.start()].trim().is_empty() {
            pieces.push((None, &text[..first.start()]));
        }
        for (i, m) in markers.iter().enumerate() {
            let whole = m.get(0).unwrap();
            let end = markers
                .get(i + 1)
                .map_or(text.len(), |next| next.get(0).unwrap().start());
            pieces.push((m[1].parse().ok(), &text[whole.end()..end]));
        }
    }
    let signature = hash(text);
    let version = if document.parser_version.is_empty() {
        "unknown"
    } else {
        &document.parser_version
    };
    let mut section: Option<String> = None;
    let mut result = vec![];
    for (page, body) in pieces {
        for block in re(&BLOCK, r"\n\s*\n")
            .split(body)
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            let first = block.lines().next().unwrap_or("").trim();
            if re(
                &HEADING,
                r"^(?:#{1,6}\s+)?(?:\d+(?:\.\d+)*\.?\s+)[A-Z][^\n]{2,120}$",
            )
            .is_match(first)
            {
                section = Some(first.trim_start_matches(['#', ' ']).to_owned());
            }
            let chars: Vec<char> = block.chars().collect();
            for part in chars.chunks(1800) {
                let content: String = part.iter().collect();
                result.push(Chunk {
                    chunk_sha256: hash(&content),
                    text: content,
                    page,
                    section: section.clone(),
                    extraction_version: version.into(),
                    text_sha256: signature.clone(),
                    extraction_status: if page.is_some() {
                        "page_unverified"
                    } else {
                        "page_unknown"
                    }
                    .into(),
                    truncated: chars.len() > 1800,
                });
            }
        }
    }
    result
}

pub fn search(document: &Document, question: &str, limit: usize) -> Vec<Chunk> {
    if limit == 0 {
        return vec![];
    }
    static TARGET: OnceLock<Regex> = OnceLock::new();
    static BARE: OnceLock<Regex> = OnceLock::new();
    let question = question.to_lowercase();
    let terms = question_terms(&question);
    let phrase = words(&question).join(" ");
    let mut targets: Vec<(String, String)> = re(
        &TARGET,
        r"(?i)\b(table|figure|fig\.?|section|sec\.?|표|그림|절)\s*(\d+(?:\.\d+)*)",
    )
    .captures_iter(&question)
    .map(|c| {
        let kind = &c[1];
        (
            if kind.starts_with("fig") || kind == "그림" {
                "figure"
            } else if kind.starts_with("sec") || kind == "절" {
                "section"
            } else {
                "table"
            }
            .into(),
            c[2].into(),
        )
    })
    .collect();
    for c in re(&BARE, r"\d+\.\d+(?:\.\d+)*").find_iter(&question) {
        if !targets.iter().any(|(_, n)| n == c.as_str()) {
            targets.push(("section".into(), c.as_str().into()));
        }
    }
    let patterns: Vec<Regex> = targets
        .iter()
        .map(|(kind, number)| {
            let prefix = match kind.as_str() {
                "figure" => r"\b(?:figure|fig\.?)",
                "section" => r"\b(?:section|sec\.?)",
                _ => r"\btable",
            };
            Regex::new(&format!(r"(?i){}\s*{}", prefix, regex::escape(number)))
                .expect("escaped target")
        })
        .collect();
    let all = chunks(document);
    let mut ranked = vec![];
    for (index, chunk) in all.iter().enumerate() {
        let text = chunk.text.to_lowercase();
        let text_words: HashSet<_> = words(&text).into_iter().collect();
        let mut score = terms
            .intersection(&text_words)
            .filter(|t| !t.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .count();
        if phrase.chars().count() >= 8 && words(&text).join(" ").contains(&phrase) {
            score += 4;
        }
        let mut matched = false;
        for ((kind, number), target_re) in targets.iter().zip(&patterns) {
            if let Some(m) = target_re.find_iter(&text).find(|m| {
                let rest = &text[m.end()..];
                !(rest.starts_with(|c: char| c.is_ascii_digit())
                    || rest
                        .strip_prefix('.')
                        .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit())))
            }) {
                score += 15;
                matched = true;
                if text[..m.start()].trim().trim_matches('#').trim().is_empty() {
                    score += 10;
                }
            }
            if kind == "section"
                && chunk
                    .section
                    .as_ref()
                    .is_some_and(|s| s.starts_with(&format!("{number} ")))
            {
                score += 15;
                matched = true;
            }
        }
        if score > 0 && (targets.is_empty() || matched) {
            ranked.push((std::cmp::Reverse(score), index));
        }
    }
    ranked.sort();
    let mut seen = HashSet::new();
    let mut result = vec![];
    for (_, index) in ranked {
        if seen.insert(index) {
            result.push(all[index].clone());
        }
        if targets.iter().any(|(kind, _)| kind == "table") {
            for adjacent in [
                index.checked_sub(1),
                index.checked_add(1).filter(|i| *i < all.len()),
            ]
            .into_iter()
            .flatten()
            {
                if !seen.contains(&adjacent)
                    && all[adjacent].page == all[index].page
                    && all[adjacent].text.trim_start().starts_with('|')
                {
                    seen.insert(adjacent);
                    result.push(all[adjacent].clone());
                }
            }
        }
        if result.len() >= limit {
            break;
        }
    }
    result.truncate(limit);
    result
}

fn pdf_words(s: &str) -> Vec<String> {
    static WORDS: OnceLock<Regex> = OnceLock::new();
    static BREAK: OnceLock<Regex> = OnceLock::new();
    let normalized = s.nfkc().collect::<String>().to_lowercase();
    let mut joined = normalized;
    loop {
        let next = re(&BREAK, r"([a-z])-\s*\n\s*([a-z])")
            .replace_all(&joined, "$1$2")
            .into_owned();
        if next == joined {
            break;
        }
        joined = next;
    }
    re(&WORDS, r"[a-z0-9]+|[가-힣]+")
        .find_iter(&joined)
        .map(|m| m.as_str().to_owned())
        .collect()
}

/// `physical_pages` must be extracted independently from the PDF, in physical page order.
pub fn verify_pages(mut results: Vec<Chunk>, physical_pages: Option<&[String]>) -> Vec<Chunk> {
    for chunk in &mut results {
        let page_text = chunk
            .page
            .and_then(|p| p.checked_sub(1))
            .and_then(|p| physical_pages.and_then(|pages| pages.get(p)));
        let source = pdf_words(&chunk.text.chars().take(1200).collect::<String>());
        let target = page_text.map(|p| pdf_words(p)).unwrap_or_default();
        let mut positions = vec![];
        for i in 0..source.len().saturating_sub(5) {
            let slice = &source[i..i + 6];
            if slice
                .iter()
                .filter(|w| w.chars().count() >= 3 && !w.chars().all(|c| c.is_ascii_digit()))
                .count()
                >= 3
                && target.windows(6).any(|w| w == slice)
            {
                positions.push(i);
            }
        }
        let matched = if source.len() < 24 {
            !positions.is_empty()
        } else {
            positions.iter().any(|i| *i < source.len() / 2)
                && positions.iter().any(|i| *i >= source.len() / 2)
        };
        if !matched {
            chunk.page = None;
        }
        chunk.extraction_status = if matched {
            "page_confirmed"
        } else {
            "page_unknown"
        }
        .into();
    }
    results
}

// Expand frequent research terms locally. Keep the original terms for bilingual papers.
pub(crate) fn question_terms(question: &str) -> HashSet<String> {
    let mut terms: HashSet<_> = words(&question.to_lowercase())
        .into_iter()
        .filter(|s| !is_stop(s))
        .collect();
    let compact = question.replace(char::is_whitespace, "");
    for (ko, en) in [
        ("학습", "train trained training"),
        ("데이터", "dataset datasets data"),
        ("훈련", "train training"),
        ("모델", "model models"),
        ("성능", "performance"),
        ("기울기", "gradient gradients"),
        ("그래디언트", "gradient gradients"),
        ("경사", "gradient gradients"),
        ("목적함수", "objective objectives"),
        ("손실", "loss losses"),
        ("동일", "identical"),
        ("확률", "probability"),
        ("경로", "path paths"),
        ("잡음", "noise"),
        ("노이즈", "noise"),
        ("확산", "diffusion"),
        ("최적수송", "optimal transport"),
        ("생성", "generated generation"),
        ("실험", "experimental experiments"),
        ("결과", "results"),
        ("비교", "comparison"),
        ("정확도", "accuracy"),
        ("오차", "error errors"),
        ("한계", "limitations limitation"),
        ("기여", "contribution contributions"),
        ("결론", "conclusion conclusions"),
        ("파장", "wavelength wavelengths"),
        ("광통신", "optical communication communications"),
        ("광학", "optical optics"),
        ("빔발산", "beam divergence"),
        ("발산각", "divergence angle"),
        ("안테나", "antenna"),
        ("직경", "diameter"),
        ("지름", "diameter"),
        ("질량", "mass"),
        ("전력", "power"),
        ("송신", "transmitter transmitted"),
        ("수신", "receiver received"),
        ("위성", "satellite satellites"),
        ("난류", "turbulence turbulent"),
        ("대기", "atmospheric atmosphere"),
        ("상향링크", "uplink"),
        ("하향링크", "downlink"),
        ("사전보상", "precompensation"),
        ("풍속", "wind speed speeds velocity velocities"),
        ("풍향", "wind direction"),
        ("선행각", "point ahead angle paa"),
        ("프레임", "frame frames"),
        ("매개변수", "parameters"),
        ("파라미터", "parameters"),
        ("시뮬레이션", "simulation"),
        ("로봇", "robot robotic robots"),
        ("행동", "action actions"),
        ("조작", "manipulation"),
    ] {
        if compact.contains(ko) {
            terms.extend(en.split_whitespace().map(str::to_owned));
        }
    }
    terms
}

// Numeric table rows must keep decimal points, signs, unit case and column order.
fn compact_line(s: &str) -> String {
    // Preserve separators between numeric columns (1 23 must not match 12 3).
    let mut result = String::new();
    let mut gap = false;
    for c in s.nfkd() {
        if c.is_whitespace() || c == '|' {
            gap = true;
            continue;
        }
        // PDF engines can detach acute and caron accents in author names.
        if matches!(c, 'ˇ' | '\u{030c}' | '\u{0301}') {
            continue;
        }
        if gap && c.is_ascii_digit() && result.ends_with(|p: char| p.is_ascii_digit()) {
            result.push(' ');
        }
        result.push(c);
        gap = false;
    }
    result
}

fn physical_line_matches(line: &str, physical: &[String]) -> bool {
    let key = compact_line(line);
    if key.is_empty() {
        return false;
    }
    physical.iter().any(|actual| {
        actual.match_indices(&key).any(|(start, _)| {
            let tail = &actual[start + key.len()..];
            if key.ends_with(|c: char| c.is_ascii_digit())
                && (tail.starts_with(|c: char| c.is_ascii_digit())
                    || tail
                        .strip_prefix('.')
                        .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())))
            {
                return false;
            }
            !key.starts_with(|c: char| c.is_ascii_digit())
                || !actual[..start]
                    .ends_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '−' | '.'))
        })
    })
}

fn table_body(text: &str) -> bool {
    text.lines()
        .filter(|line| {
            line.contains(|c: char| c.is_ascii_digit()) && line.split_whitespace().count() >= 2
        })
        .count()
        >= 2
        || text.lines().any(|line| {
            line.trim_start().starts_with('|') && line.contains(|c: char| c.is_ascii_digit())
        })
}

fn caption_results(
    document: &Document,
    question: &str,
    pages: Option<&[String]>,
) -> Option<Vec<Chunk>> {
    static TARGET: OnceLock<Regex> = OnceLock::new();
    static CAPTION: OnceLock<Regex> = OnceLock::new();
    let target = re(
        &TARGET,
        r"(?i)\b(table|figure|fig\.?|표|그림)\s*([0-9]+(?:\.[0-9]+)*|[ivxlcdm]+)",
    )
    .captures(question)?;
    let is_table = target[1].eq_ignore_ascii_case("table") || &target[1] == "표";
    let number = &target[2];
    if question[target.get(2)?.end()..].starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let caption_re = re(
        &CAPTION,
        r"(?im)^\s*#*\s*(table|figure|fig\.?)\s*([0-9]+(?:\.[0-9]+)*|[ivxlcdm]+)([^\n]*)",
    );
    let all = chunks(document);
    let mut hits = vec![];
    for (index, chunk) in all.iter().enumerate() {
        for caption in caption_re.captures_iter(&chunk.text) {
            if is_table != caption[1].eq_ignore_ascii_case("table")
                || !number.eq_ignore_ascii_case(&caption[2])
            {
                continue;
            }
            let rest = caption[3].trim_start();
            // Reject running text such as "Table 2 shows ...".
            if !rest.is_empty()
                && !rest.starts_with([':', '.', '|', '–', '—', '-'])
                && !rest.starts_with(char::is_uppercase)
            {
                continue;
            }
            let mut hit = chunk.clone();
            let mut evidence = chunk.text.as_str();
            let mut extra = None;
            if is_table && !table_body(evidence) {
                for near in [index.checked_add(1), index.checked_sub(1)]
                    .into_iter()
                    .flatten()
                    .filter_map(|i| all.get(i))
                {
                    if near.page == chunk.page
                        && table_body(&near.text)
                        && !caption_re.is_match(&near.text)
                    {
                        extra = Some(near.text.as_str());
                        break;
                    }
                }
            } else if !is_table {
                evidence = chunk.text[caption.get(0).unwrap().start()..].trim();
            }
            let mut text = match extra {
                Some(rows) => format!("{evidence}\n\n{rows}"),
                None => evidence.to_owned(),
            };
            if text.chars().count() > 1200 {
                hit.truncated = true;
                text = text.chars().take(1200).collect();
            }
            hit.chunk_sha256 = hash(&text);
            hit.text = text;
            let physical = hit
                .page
                .and_then(|n| n.checked_sub(1))
                .and_then(|n| pages?.get(n));
            let confirmed = physical.is_some_and(|page| {
                let lines: Vec<_> = page.lines().map(compact_line).collect();
                hit.text
                    .lines()
                    .filter(|s| !s.trim_matches([' ', '|', ':', '-']).is_empty())
                    .all(|line| physical_line_matches(line, &lines))
            });
            hit.extraction_status = if confirmed {
                "page_confirmed"
            } else {
                hit.page = None;
                "page_unknown"
            }
            .into();
            hits.push(hit);
        }
    }
    hits.sort_by_key(|c| (c.page.is_none(), is_table && !table_body(&c.text)));
    hits.truncate(4);
    Some(hits)
}

pub(crate) fn retrieve_for_chat(
    document: &Document,
    question: &str,
    physical_pages: Option<&[String]>,
    selection: Option<&str>,
) -> Vec<Chunk> {
    if let Some(hits) = caption_results(document, question, physical_pages) {
        return hits;
    }
    let mut hits = search(document, question, 4);
    if hits.is_empty()
        && let Some(text) = selection
    {
        hits = search(document, text, 4);
    }
    verify_pages(hits, physical_pages)
}
