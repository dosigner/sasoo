//! Local report covers are independent of provider approvals and visualization edits.
use super::{DbAccess, LibraryReader, PaperId, Result, SasooError, Value, bad, json};
use crate::{analysis::stage::python_str, storage::legacy::latest_results};
use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use std::{fs, io::Write};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 1600;
const BLUE: [u8; 3] = [59, 130, 246];
const INK: [u8; 3] = [33; 3];
const WHITE: [u8; 3] = [255; 3];

struct Pen(PathBuilder);
impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, -y)
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, -y)
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, -b, x, -y)
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, -b, c, -d, x, -y)
    }
    fn close(&mut self) {
        self.0.close()
    }
}

struct Cover<'a> {
    pixels: Pixmap,
    font: FontRef<'a>,
    y: f32,
}

fn paint([r, g, b]: [u8; 3]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, 255);
    paint
}

impl Cover<'_> {
    fn bar(&mut self, height: f32, color: [u8; 3]) {
        let rect = Rect::from_xywh(0., self.y, WIDTH as f32, height).unwrap();
        self.pixels
            .fill_rect(rect, &paint(color), Transform::identity(), None);
    }
    fn heading(&mut self, title: &str) {
        self.y += 15.;
        self.bar(32., [245; 3]);
        self.y += 4.;
        self.text(title, 20., BLUE, 1);
        self.y += 8.;
    }
    fn text(&mut self, text: &str, size: f32, color: [u8; 3], mut lines: usize) {
        let outlines = self.font.outline_glyphs();
        let map = self.font.charmap();
        let scale = Size::new(size);
        let loc = LocationRef::default();
        let metrics = self.font.glyph_metrics(scale, loc);
        let mut x = 30.;
        let paint = paint(color);
        for ch in text.chars().take(4096) {
            let glyph = map.map(ch).unwrap_or_default();
            let advance = metrics.advance_width(glyph).unwrap_or(size);
            if x + advance > 1170. || ch == '\n' {
                lines -= 1;
                if lines == 0 {
                    break;
                }
                x = 30.;
                self.y += size + 6.;
                if ch.is_whitespace() {
                    continue;
                }
            }
            if !ch.is_whitespace()
                && let Some(outline) = outlines.get(glyph)
            {
                let mut pen = Pen(PathBuilder::new());
                if outline
                    .draw(DrawSettings::unhinted(scale, loc), &mut pen)
                    .is_ok()
                    && let Some(path) = pen.0.finish()
                {
                    self.pixels.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::from_translate(x, self.y + size),
                        None,
                    );
                }
            }
            x += advance;
        }
        self.y += size + 6.;
    }
}

fn render(paper: &Value, phases: &Value, recipe: bool) -> Result<Vec<u8>> {
    let data = [
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        r"C:\Windows\Fonts\malgun.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
    ]
    .iter()
    .find_map(|path| fs::read(path).ok())
    .ok_or_else(|| SasooError::Unsupported("No local cover font available".into()))?;
    let font = FontRef::from_index(&data, 0)
        .map_err(|_| SasooError::Unsupported("Invalid cover font".into()))?;
    let mut page = Cover {
        pixels: Pixmap::new(WIDTH, HEIGHT).unwrap(),
        font,
        y: 0.,
    };
    page.pixels.fill(Color::WHITE);
    page.bar(80., BLUE);
    page.y = 22.;
    page.text("SASOO - Paper Summary", 28., WHITE, 1);
    page.y = 100.;
    page.text(paper["title"].as_str().unwrap_or("Untitled"), 28., INK, 4);
    page.y += 10.;
    let field = |k: &str| {
        if paper[k].is_null() {
            "N/A".to_string()
        } else {
            python_str(&paper[k])
        }
    };
    for line in [
        format!("Authors: {}", field("authors")),
        format!("Year: {} | Journal: {}", field("year"), field("journal")),
        format!(
            "Domain: {} | Agent: {}",
            field("domain"),
            field("agent_used")
        ),
    ] {
        page.text(&line, 16., [100; 3], 1)
    }
    if let Some(summary) = phases["screening"]["summary"].as_str() {
        page.heading("Screening Summary");
        page.text(summary, 16., INK, 6);
    }
    if recipe && phases["recipe"].is_object() {
        page.heading("Recipe Card");
        if let Some(obj) = phases["recipe"]["objective"].as_str() {
            page.text(&format!("Objective: {obj}"), 16., INK, 3);
        }
        if let Some(steps) = phases["recipe"]["steps"]
            .as_array()
            .filter(|v| !v.is_empty())
        {
            page.text("Steps:", 20., INK, 1);
            for (i, step) in steps.iter().take(8).enumerate() {
                page.text(&format!("{}. {}", i + 1, python_str(step)), 16., INK, 2);
            }
        }
    }
    if phases["deep_dive"].is_object() {
        page.heading("Key Insights");
        for (key, sign) in [("strengths", "+"), ("weaknesses", "-")] {
            if let Some(items) = phases["deep_dive"][key].as_array() {
                for item in items.iter().take(3) {
                    page.text(&format!("{sign} {}", python_str(item)), 16., INK, 2);
                }
            }
        }
    }
    page.y = 1560.;
    page.bar(40., BLUE);
    page.y += 8.;
    page.text("Generated by Sasoo AI Co-Scientist", 16., WHITE, 1);
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::Fast);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(page.pixels.data()))
        .map_err(|_| SasooError::Internal("Could not encode cover".into()))?;
    Ok(bytes)
}

fn save(reader: &LibraryReader, id: PaperId, include_recipe: bool) -> Result<Value> {
    let row = reader.paper_row(id)?;
    let dir = reader.paper_dir(&row)?;
    let paper = Value::Object(row);
    let folder = paper["folder_name"].as_str().ok_or_else(bad)?;
    if dir.file_name().and_then(|v| v.to_str()) != Some(folder)
        || !dir.starts_with(reader.root.join("library"))
    {
        return Err(bad());
    }
    let mut snapshot = reader.analysis(id, "results")?;
    let phases = if snapshot["status"]["execution_id"].is_string() {
        snapshot["current_results"].take()
    } else {
        let mut data = json!({});
        for (key, row) in latest_results(&reader.db, id)? {
            if matches!(key.as_str(), "screening" | "recipe" | "deep_dive") {
                data[key] = serde_json::from_str(&row.result).unwrap_or_default();
            }
        }
        data
    };
    let bytes = render(&paper, &phases, include_recipe)?;
    if reader.paper_row(id)?.get("folder_name") != Some(&paper["folder_name"]) {
        return Err(super::stale());
    }
    let output = dir.join("paperbanana");
    for path in [&dir, &output] {
        match fs::create_dir(path) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        if path.canonicalize()? != *path || !path.is_dir() {
            return Err(SasooError::Forbidden("Invalid cover directory".into()));
        }
    }
    let name = format!("summary_{}.png", id.0);
    let path = output.join(&name);
    let temp = output.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::File::create_new(&temp)?;
    let result = file.write_all(&bytes);
    drop(file);
    if let Err(error) = result.and_then(|_| fs::rename(&temp, &path)) {
        let _ = fs::remove_file(temp);
        return Err(error.into());
    }
    let encoded = percent_encoding::utf8_percent_encode(folder, percent_encoding::NON_ALPHANUMERIC);
    Ok(
        json!({"paper_id":id.0,"image_path":path,"image_url":format!("/static/library/{encoded}/paperbanana/{name}"),"width":WIDTH,"height":HEIGHT}),
    )
}

pub(super) async fn generate(reader: &LibraryReader, id: PaperId, input: Value) -> Result<Value> {
    if reader.db.access() != DbAccess::ServerOwner {
        return Err(SasooError::Forbidden("Read-only library".into()));
    }
    if ["style", "language"]
        .iter()
        .any(|k| input.get(k).is_some_and(|v| !v.is_string()))
        || ["include_recipe", "include_figures"]
            .iter()
            .any(|k| input.get(k).is_some_and(|v| !v.is_boolean()))
    {
        return Err(bad());
    }
    let recipe = input["include_recipe"].as_bool().unwrap_or(true);
    // A platform font collection can occupy tens of megabytes.
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = LIMIT
        .acquire()
        .await
        .map_err(|_| SasooError::Internal("Cover renderer unavailable".into()))?;
    let reader = reader.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        save(&reader, id, recipe)
    })
    .await
    .map_err(|_| SasooError::Internal("Cover renderer stopped".into()))?
}
