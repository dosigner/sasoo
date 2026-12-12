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
    let authors = field("Author").or_else(|| {
        lines.take(5).find_map(|line| {
            ["Authors:", "Author:", "By "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 512)
                .map(str::to_owned)
        })
    });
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
