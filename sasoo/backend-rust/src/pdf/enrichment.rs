//! Keep optional PDF evidence inside the hashed document. Older documents have none.
use super::DocumentArtifact;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use xberg_native_pdf::{PdfDocument, optional_content::decode_pdf_text_string};

#[derive(Serialize, Deserialize)]
pub(crate) struct NativeDocument {
    #[serde(flatten)]
    pub document: DocumentArtifact,
    #[serde(default)]
    pub metadata: Option<Metadata>,
    #[serde(default)]
    pub words: Vec<Vec<Word>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<Image>,
}

impl std::ops::Deref for NativeDocument {
    type Target = DocumentArtifact;
    fn deref(&self) -> &Self::Target {
        &self.document
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Metadata {
    pub title: Option<String>,
    pub authors: Option<String>,
    pub doi: Option<String>,
    pub year: Option<i32>,
    pub domain: String,
}

static NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\p{Lu}[\p{L}\p{M}.'’-]*(?:\s+\p{Lu}[\p{L}\p{M}.'’-]*){1,4}$").unwrap()
});
static NON_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(section|figure|table|university|institute|department|college|laboratory|research|school|chapter|keywords|introduction|conclusion)\b").unwrap()
});

// A flattened row loses its column breaks. Require each pair of name tokens
// to agree with the corresponding email on the following contact row.
fn column_byline(header: &str) -> Option<String> {
    if !header.contains('@') {
        return None;
    }
    let mut names = Vec::new();
    let mut block = Vec::new();
    let mut lines = header
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(24);
    lines.next()?;
    for line in lines {
        if line.to_ascii_lowercase().starts_with("abstract") {
            break;
        }
        if !line.contains('@') {
            block.push(line);
            continue;
        }
        let contacts = line
            .split_whitespace()
            .map(|s| s.split_once('@').map(|(local, _)| local.to_lowercase()))
            .collect::<Option<Vec<_>>>()?;
        if !(2..=8).contains(&contacts.len()) {
            return None;
        }
        let mut candidates = block.drain(..).filter_map(|row| {
            let tokens: Vec<_> = row.split_whitespace().collect();
            if tokens.len() != contacts.len() * 2 {
                return None;
            }
            tokens
                .chunks_exact(2)
                .zip(&contacts)
                .map(|(pair, local)| {
                    let first = pair[0];
                    let last = pair[1].trim_end_matches(['*', '∗', '†', '‡']);
                    let name = format!("{first} {last}");
                    (NAME.is_match(&name)
                        && !NON_NAME.is_match(&name)
                        && [first, last]
                            .iter()
                            .any(|s| s.chars().count() >= 3 && local.contains(&s.to_lowercase())))
                    .then_some(name)
                })
                .collect::<Option<Vec<_>>>()
        });
        names.extend(candidates.next()?);
        if candidates.next().is_some() {
            return None;
        }
    }
    let value = names.join(", ");
    (!value.is_empty() && value.len() <= 2048).then_some(value)
}

pub(super) fn publication_cover(text: &str) -> bool {
    if text.len() > 1600 {
        return false;
    }
    let text = text.to_ascii_lowercase();
    text.contains("accepted for publication")
        && (text.contains("doi:") || text.contains("permission"))
        && !text.contains("abstract")
}

// Some TeX PDFs draw acute accents as separate glyphs. Only use a glyph row
// when its letters and punctuation match the candidate in reading order.
fn accented_line(pdf: &PdfDocument, index: usize, line: &str) -> Option<String> {
    use unicode_normalization::UnicodeNormalization;
    let chars = pdf.extract_chars(index).ok()?;
    if chars.len() > 20000 {
        return None;
    }
    let accents: Vec<_> = chars.iter().filter(|c| c.char == '´').take(65).collect();
    if accents.len() > 64 {
        return None;
    }
    let plain = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace() && !"´*∗†‡".contains(*c))
            .collect::<String>()
    };
    let expected = plain(line);
    for accent in &accents {
        let same_row = |y: f32| (y - accent.bbox.y).abs() < 1.0;
        let row: Vec<_> = chars
            .iter()
            .filter(|c| c.char != '´' && same_row(c.bbox.y))
            .collect();
        if plain(&row.iter().map(|c| c.char).collect::<String>()) != expected {
            continue;
        }
        let mut text = String::new();
        let mut count = 0;
        for c in row {
            let marked = accents.iter().any(|a| {
                let x = a.bbox.x + a.bbox.width / 2.0;
                same_row(a.bbox.y) && c.bbox.x <= x && x < c.bbox.x + c.bbox.width
            });
            if marked && c.char.is_alphabetic() {
                text.push(if c.char == 'ı' { 'i' } else { c.char });
                text.push('\u{301}');
                count += 1;
            } else {
                if c.char.is_uppercase() && text.ends_with('.') {
                    text.push(' ');
                }
                text.push(c.char);
            }
        }
        if count == line.matches('´').count() {
            return Some(text.nfc().collect());
        }
    }
    None
}

pub(super) fn page_byline(pdf: &PdfDocument, index: usize, text: &str) -> Option<String> {
    let header: String = text.chars().take(3000).collect();
    numbered_byline(&header)
        .or_else(|| column_byline(&header))
        .or_else(|| {
            let line = header
                .lines()
                .filter(|line| !line.trim().is_empty())
                .take(8)
                .find(|s| s.contains('´') && s.contains(','))?;
            let repaired = accented_line(pdf, index, line)?;
            numbered_byline(&header.replacen(line, &repaired, 1))
        })
}

// Require affiliation marks or a name list just before the abstract. Avoid a
// title, abstract, or an unlabelled column of affiliations as a list of people.
fn numbered_byline(header: &str) -> Option<String> {
    static AND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:\s*,\s*|\s+)and\s+").unwrap());
    static MARK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]{1,2}(?:,[0-9*∗†‡]+)*$").unwrap());
    static COMBINED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*∗†‡],(\d{1,2})\b").unwrap());
    let lines: Vec<_> = header
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(20)
        .collect();
    for start in 1..lines.len().min(8) {
        if lines[start - 1]
            .to_ascii_lowercase()
            .starts_with("abstract")
        {
            break;
        }
        if lines[start - 1].ends_with(',') || !lines[start].contains(',') {
            continue;
        }
        let mut end = start;
        while end + 1 < lines.len() && (lines[end].ends_with(',') || lines[end] == "and") {
            end += 1;
        }
        let Some(next) = lines.get(end + 1) else {
            continue;
        };
        let byline = lines[start..=end].join(" ");
        let byline = byline.strip_prefix("1 ").unwrap_or(&byline);
        if byline.len() > 2048 || NON_NAME.is_match(byline) {
            continue;
        }
        let combined = COMBINED.replace_all(byline, "$1");
        let separated = AND.replace_all(&combined, ", ");
        let parts: Vec<_> = separated.split(',').map(str::trim).collect();
        if parts.len() < 2 || parts.iter().any(|part| part.is_empty()) {
            continue;
        }
        let marks: Vec<_> = lines[start - 1].split_whitespace().collect();
        let detached = marks.len() == parts.len() && marks.iter().all(|mark| MARK.is_match(mark));
        let credit = next.to_ascii_lowercase();
        let group = parts.len() >= 4
            && end > start
            && parts[0].ends_with(['*', '∗', '†', '‡'])
            && !parts[0].contains(char::is_whitespace)
            && parts[0].chars().filter(|c| c.is_uppercase()).count() >= 2;
        let supported_list = (credit.starts_with("abstract")
            || (end > start && credit.contains("authors listed in")))
            && parts.len() >= 3
            && AND.is_match(byline);
        let affiliation =
            next.starts_with('1') || next.contains('@') || byline.contains(['*', '∗', '†', '‡']);
        if !supported_list && !affiliation {
            continue;
        }
        let mut names = Vec::new();
        for part in &parts {
            let name = part
                .trim_end_matches(|c: char| c.is_ascii_digit() || "*∗†‡".contains(c))
                .trim_end();
            if group && names.is_empty() && name.chars().all(char::is_alphabetic) {
                names.push(name);
                continue;
            }
            if !(detached || supported_list || group || name != *part) || !NAME.is_match(name) {
                break;
            }
            names.push(name);
        }
        if names.len() == parts.len() {
            return Some(names.join(", "));
        }
    }
    None
}

pub(super) fn metadata(pdf: &PdfDocument, first: &str) -> Metadata {
    let info = pdf
        .trailer()
        .as_dict()
        .and_then(|t| t.get("Info"))
        .and_then(|obj| pdf.resolve_object(obj).ok());
    let field = |key: &str| -> Option<String> {
        let obj = pdf
            .resolve_object(info.as_ref()?.as_dict()?.get(key)?)
            .ok()?;
        let bytes = obj.as_string()?;
        if bytes.len() > 8192 {
            return None;
        }
        let value = decode_pdf_text_string(bytes)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        (!value.is_empty() && !value.chars().any(char::is_control) && value.len() <= 2048)
            .then_some(value)
    };
    let header: String = first.chars().take(3000).collect();
    let mut lines = header.lines().map(str::trim).filter(|s| !s.is_empty());
    let first_line = lines.next().unwrap_or("");
    let title = field("Title")
        .filter(|s| !s.eq_ignore_ascii_case("untitled"))
        .or_else(|| {
            (first_line.len() <= 400
                && first_line.split_whitespace().count() >= 2
                && !first_line.to_lowercase().starts_with("abstract")
                && !first_line.contains("10."))
            .then(|| first_line.to_owned())
        });
    // Document Info has priority. XMP dc:creator is a list, not the PDF producer.
    let authors = field("Author")
        .filter(|s| s.chars().any(char::is_alphabetic))
        .or_else(|| {
            let xmp = xberg_native_pdf::extractors::XmpExtractor::extract(pdf).ok()??;
            let names = xmp
                .dc_creator
                .iter()
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|s| s.chars().any(char::is_alphabetic) && !s.chars().any(char::is_control))
                .collect::<Vec<_>>()
                .join(", ");
            (!names.is_empty() && names.len() <= 2048).then_some(names)
        })
        .or_else(|| {
            lines.take(5).find_map(|line| {
                ["Authors:", "Author:", "By "]
                    .iter()
                    .find_map(|prefix| line.strip_prefix(prefix))
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.len() <= 512)
                    .map(str::to_owned)
            })
        })
        .or_else(|| page_byline(pdf, 0, &header));
    static DOI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b10\.[0-9]{4,9}/[-._;()/:a-z0-9]+").unwrap());
    let doi = field("DOI")
        .iter()
        .map(String::as_str)
        .chain([header.as_str()])
        .find_map(|s| DOI.find(s))
        .map(|m| m.as_str().trim_end_matches(['.', ',', ';']).to_owned())
        .filter(|s| s.len() <= 255);
    static YEAR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:published(?: online)?|publication date|copyright|©|year)[: ,]*(?:[a-z0-9, /-]{0,24}\b)?((?:19|20)[0-9]{2})\b").unwrap()
    });
    let year = field("Year")
        .or_else(|| field("PublicationYear"))
        .and_then(|s| s.parse().ok())
        .filter(|y| (1900..=2099).contains(y))
        .or_else(|| YEAR.captures(&header)?.get(1)?.as_str().parse().ok());
    let subject = format!(
        "{} {} {} {}",
        title.as_deref().unwrap_or(""),
        field("Subject").unwrap_or_default(),
        field("Keywords").unwrap_or_default(),
        header
    )
    .to_lowercase();
    let domain = [
        (
            "optics",
            &["optics", "photonics", "optical", "waveguide", "광학"][..],
        ),
        (
            "ai_ml",
            &[
                "machine learning",
                "deep learning",
                "neural network",
                "딥러닝",
            ],
        ),
        ("bio", &["genomics", "biological", "protein", "biology"]),
        ("ee", &["semiconductor", "integrated circuit", "transistor"]),
    ]
    .into_iter()
    .find(|(_, keys)| keys.iter().any(|key| subject.contains(key)))
    .map_or("general", |(domain, _)| domain)
    .to_owned();
    Metadata {
        title,
        authors,
        doi,
        year,
        domain,
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Word {
    pub text: String,
    pub coords: [f32; 4],
}

pub(super) fn words(pdf: &PdfDocument, index: usize, page: &super::Page) -> Vec<Word> {
    // Limit this adapter to the page frame verified by the coordinate fixture.
    if page.rotation_deg != 0
        || page.user_unit != 1.0
        || page.media_box != page.crop_box
        || page.media_box[..2] != [0., 0.]
    {
        return vec![];
    }
    let Ok(words) = pdf.extract_words(index) else {
        return vec![];
    };
    words
        .into_iter()
        .map(|word| {
            let b = word.bbox;
            Word {
                text: word.text,
                coords: [b.x, b.y, b.x + b.width, b.y + b.height],
            }
        })
        .collect()
}

impl NativeDocument {
    pub(crate) fn highlight(&self, page: usize, text: &str) -> Option<Vec<[f32; 4]>> {
        let words = self.words.get(page.checked_sub(1)?)?;
        let tokens: Vec<_> = text.split_whitespace().collect();
        if tokens.is_empty() || tokens.len() > 256 {
            return None;
        }
        let mut matches = words.windows(tokens.len()).filter(|window| {
            window
                .iter()
                .map(|w| w.text.as_str())
                .eq(tokens.iter().copied())
        });
        let hit = matches.next()?;
        let [left, bottom, right, top] = self.pages.get(page - 1)?.crop_box;
        if matches.next().is_some()
            || hit.iter().any(|w| {
                let [x, y, r, t] = w.coords.map(f64::from);
                !(left <= x && x < r && r <= right && bottom <= y && y < t && t <= top)
            })
        {
            return None;
        }
        Some(hit.iter().map(|w| w.coords).collect())
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Image {
    pub page: u32,
    pub bbox: [f32; 4],
    pub caption: Option<String>,
    pub digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub encoded: String,
}

impl Image {
    fn name(&self, index: usize) -> String {
        format!("embedded-{}.png", index + 1)
    }

    pub(super) fn stage(
        &mut self,
        folder: &std::path::Path,
        index: usize,
    ) -> crate::error::Result<()> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let bytes = STANDARD
            .decode(std::mem::take(&mut self.encoded))
            .map_err(|_| crate::error::SasooError::Incomplete("Invalid figure encoding".into()))?;
        if bytes.len() > 4 * 1024 * 1024
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || self.digest != super::artifacts::hash(&bytes)
        {
            return Err(crate::error::SasooError::Incomplete(
                "Invalid figure bytes".into(),
            ));
        }
        super::artifacts::write_new(&folder.join(self.name(index)), &bytes)
    }

    pub(super) fn insert(
        &self,
        tx: &rusqlite::Transaction<'_>,
        id: i64,
        folder: &str,
        index: usize,
    ) -> crate::error::Result<()> {
        let path = format!("{folder}/figures/{}", self.name(index));
        tx.execute("INSERT INTO figures(paper_id,figure_num,caption,file_path,page_number,bbox_json,extraction_engine,resolver_version,extraction_status)
            VALUES(?1,?2,?3,?4,?5,?6,'xberg-embedded-image',?7,'partial')",
            rusqlite::params![id,format!("Image {}",index+1),self.caption,path,self.page,serde_json::json!(self.bbox).to_string(),self.digest])
            .map_err(crate::storage::db::db_sql_error)?;
        Ok(())
    }
}

pub(super) fn extract_images(
    pdf: &PdfDocument,
    index: usize,
    text: &str,
    images: &mut Vec<Image>,
    remaining: &mut usize,
) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    if text.trim().is_empty() || *remaining == 0 || images.len() >= 64 {
        return;
    }
    let Ok(handles) = pdf.page_image_handles(index) else {
        return;
    };
    static LABEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*(?:fig(?:ure)?\.?|그림)\s*\d+\s*[:.]").unwrap());
    let mut captions = text.lines().filter(|s| LABEL.is_match(s));
    let caption = captions
        .next()
        .filter(|_| handles.len() == 1 && captions.next().is_none())
        .map(|line| line.chars().take(1000).collect::<String>());
    for handle in handles.into_iter().take(64) {
        if images.len() >= 64 || *remaining == 0 {
            break;
        }
        let b = handle.bbox;
        let bbox = [b.x, b.y, b.x + b.width, b.y + b.height];
        if !bbox.iter().all(|v| v.is_finite())
            || b.width < 32.
            || b.height < 32.
            || handle.width < 96
            || handle.height < 64
            || u64::from(handle.width) * u64::from(handle.height) > 8_000_000
        {
            continue;
        }
        let Ok(bytes) = handle.decode().and_then(|img| img.to_png_bytes()) else {
            continue;
        };
        if bytes.len() > 4 * 1024 * 1024 || bytes.len() > *remaining {
            continue;
        }
        *remaining -= bytes.len();
        images.push(Image {
            page: index as u32 + 1,
            bbox,
            caption: caption.clone(),
            digest: super::artifacts::hash(&bytes),
            encoded: STANDARD.encode(&bytes),
        });
    }
}

#[cfg(test)]
mod author_tests {
    use super::*;

    fn document(author: &str, entries: &str) -> PdfDocument {
        let xmp = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator><rdf:Seq>{entries}</rdf:Seq></dc:creator><xmp:CreatorTool xmlns:xmp="http://ns.adobe.com/xap/1.0/">Printer</xmp:CreatorTool></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        fixture(&[
            "<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R >>".to_string(),
            "<< /Type /Pages /Count 0 /Kids [] >>".to_string(),
            format!(
                "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp}\nendstream",
                xmp.len()
            ),
            format!("<< /Author ({author}) >>"),
        ])
    }

    fn fixture(objects: &[String]) -> PdfDocument {
        let size = objects.len() + 1;
        let mut bytes = String::from("%PDF-1.7\n");
        let mut xref = format!("xref\n0 {size}\n0000000000 65535 f \n");
        for (i, obj) in objects.iter().enumerate() {
            xref.push_str(&format!("{:010} 00000 n \n", bytes.len()));
            bytes.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", i + 1));
        }
        bytes.push_str(&format!(
            "{xref}trailer\n<< /Size {size} /Root 1 0 R /Info 4 0 R >>\nstartxref\n{}\n%%EOF\n",
            bytes.len()
        ));
        PdfDocument::from_bytes(bytes.into_bytes()).unwrap()
    }

    #[test]
    fn accent_position_must_agree_with_the_same_byline() {
        // Courier at 10 pt advances 6 pt. The accent is over the second letter.
        let content = r"BT /F1 10 Tf 1 0 0 1 50 700 Tm (Lena Doe, Sam Poe, and Kim Roe) Tj 1 0 0 1 56 700 Tm (\264) Tj ET";
        let doc = fixture(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".into(),
            "<< >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>".into(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream",content.len()),
        ]);
        let header = "Title\nLena ´ Doe, Sam Poe, and Kim Roe\nAbstract";
        assert_eq!(
            page_byline(&doc, 0, header).as_deref(),
            Some("Léna Doe, Sam Poe, Kim Roe")
        );
        assert!(page_byline(&doc, 0, &header.replace("Sam", "Dan")).is_none());
    }

    #[test]
    fn creator_sequence_fills_missing_author_but_not_creator_tool() {
        let entries = "<rdf:li>A. Tester</rdf:li><rdf:li>Kim Example</rdf:li>";
        assert_eq!(
            metadata(&document("", entries), "").authors.as_deref(),
            Some("A. Tester, Kim Example")
        );
        assert_eq!(
            metadata(&document("Explicit Author", entries), "")
                .authors
                .as_deref(),
            Some("Explicit Author")
        );
        assert!(metadata(&document("", ""), "").authors.is_none());
    }

    #[test]
    fn numbered_byline_requires_names_and_affiliation_evidence() {
        let doc = document("", "");
        for header in [
            "Sample Title
Ari Tester1, Bo Example2 and Cam Writer3
{1x,2y,3z}@example.org",
            "Sample Title
1,* 1,2,† 2
Ari Tester , Bo Example , AND Cam Writer
1University of Testing
2Research Lab",
        ] {
            assert_eq!(
                metadata(&doc, header).authors.as_deref(),
                Some("Ari Tester, Bo Example, Cam Writer")
            );
        }
        for header in [
            "Title
Phase One1, Phase Two2",
            "Title
University of Testing, Example Lab
1Research Lab",
            "Title
Abstract
Ari Tester1, Bo Example2
1Institute",
        ] {
            assert!(metadata(&doc, header).authors.is_none());
        }
    }

    #[test]
    fn first_page_handles_mixed_markers_and_wrapped_lists() {
        for line in [
            "Ari Tester∗,1, Bo Example2, Cam Writer1",
            "Ari Tester, Bo Example, and Cam Writer",
            "1 Ari Tester∗, Bo Example†,\nCam Writer∗",
        ] {
            let header = format!("Methods and Results\n{line}\nAbstract—Methods");
            assert_eq!(
                numbered_byline(&header).as_deref(),
                Some("Ari Tester, Bo Example, Cam Writer")
            );
        }
        assert!(
            numbered_byline("Title\nSection One, Section Two, and Section Three\nAbstract")
                .is_none()
        );
    }

    #[test]
    fn only_short_publication_notices_allow_a_second_page() {
        let notice = "Accepted for publication. DOI: 10.1234/example";
        assert!(publication_cover(notice));
        assert!(!publication_cover("Title and DOI: 10.1234/example"));
        assert!(!publication_cover(&format!("{notice}\nAbstract—Research")));
        assert!(!publication_cover(&notice.repeat(40)));
    }

    #[test]
    fn wrapped_authors_need_a_credit_or_a_marked_group() {
        for (header, expected) in [
            (
                "Title\nAri Tester, Bo Example,\nCam Writer, and Dee Writer\nLab. Authors listed in alphabetical order.",
                "Ari Tester, Bo Example, Cam Writer, Dee Writer",
            ),
            (
                "Title\nLabAI∗ , Ari Tester,\nBo Example, Cam Writer\nFigure 1",
                "LabAI, Ari Tester, Bo Example, Cam Writer",
            ),
        ] {
            assert_eq!(numbered_byline(header).as_deref(), Some(expected));
        }
        for header in [
            "Title\nAri Tester, Bo Example,\nCam Writer, and Dee Writer\nFigure 1",
            "Title\nLabAI∗, Ari Tester,\nBad data, Cam Writer\nFigure 1",
            "Title\nPhase One, Phase Two, and Phase Three\nAuthors unknown",
        ] {
            assert!(numbered_byline(header).is_none());
        }
    }

    #[test]
    fn columns_require_matching_contacts_in_order() {
        let doc = document("", "");
        let header = "Title\nAri Tester∗ Bo Example\nNorth Lab South Lab\ntester@test.org bo.example@test.org\nCam Writer Dee Reader\nSome Group Another Group\ncam@test.org reader@test.org\nAbstract";
        assert_eq!(
            metadata(&doc, header).authors.as_deref(),
            Some("Ari Tester, Bo Example, Cam Writer, Dee Reader")
        );
        for invalid in [
            header.replace("reader@", "someone@"),
            header.replace("Dee Reader", "Dee M Reader"),
            header.replace(
                "tester@test.org bo.example@test.org",
                "bo.example@test.org tester@test.org",
            ),
            format!("Title\nAbstract\n{header}"),
        ] {
            assert!(metadata(&doc, &invalid).authors.is_none());
        }
    }
}
