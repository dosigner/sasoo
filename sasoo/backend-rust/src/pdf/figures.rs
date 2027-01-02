//! One figure per "Fig. N" caption: find the drawing next to its caption, then render that region.
//!
//! Captions decide how many figures a paper has. Embedded images do not: a chart is often pure
//! vector paths, and one figure is often dozens of image tiles.
use hayro::{
    RenderCache, RenderSettings,
    hayro_interpret::{InterpreterSettings, util::TransformExt},
    hayro_syntax::{Pdf, page::Page},
    render_into,
    vello_cpu::{
        Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit,
        color::palette::css::WHITE,
        kurbo::{Affine, Rect},
    },
};
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::LazyLock,
    time::{Duration, Instant},
};
use unicode_normalization::char::compose;
use xberg_native_pdf::{
    PdfDocument,
    layout::{TextChar, Word},
};

/// left, bottom, right, top in unrotated PDF user space (points, y up).
pub(super) type Bounds = [f64; 4];

const DPI: f64 = 200.;
const MAX_PIXELS: f64 = 8_000_000.;
const MAX_FIGURES: usize = 200;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const MAX_CAPTION_CHARS: usize = 1000;
const MAX_RULES: usize = 1000;
// The import worker is killed at 90 s. Keep the text import when the figures would exceed that.
const LAST_RENDER_START: Duration = Duration::from_secs(60);

struct Line {
    text: String,
    bounds: Bounds,
    words: Vec<(String, Bounds)>,
}

/// The parts of one page that decide where its figures are.
pub(super) struct Layout {
    page: Bounds,
    lines: Vec<Line>,
    /// Vector paths and image placements.
    shapes: Vec<Bounds>,
    drawn: Vec<(String, Bounds)>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Figure {
    pub number: u32,
    pub page_index: usize,
    pub caption: String,
    /// None when no drawing was found next to the caption.
    pub region: Option<Bounds>,
}

pub(super) fn layout(pdf: &PdfDocument, index: usize, page: Bounds) -> Layout {
    let bounds = |r: xberg_native_pdf::geometry::Rect| {
        [r.x, r.y, r.x + r.width, r.y + r.height].map(f64::from)
    };
    let mut shapes: Vec<Bounds> = pdf
        .page_image_handles(index)
        .unwrap_or_default()
        .iter()
        .filter(|h| !h.is_referenced_mask)
        .map(|h| bounds(h.bbox))
        .collect();
    shapes.extend(
        pdf.extract_paths(index)
            .unwrap_or_default()
            .iter()
            .map(|p| bounds(p.bbox)),
    );
    shapes.retain(|b| b.iter().all(|v| v.is_finite()));
    let chars = pdf.extract_chars(index).unwrap_or_default();
    let drawn_words = drawn_words(&chars);
    let drawn = Drawn::new(chars);
    let lines = pdf
        .extract_text_lines(index)
        .unwrap_or_default()
        .into_iter()
        .map(|line| Line {
            bounds: bounds(line.bbox),
            words: drawn
                .texts(&line.words)
                .into_iter()
                .zip(line.words.iter().map(|w| bounds(w.bbox)))
                .collect(),
            text: line.text,
        })
        .filter(|l| !l.words.is_empty() && l.bounds.iter().all(|v| v.is_finite()))
        .collect();
    Layout {
        page,
        lines,
        shapes,
        drawn: drawn_words,
    }
}

/// Words from the position of each character. In `extract_text_lines`, words of a run with an
/// accent can have wrong positions, so that sorting them mixes their letters.
fn drawn_words(chars: &[TextChar]) -> Vec<(String, Bounds)> {
    let chars =
        with_accents(chars.iter().filter(|c| {
            c.rotation_degrees == 0. && c.origin_y.is_finite() && c.bbox.x.is_finite()
        }));
    let mut chars: Vec<&TextChar> = chars.iter().collect();
    chars.sort_by(|a, b| b.origin_y.total_cmp(&a.origin_y));
    let mut out: Vec<(String, Bounds)> = Vec::new();
    for line in chars.chunk_by_mut(|a, b| a.origin_y - b.origin_y < 0.5) {
        line.sort_by(|a, b| a.bbox.x.total_cmp(&b.bbox.x));
        let mut last: Option<&TextChar> = None;
        for c in line {
            if c.char.is_whitespace() {
                last = None;
                continue;
            }
            let b = [
                c.bbox.x,
                c.bbox.y,
                c.bbox.x + c.bbox.width,
                c.bbox.y + c.bbox.height,
            ]
            .map(f64::from);
            // Some producers draw bold text twice.
            if last.is_some_and(|l| l.char == c.char && c.bbox.x - l.bbox.x < 0.1 * c.font_size) {
                continue;
            }
            let joins = last.is_some_and(|l| {
                c.bbox.x - (l.bbox.x + l.bbox.width) < 0.15 * c.font_size.max(l.font_size)
            });
            match out.last_mut() {
                Some((text, bounds)) if joins => {
                    text.push(c.char);
                    *bounds = union(*bounds, b);
                }
                _ => out.push((c.char.to_string(), b)),
            }
            last = Some(c);
        }
    }
    out
}

/// Older TeX fonts draw "ü" as "u" and a separate accent. Put the accent on the letter below it.
fn with_accents<'a>(chars: impl Iterator<Item = &'a TextChar>) -> Vec<TextChar> {
    let mark = |c: char| {
        Some(match c {
            '`' => '\u{300}',
            '´' => '\u{301}',
            'ˆ' => '\u{302}',
            '˜' => '\u{303}',
            '¯' => '\u{304}',
            '˘' => '\u{306}',
            '˙' => '\u{307}',
            '¨' => '\u{308}',
            '˚' => '\u{30a}',
            '˝' => '\u{30b}',
            'ˇ' => '\u{30c}',
            '¸' => '\u{327}',
            '˛' => '\u{328}',
            _ => return None,
        })
    };
    let middle = |c: &TextChar| c.bbox.x + c.bbox.width / 2.;
    let (accents, mut letters): (Vec<TextChar>, Vec<TextChar>) =
        chars.cloned().partition(|c| mark(c.char).is_some());
    for accent in accents {
        let away = |c: &TextChar| (middle(c) - middle(&accent)).abs();
        let composed = letters
            .iter_mut()
            .filter(|c| {
                away(c) < 0.25 * c.font_size
                    && (-0.1..0.5).contains(&((accent.origin_y - c.origin_y) / c.font_size))
            })
            .filter_map(|c| {
                let base = match c.char {
                    'ı' => 'i',
                    'ȷ' => 'j',
                    other => other,
                };
                Some((compose(base, mark(accent.char)?)?, c))
            })
            .min_by(|(_, a), (_, b)| away(a).total_cmp(&away(b)));
        match composed {
            Some((new, letter)) => letter.char = new,
            None => letters.push(accent),
        }
    }
    letters
}

/// Characters where the page draws them, by character and horizontal position. The words of a text
/// line cannot show a superscript, because the library puts a whole line on one baseline.
struct Drawn(HashMap<(char, i32), Vec<TextChar>>);

impl Drawn {
    fn new(chars: Vec<TextChar>) -> Self {
        let mut map: HashMap<_, Vec<_>> = HashMap::new();
        for c in chars {
            map.entry((c.char, center(&c))).or_default().push(c);
        }
        Self(map)
    }

    /// `c` is smaller than `base` and its true baseline is higher.
    fn is_raised(&self, c: &TextChar, base: &TextChar) -> bool {
        let near = || {
            (-1..=1)
                .filter_map(|dx| self.0.get(&(c.char, center(c) + dx)))
                .flatten()
        };
        let small_and_high = |d: &TextChar| {
            d.font_size < 0.85 * base.font_size
                && (0.15..0.8).contains(&((d.origin_y - base.origin_y) / base.font_size))
        };
        near()
            .find(|d| d.font_size == c.font_size && (d.origin_y - c.origin_y).abs() < 0.1)
            .map_or_else(|| near().any(small_and_high), small_and_high)
    }

    /// The text of each word, with raised numbers as superscripts: "10¹⁹", not "1019".
    fn texts(&self, words: &[Word]) -> Vec<String> {
        let mut base: Option<&TextChar> = None;
        let mut end = 0.;
        let mut chars = Vec::new();
        for (i, word) in words.iter().enumerate() {
            for c in &word.chars {
                let up = base.is_some_and(|b| {
                    (c.bbox.x - end).abs() < 0.5 * b.font_size && self.is_raised(c, b)
                });
                if !up {
                    base = Some(c);
                }
                end = c.bbox.x + c.bbox.width;
                chars.push((up, i, c.char));
            }
        }
        let mut out: Vec<String> = words.iter().map(|w| w.text.clone()).collect();
        let mut changed = vec![false; words.len()];
        for &(_, i, _) in chars.iter().filter(|c| c.0) {
            changed[i] = true;
            out[i].clear();
        }
        // One superscript can have several words, such as "-2", "/" and "3".
        for run in chars.chunk_by(|a, b| a.0 == b.0) {
            let number = run[0].0 && run.iter().any(|c| superscript(c.2).is_some());
            let small = number && run.iter().all(|c| superscript(c.2).is_some());
            if number && !small {
                out[run[0].1].push('^');
            }
            for &(_, i, c) in run {
                if changed[i] {
                    out[i].push(superscript(c).filter(|_| small).unwrap_or(c));
                }
            }
        }
        out
    }
}

fn center(c: &TextChar) -> i32 {
    (c.bbox.x + c.bbox.width / 2.).round() as i32
}

fn superscript(c: char) -> Option<char> {
    const DIGITS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    match c {
        '+' => Some('⁺'),
        '-' | '\u{2212}' => Some('⁻'),
        _ => c.to_digit(10).map(|d| DIGITS[d as usize]),
    }
}

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}
regex!(
    FIGURE,
    r"^\s*(?:Figure|FIGURE|Fig\.?|FIG\.?|그림)\s*(\d{1,3})(.*)"
);
regex!(
    TABLE,
    r"^\s*(?:T ?able|T ?ABLE)\s*([IVX]{1,5}|\d{1,2})\b(.*)"
);
regex!(LABEL_START, r"(?i)^(?:fig|table)");
regex!(LABEL_WORD, r"(?i)^(?:fig(?:ure)?\.?|table)$");
regex!(LABEL_NUMBER, r"^(?:\d+|[IVX]+)[.:]?$");
regex!(LABEL_COLON, r"^(?:\d+|[IVX]+):$");
regex!(
    LABEL_ALONE,
    r"(?i)^\s*(?:fig(?:ure)?\.?|t ?able)\s*(?:[IVX]+|\d+)\s*[.:|]?$"
);
regex!(PANEL, r"^\s*\([0-9a-zA-Z]{1,3}\)");
regex!(SEPARATOR, r"^\s*[.:|]");
regex!(HEADING, r"^\s*(?:\d+(?:\.\d+)*\.?|[IVX]+\.)\s+[A-Z][a-z]");

pub(super) fn union(a: Bounds, b: Bounds) -> Bounds {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
pub(super) fn union_all(items: impl IntoIterator<Item = Bounds>) -> Option<Bounds> {
    items.into_iter().reduce(union)
}
pub(super) fn width(b: &Bounds) -> f64 {
    b[2] - b[0]
}
pub(super) fn height(b: &Bounds) -> f64 {
    b[3] - b[1]
}
pub(super) fn overlap(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    (a1.min(b1) - a0.max(b0)).max(0.)
}
/// `outer` holds at least half of `inner`, also when `inner` is a line without an area.
fn covers(outer: &Bounds, inner: &Bounds) -> bool {
    overlap(outer[0], outer[2], inner[0], inner[2]) >= 0.5 * width(inner)
        && overlap(outer[1], outer[3], inner[1], inner[3]) >= 0.5 * height(inner)
}
fn contains(outer: &Bounds, inner: &Bounds) -> bool {
    outer[0] - 2. <= inner[0]
        && outer[1] - 2. <= inner[1]
        && outer[2] + 2. >= inner[2]
        && outer[3] + 2. >= inner[3]
}

/// "Fig. 3. Setup" and "Fig. 3 Setup" are captions. "Fig. 3 shows the setup" is body text.
fn starts_caption(rest: &str) -> bool {
    let rest = PANEL.replace(rest, "");
    rest.trim().chars().next().is_none_or(|c| !c.is_lowercase())
}
fn figure_label(text: &str) -> Option<(u32, &str)> {
    let found = FIGURE.captures(text)?;
    let rest = found.get(2)?.as_str();
    if rest.starts_with(|c: char| c.is_ascii_digit()) || !starts_caption(rest) {
        return None;
    }
    Some((found[1].parse().ok()?, rest))
}

struct Segment {
    text: String,
    bounds: Bounds,
    /// Median word height. An accent or a superscript makes `bounds` taller than the type size.
    size: f64,
    /// Starts where many other lines on the page start.
    column: bool,
}

/// The engine joins both columns of a page into one line. Split at column gaps.
fn segments(page: &Layout) -> Vec<Segment> {
    let sorted: Vec<Vec<&(String, Bounds)>> = page
        .lines
        .iter()
        .map(|line| {
            let mut words: Vec<_> = line.words.iter().collect();
            words.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
            words
        })
        .collect();
    let round = |x: f64| x.round_ties_even() as i64;
    let mut starts: HashMap<i64, usize> = HashMap::new();
    for words in &sorted {
        *starts.entry(round(words[0].1[0])).or_default() += 1;
        for pair in words.windows(2) {
            if pair[1].1[0] - pair[0].1[2] > 7. {
                *starts.entry(round(pair[1].1[0])).or_default() += 1;
            }
        }
    }
    let column = |x: f64| {
        (-1..=1)
            .map(|k| starts.get(&(round(x) + k)).copied().unwrap_or(0))
            .sum::<usize>()
            >= 5
    };
    let mut out = Vec::new();
    for (line, words) in page.lines.iter().zip(&sorted) {
        let mut from = 0;
        for i in 1..=words.len() {
            let split = i == words.len() || {
                let gap = words[i].1[0] - words[i - 1].1[2];
                // Justified text can set "Figure" and "13:" wide apart.
                let label = LABEL_WORD.is_match(&words[i - 1].0)
                    && LABEL_NUMBER.is_match(&words[i].0)
                    && gap < 1.6 * height(&line.bounds);
                !label && gap > (0.95 * height(&line.bounds)).max(7.)
                    || gap > 3. && column(words[i].1[0]) && LABEL_START.is_match(&words[i].0)
                    || LABEL_WORD.is_match(&words[i].0)
                        && words.get(i + 1).is_some_and(|next| {
                            gap >= 6. && LABEL_NUMBER.is_match(&next.0)
                                || gap > 4. && LABEL_COLON.is_match(&next.0)
                        })
            };
            if split {
                let run = &words[from..i];
                let mut sizes: Vec<f64> = run.iter().map(|w| height(&w.1)).collect();
                sizes.sort_by(f64::total_cmp);
                out.push(Segment {
                    text: run
                        .iter()
                        .map(|w| w.0.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                        .replace('\u{a0}', " "),
                    bounds: union_all(run.iter().map(|w| w.1)).unwrap(),
                    size: sizes[sizes.len() / 2],
                    column: column(run[0].1[0]),
                });
                from = i;
            }
        }
    }
    out
}

pub(super) struct Caption {
    /// None for a table caption.
    number: Option<u32>,
    /// The printed number of a table: "3" or "IV".
    pub table: Option<String>,
    first: Bounds,
    pub bounds: Bounds,
    pub lines: Vec<Bounds>,
    pub text: String,
    pub separated: bool,
}

pub(super) struct Analysis {
    pub page: Bounds,
    pub words: Vec<(String, Bounds)>,
    /// The same words with exact positions, but without superscript marks.
    pub drawn: Vec<(String, Bounds)>,
    segments: Vec<Segment>,
    shapes: Vec<Bounds>,
    /// Horizontal lines, also those near the page edge that cannot belong to a figure.
    pub rules: Vec<Bounds>,
    /// Vertical lines.
    pub bars: Vec<Bounds>,
    pub captions: Vec<Caption>,
    pub paragraphs: Vec<Bounds>,
}

/// Horizontal or vertical lines. A line can consist of one piece per table cell.
fn strokes(page: &Layout, vertical: bool) -> Vec<Bounds> {
    // Swap x and y, so that every line below is horizontal.
    let turn = |b: Bounds| {
        if vertical {
            [b[1], b[0], b[3], b[2]]
        } else {
            b
        }
    };
    let mut pieces: Vec<Bounds> = page
        .shapes
        .iter()
        .map(|b| turn(*b))
        .filter(|b| height(b) < 3. && width(b) > 3.)
        .collect();
    pieces.sort_by(|a, b| b[1].total_cmp(&a[1]));
    let mut out: Vec<Bounds> = Vec::new();
    for level in pieces.chunk_by(|a, b| a[1] - b[1] < 1.) {
        let mut level = level.to_vec();
        level.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut line = level[0];
        for piece in &level[1..] {
            if piece[0] - line[2] < 3. {
                line = union(line, *piece);
            } else {
                out.push(line);
                line = *piece;
            }
        }
        out.push(line);
    }
    out.retain(|b| width(b) > if vertical { 8. } else { 25. });
    // More lines than this are a drawing, and comparing them all takes too long.
    out.truncate(MAX_RULES);
    out.into_iter().map(turn).collect()
}

fn analyse(page: &Layout) -> Analysis {
    let frame = page.page;
    let (w, h) = (width(&frame), height(&frame));
    let mut segments = segments(page);
    let mut shapes: Vec<Bounds> = page
        .shapes
        .iter()
        .map(|b| {
            [
                b[0].max(frame[0]),
                b[1].max(frame[1]),
                b[2].min(frame[2]),
                b[3].min(frame[3]),
            ]
        })
        .filter(|b| {
            let margin = b[1] > frame[1] + 0.9 * h || b[1] < frame[1] + 0.08 * h;
            let rule = height(b) < 2. && width(b) > 0.25 * w && margin;
            width(b) >= 0. && height(b) >= 0. && width(b) * height(b) <= 0.8 * w * h && !rule
        })
        .collect();

    // Some publishers set the label and the caption text as two separate runs.
    for i in 0..segments.len() {
        if !LABEL_ALONE.is_match(&segments[i].text) {
            continue;
        }
        let label = segments[i].bounds;
        let next = (0..segments.len()).find(|&j| {
            let b = segments[j].bounds;
            let gap = b[0] - label[2];
            j != i && (b[1] - label[1]).abs() < 3. && gap > 0. && gap < 22.
        });
        if let Some(j) = next {
            let text = std::mem::take(&mut segments[j].text);
            segments[i].bounds = union(label, segments[j].bounds);
            segments[i].text.push(' ');
            segments[i].text.push_str(&text);
        }
    }
    segments.retain(|s| !s.text.is_empty());

    let rules = strokes(page, false);
    let mut captions = Vec::new();
    for s in &segments {
        let figure = figure_label(&s.text);
        let table = TABLE.captures(&s.text).filter(|m| starts_caption(&m[2]));
        if figure.is_none() && table.is_none() {
            continue;
        }
        let line = height(&s.bounds);
        let mut text = s.text.clone();
        // A justified line can have word gaps as wide as a column gap. Take the rest of the line.
        let rest_of_line = |row: &mut Bounds, text: &mut String, limit: f64| {
            while let Some(q) = segments.iter().find(|q| {
                let gap = q.bounds[0] - row[2];
                gap > 0.
                    && gap < 1.6 * line
                    && (q.bounds[1] - row[1]).abs() < 0.3 * line
                    && (q.size - s.size).abs() < 0.12 * s.size
                    && q.bounds[2] < limit
                    && !q.column
                    && figure_label(&q.text).is_none()
                    && !TABLE.is_match(&q.text)
            }) {
                *row = union(*row, q.bounds);
                text.push(' ');
                text.push_str(&q.text);
            }
        };
        let mut first = s.bounds;
        rest_of_line(&mut first, &mut text, frame[2]);
        let mut limit = first[2] + (0.15 * width(&first)).max(12.);
        if table.is_some() && LABEL_ALONE.is_match(&text) {
            // The title of the table stands centred below its number.
            limit = frame[2];
        }
        let mut bounds = first;
        let mut lines = vec![first];
        let mut indent = first[0];
        loop {
            let before = bounds;
            for q in &segments {
                let mut c = q.bounds;
                // The row below the first rule of a table is its heading, not the caption.
                let ruled = rules.iter().any(|r| {
                    r[1] < bounds[1] + 0.35 * line
                        && r[1] > c[1] + 0.5 * line
                        && overlap(r[0], r[2], c[0], c[2]) > 0.5 * width(&c)
                });
                let near = !ruled
                    && c[3] <= bounds[1] + 0.35 * line
                    && bounds[1] - c[3] < 0.6 * line
                    && (q.size - s.size).abs() < 0.12 * s.size
                    && c[1] < bounds[1] - 0.3 * line;
                if !near {
                    continue;
                }
                let mut row = q.text.clone();
                rest_of_line(&mut c, &mut row, limit);
                let aligned = (c[0] - first[0]).abs() < 4.
                    || (c[0] - indent).abs() < 4.
                    || ((c[0] + c[2]) - (first[0] + first[2])).abs() < 8.
                    // A hanging indent: the text lines up after the label.
                    || c[0] > first[0] && (c[2] - first[2]).abs() < 4.;
                if aligned && c[2] < limit {
                    indent = c[0];
                    bounds = union(bounds, c);
                    lines.push(c);
                    text.push(' ');
                    text.push_str(&row);
                }
            }
            if bounds == before {
                break;
            }
        }
        captions.push(Caption {
            number: figure.map(|f| f.0),
            separated: figure
                .map(|f| f.1)
                .or(table.as_ref().map(|m| m.get(2).unwrap().as_str()))
                .is_some_and(|rest| SEPARATOR.is_match(rest)),
            table: table.map(|m| m[1].to_owned()),
            first,
            bounds,
            lines,
            text: text.chars().take(MAX_CAPTION_CHARS).collect(),
        });
    }

    let mut heights: Vec<f64> = segments
        .iter()
        .filter(|s| s.text.chars().count() > 30)
        .map(|s| height(&s.bounds))
        .collect();
    heights.sort_by(f64::total_cmp);
    let body = heights.get(heights.len() / 2).copied().unwrap_or(9.);

    // A paragraph line is a long line with a neighbour that starts at the same x.
    let long: Vec<Bounds> = segments
        .iter()
        .filter(|s| {
            width(&s.bounds) > 0.3 * w
                && s.text.chars().count() > 28
                && height(&s.bounds) > 0.75 * body
        })
        .map(|s| s.bounds)
        .collect();
    let mut paragraphs: Vec<Bounds> = long
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            long.iter().enumerate().any(|(j, q)| {
                *i != j
                    && (q[0] - a[0]).abs() < 14.
                    && ((q[3] + q[1]) - (a[3] + a[1])).abs() / 2. < 2.2 * height(a)
            })
        })
        .map(|(_, a)| *a)
        .collect();
    // A frame filled with paragraphs is a text box, not a figure.
    shapes.retain(|g| {
        let held: Vec<f64> = paragraphs
            .iter()
            .filter(|p| contains(g, p))
            .map(width)
            .collect();
        held.len() < 4 || held.iter().sum::<f64>() / held.len() as f64 <= 0.6 * width(g)
    });
    paragraphs.retain(|p| {
        !shapes
            .iter()
            .any(|g| contains(g, p) && width(g) * height(g) > 4. * width(p) * height(p))
    });
    // The text below one panel, "(a) ...", is a part of the figure when its type is smaller.
    for panel in &segments {
        if !PANEL.is_match(&panel.text) || panel.size > 0.92 * body {
            continue;
        }
        let mut last = panel.bounds;
        while let Some(i) = paragraphs.iter().position(|p| {
            (p[0] - last[0]).abs() < 4. && p[3] <= last[3] + 1. && last[1] - p[3] < 0.6 * panel.size
        }) {
            last = paragraphs.swap_remove(i);
        }
    }
    for _ in 0..3 {
        for s in &segments {
            let b = s.bounds;
            if paragraphs.contains(&b) || captions.iter().any(|c| b == c.bounds || b == c.first) {
                continue;
            }
            let line = height(&b);
            let last_line = paragraphs.iter().any(|p| {
                let gap = p[1] - b[3];
                (b[0] - p[0]).abs() < 3.
                    && gap > -2.
                    && gap < 0.8 * height(p)
                    && (line - height(p)).abs() < 0.12 * line
            });
            let heading = HEADING.is_match(&s.text)
                && line > 1.05 * body
                && paragraphs.iter().any(|p| (b[0] - p[0]).abs() < 16.);
            if last_line || heading {
                paragraphs.push(b);
            }
        }
    }
    Analysis {
        page: frame,
        words: page.lines.iter().flat_map(|l| l.words.clone()).collect(),
        drawn: page.drawn.clone(),
        segments,
        shapes,
        rules,
        bars: strokes(page, true),
        captions,
        paragraphs,
    }
}

/// The space between a caption and the next text block, and the shapes inside it.
struct Band {
    left: f64,
    right: f64,
    bottom: f64,
    top: f64,
    shapes: Vec<Bounds>,
}
impl Band {
    fn drawing(&self) -> Option<Bounds> {
        union_all(self.shapes.iter().copied()).filter(|b| width(b) >= 25. && height(b) >= 18.)
    }
}

impl Analysis {
    fn band(&self, caption: usize, above: bool, left: f64, right: f64) -> Band {
        let own = &self.captions[caption];
        let blocks =
            |p: &Bounds| overlap(p[0], p[2], left, right) > 0.12 * (right - left).min(width(p));
        let bars = self
            .paragraphs
            .iter()
            .chain(
                self.captions
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != caption)
                    .flat_map(|(_, c)| &c.lines),
            )
            .filter(|p| blocks(p));
        let (bottom, top) = if above {
            let bottom = own.first[3] - 1.;
            let limit = self.page[1] + 0.965 * height(&self.page);
            (
                bottom,
                bars.filter(|p| p[1] >= bottom - 2.)
                    .fold(limit, |top, p| top.min(p[1])),
            )
        } else {
            let top = own.bounds[1] + 1.;
            let limit = self.page[1] + 0.03 * height(&self.page);
            (
                bars.filter(|p| p[3] <= top + 2.)
                    .fold(limit, |bottom, p| bottom.max(p[3])),
                top,
            )
        };
        let shapes = self
            .shapes
            .iter()
            .filter(|b| {
                let center = (b[0] + b[2]) / 2.;
                b[1] >= bottom - 3.
                    && b[3] <= top + 4.
                    && center >= left - 2.
                    && center <= right + 2.
            })
            .copied()
            .collect();
        Band {
            left,
            right,
            bottom,
            top,
            shapes,
        }
    }

    fn region(&self, caption: usize, above: bool) -> Option<Bounds> {
        let page = self.page;
        let w = width(&page);
        let own = self.captions[caption].bounds;
        let middle = page[0] + w / 2.;
        let spans = own[0] < middle - 0.06 * w && own[2] > middle + 0.06 * w;
        let mut band = if spans {
            self.band(caption, above, page[0], page[2])
        } else {
            let (left, right) = if (own[0] + own[2]) / 2. < middle {
                (page[0], middle + 4.)
            } else {
                (middle - 4., page[2])
            };
            // A short caption can sit under a figure that covers both columns. An image box includes
            // the part hidden by a clip path, so a column figure can cross the middle by a little.
            let full = self.band(caption, above, page[0], page[2]);
            let crosses = full
                .shapes
                .iter()
                .any(|b| b[0] < middle - 0.07 * w && b[2] > middle + 0.07 * w && height(b) > 10.);
            if crosses && full.top - full.bottom > 40. {
                full
            } else {
                self.band(caption, above, left, right)
            }
        };
        // Cut at the column edge, unless the caption itself runs past it.
        let mut sides = (band.left.min(own[0] - 3.), band.right.max(own[2] + 3.));
        if band.drawing().is_none() {
            band = self.band(caption, above, own[0] - 12., own[2] + 12.);
            sides = (page[0], page[2]);
        }
        if above && band.drawing().is_none() {
            // The part of an image that a clip path hides can reach over the caption.
            band.shapes = self
                .shapes
                .iter()
                .filter(|b| {
                    let center = (b[0] + b[2]) / 2.;
                    b[1] < band.bottom - 3.
                        && b[3] <= band.top + 4.
                        && center >= band.left
                        && center <= band.right
                })
                .map(|b| [b[0], band.bottom, b[2], b[3]])
                .collect();
        }
        let found = band.drawing()?;
        let found = self.with_labels(found, [band.left, band.bottom, band.right, band.top]);
        let (bottom, top) = if above {
            (band.bottom, band.top)
        } else {
            (page[1], page[3])
        };
        Some([
            // The box of a vertical axis label starts at its baseline, right of the glyphs.
            (found[0] - 10.).max(sides.0),
            (found[1] - 3.).max(bottom),
            (found[2] + 3.).min(sides.1),
            (found[3] + 3.).min(page[3]).min(top),
        ])
    }

    /// A short caption can stand under one panel of its figure. Add the drawings beside that panel,
    /// unless they belong to another caption or text stands between them.
    fn widen(&self, caption: usize, regions: &[Option<Bounds>]) -> Option<Bounds> {
        let region = regions[caption]?;
        let own = &self.captions[caption];
        let below = region[1] > own.first[1];
        let others = || {
            let others = regions.iter().enumerate().filter(|(i, _)| *i != caption);
            others.filter_map(|(_, r)| r.as_ref())
        };
        let mut found = region;
        loop {
            let beside: Vec<Bounds> = self
                .shapes
                .iter()
                .map(|b| {
                    // The part of an image that a clip path hides can reach over the caption.
                    let hidden = below && overlap(own.first[0], own.first[2], b[0], b[2]) > 0.;
                    let bottom = if hidden { b[1].max(region[1]) } else { b[1] };
                    [b[0], bottom, b[2], b[3]]
                })
                .filter(|b| {
                    b[1] < found[3].min(b[3])
                        // A panel can also stand beside the caption. A line there is a part of a formula.
                        && (b[3] > found[1] || b[3] > own.bounds[1] && height(b) >= 18.)
                        && overlap(region[0], region[2], b[0], b[2]) < 0.5 * width(b)
                        && !covers(&found, b)
                        && !covers(&own.bounds, b)
                        && !others().any(|o| covers(o, b))
                })
                .collect();
            // A frame around the figure has lines on both sides, but no drawing.
            let (left, right): (Vec<_>, Vec<_>) =
                beside.into_iter().partition(|b| b[0] < region[0]);
            let before = found;
            for side in [left, right] {
                let side = union_all(side).filter(|b| width(b) >= 25. && height(b) >= 18.);
                found = side.map_or(found, |b| union(found, b));
            }
            if found == before {
                break;
            }
        }
        if found == region {
            return Some(region);
        }
        let floor = if below {
            found[1].min(own.first[3])
        } else {
            self.page[1]
        };
        found = self.with_labels(found, [self.page[0], floor, self.page[2], self.page[3]]);
        let captions = self.captions.iter().enumerate();
        let crossed = captions
            .filter(|(i, _)| *i != caption)
            .flat_map(|(_, c)| &c.lines)
            .chain(self.paragraphs.iter().filter(|p| !covers(&own.bounds, p)))
            .map(|b| (b, 2.))
            // The region of another figure can include a label of this one.
            .chain(others().map(|b| (b, 0.25 * height(b))))
            .any(|(b, limit)| {
                overlap(found[0], found[2], b[0], b[2]) > 2.
                    && overlap(found[1], found[3], b[1], b[3]) > limit
            });
        Some(if crossed { region } else { found })
    }

    /// Axis labels and legends are text that touches the drawing.
    fn with_labels(&self, mut found: Bounds, within: Bounds) -> Bounds {
        for round in 0..12 {
            let touching = self.segments.iter().map(|s| s.bounds).filter(|b| {
                // The text below a panel can have many lines. Above the drawing stands the title.
                (round < 3 || b[1] < found[1])
                    && b[1] >= within[1] - 1.
                    && b[3] <= within[3] + 2.
                    && b[0] >= within[0] - 2.
                    && b[2] <= within[2] + 2.
                    && b[0] < found[2] + 14.
                    && b[2] > found[0] - 14.
                    && b[1] < found[3] + 14.
                    && b[3] > found[1] - 16.
                    && !self.paragraphs.contains(b)
            });
            found = union_all(touching).map_or(found, |t| union(found, t));
        }
        found
    }

    /// The drawing of every caption on the page.
    fn regions(&self) -> Vec<Option<Bounds>> {
        let count = self.captions.len();
        let above: Vec<_> = (0..count).map(|i| self.region(i, true)).collect();
        // A drawing below this caption can belong to the next caption.
        let taken = |b: &Bounds| {
            let mut above = above.iter().flatten();
            above.any(|a| covers(a, b) || covers(b, a))
        };
        let first: Vec<_> = (0..count)
            .map(|i| above[i].or_else(|| self.region(i, false).filter(|b| !taken(b))))
            .collect();
        let mut out: Vec<_> = (0..count).map(|i| self.widen(i, &first)).collect();
        for i in 0..count {
            let Some(wide) = out[i].filter(|b| Some(*b) != first[i]) else {
                continue;
            };
            for (j, other) in out.iter_mut().enumerate() {
                // Give back the strip that the other figure took from this one.
                if let Some(b) = other
                    && j != i
                    && overlap(b[0], b[2], wide[0], wide[2]) > 2.
                    && b[1] < wide[1]
                {
                    b[3] = b[3].min(wide[1]);
                }
            }
        }
        out
    }
}

/// Drop page furniture: the same mark at the same margin position on three or more pages. Tables
/// at the top of a few pages can share their rules and headings, so a mark must repeat on a third
/// of the pages.
fn drop_running_marks(pages: &mut [Layout]) {
    if pages.len() <= 5 {
        return;
    }
    let key = |b: &Bounds| b.map(|v| (v / 2.).round_ties_even() as i64);
    let mut seen: HashMap<(String, [i64; 4]), usize> = HashMap::new();
    for page in pages.iter() {
        let on_page: HashSet<_> = page
            .shapes
            .iter()
            .map(|b| (String::new(), key(b)))
            .chain(page.lines.iter().map(|l| (l.text.clone(), key(&l.bounds))))
            .collect();
        for mark in on_page {
            *seen.entry(mark).or_default() += 1;
        }
    }
    let first = pages[0].page;
    let (w, h) = (width(&first), height(&first));
    let margin = |b: &Bounds| {
        b[1] > first[1] + 0.86 * h
            || b[3] < first[1] + 0.09 * h
            || b[0] > first[0] + 0.93 * w
            || b[2] < first[0] + 0.07 * w
    };
    let often = (pages.len() / 3).max(3);
    for page in pages {
        page.shapes
            .retain(|b| !margin(b) || seen[&(String::new(), key(b))] < often);
        page.lines
            .retain(|l| !margin(&l.bounds) || seen[&(l.text.clone(), key(&l.bounds))] < often);
    }
}

pub(super) fn analyse_pages(mut pages: Vec<Layout>) -> Vec<Analysis> {
    drop_running_marks(&mut pages);
    pages.iter().map(analyse).collect()
}

/// Every caption number in the paper, once, in numeric order.
pub(super) fn locate(pages: &[Analysis]) -> Vec<Figure> {
    let mut best: std::collections::BTreeMap<u32, ((bool, bool, f64), Figure)> = Default::default();
    for (page_index, analysis) in pages.iter().enumerate() {
        let regions = analysis.regions();
        for (i, caption) in analysis.captions.iter().enumerate() {
            let Some(number) = caption.number else {
                continue;
            };
            let region = regions[i];
            let score = (
                region.is_some(),
                caption.separated,
                region.map_or(0., |b| width(&b) * height(&b)),
            );
            if best.get(&number).is_none_or(|(old, _)| score > *old) {
                best.insert(
                    number,
                    (
                        score,
                        Figure {
                            number,
                            page_index,
                            caption: caption.text.clone(),
                            region,
                        },
                    ),
                );
            }
        }
    }
    best.into_values()
        .map(|(_, figure)| figure)
        .take(MAX_FIGURES)
        .collect()
}

/// A page index and the part to draw. None draws the whole page.
pub(super) type View = (usize, Option<Bounds>);

/// Render every view, in order. None marks a view that could not be rendered.
pub(super) fn render(
    source: Vec<u8>,
    views: &[View],
    started: Instant,
) -> Vec<Option<(Vec<u8>, Bounds)>> {
    // The renderer reads untrusted input. A panic must not discard the extracted text.
    let Ok(Ok(pdf)) = catch_unwind(AssertUnwindSafe(|| Pdf::new(source))) else {
        return vec![None; views.len()];
    };
    let cache = RenderCache::new();
    let mut remaining = MAX_TOTAL_BYTES;
    let mut out = Vec::with_capacity(views.len());
    for (done, (page_index, region)) in views.iter().enumerate() {
        // An equal share of what is left, so that no image is dropped for size.
        let limit = MAX_IMAGE_BYTES.min(remaining / (views.len() - done));
        let png = (started.elapsed() < LAST_RENDER_START)
            .then(|| {
                catch_unwind(AssertUnwindSafe(|| {
                    render_png(pdf.pages().get(*page_index)?, &cache, *region, limit)
                }))
                .ok()
                .flatten()
            })
            .flatten();
        remaining -= png.as_ref().map_or(0, |(png, _)| png.len());
        out.push(png);
    }
    out
}

fn render_png<'a>(
    page: &'a Page<'a>,
    cache: &RenderCache<'a>,
    region: Option<Bounds>,
    limit: usize,
) -> Option<(Vec<u8>, Bounds)> {
    let crop = page.intersected_crop_box();
    let bounds = region.unwrap_or([crop.x0, crop.y0, crop.x1, crop.y1]);
    let to_page = page.initial_transform(true).to_kurbo();
    let area = to_page.transform_rect_bbox(Rect::new(bounds[0], bounds[1], bounds[2], bounds[3]));
    let mut scale = (DPI / 72.).min((MAX_PIXELS / area.area()).sqrt());
    // Each step quarters the pixels, so five steps reach any limit a figure can have.
    for _ in 0..5 {
        let (w, h) = (
            (area.width() * scale).ceil(),
            (area.height() * scale).ceil(),
        );
        if !(1. ..=f64::from(u16::MAX)).contains(&w) || !(1. ..=f64::from(u16::MAX)).contains(&h) {
            return None;
        }
        let mut context = RenderContext::new(w as u16, h as u16);
        render_into(
            page,
            cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &mut context,
            Affine::scale(scale) * Affine::translate((-area.x0, -area.y0)) * to_page,
        );
        context.flush();
        let mut pixmap = Pixmap::new(w as u16, h as u16);
        context.render_with(
            &mut pixmap,
            &mut Resources::default(),
            RasterizerSettings {
                target_init: TargetInit::Clear(WHITE),
                ..Default::default()
            },
        );
        let png = encode(w as u32, h as u32, pixmap.data_as_u8_slice())?;
        if png.len() <= limit {
            return Some((png, bounds));
        }
        scale /= 2.;
    }
    None
}

fn encode(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    // The background is opaque white, so alpha carries nothing.
    let rgb: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(&rgb).ok()?;
    Some(out)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::pdf::{
        PdfInput,
        enrichment::{Image, NativeDocument},
        native,
    };
    use sha2::{Digest, Sha256};
    use tokio_util::sync::CancellationToken;

    fn images(pages: &[String]) -> Vec<Image> {
        document(pages).images
    }

    /// One page per content stream, 612 x 792 pt. F1 is Helvetica. In F2, "X" is a check mark.
    pub(in crate::pdf) fn document(pages: &[String]) -> NativeDocument {
        let kids: Vec<_> = (0..pages.len())
            .map(|i| format!("{} 0 R", 5 + 2 * i))
            .collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!(
                "<< /Type /Pages /Count {} /Kids [{}] /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>",
                pages.len(),
                kids.join(" ")
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Marks /Encoding << /Differences [88 /check] >> >>"
                .to_owned(),
        ];
        for (i, content) in pages.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>",
                6 + 2 * i
            ));
            objects.push(format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ));
        }
        let mut bytes = b"%PDF-1.7\n".to_vec();
        let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (i, object) in objects.iter().enumerate() {
            xref.push_str(&format!("{:010} 00000 n \n", bytes.len()));
            bytes.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).into_bytes());
        }
        let end = bytes.len();
        bytes.extend(
            format!(
                "{xref}trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{end}\n%%EOF\n",
                objects.len() + 1
            )
            .into_bytes(),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.pdf");
        std::fs::write(&path, &bytes).unwrap();
        let input = PdfInput {
            path,
            source_sha256: Sha256::digest(&bytes).into(),
        };
        native::extract(&input, &native::native_options(), &CancellationToken::new()).unwrap()
    }

    pub(in crate::pdf) fn text(x: u32, y: u32, value: &str) -> String {
        format!("BT /F1 10 Tf {x} {y} Td ({value}) Tj ET\n")
    }

    fn pixels(image: &Image) -> (usize, usize, Vec<u8>) {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let bytes = STANDARD.decode(&image.encoded).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut out = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut out).unwrap();
        (info.width as usize, info.height as usize, out)
    }

    #[test]
    fn vector_figures_follow_caption_numbers_and_ignore_mentions() {
        // Red above blue: a flipped render would swap them. No embedded image exists.
        let first = format!(
            "1 0 0 rg 100 600 200 50 re f 0 0 1 rg 100 550 200 50 re f 0 g\n{}{}{}",
            text(100, 530, "Fig. 1. Two bars drawn as vector paths"),
            text(
                100,
                300,
                "Fig. 2 shows the second result, which appears on the next page."
            ),
            text(
                100,
                288,
                "The text continues here and is long enough to be a paragraph line."
            ),
        );
        let second = format!(
            "0 1 0 rg 100 600 200 100 re f 0 g\n{}",
            text(100, 580, "Fig. 2. One bar")
        );
        let found = images(&[first, second]);
        assert_eq!(
            found.iter().map(|i| (i.number, i.page)).collect::<Vec<_>>(),
            [(Some(1), 1), (Some(2), 2)]
        );
        assert_eq!(
            found[0].caption.as_deref(),
            Some("Fig. 1. Two bars drawn as vector paths")
        );
        assert!(found.iter().all(|i| !i.whole_page));
        let (w, h, rgb) = pixels(&found[0]);
        let at = |x: usize, y: usize| &rgb[(y * w + x) * 3..][..3];
        assert_eq!(at(w / 2, h / 4), [255, 0, 0]);
        assert_eq!(at(w / 2, 3 * h / 4), [0, 0, 255]);
    }

    #[test]
    fn caption_does_not_take_the_drawing_of_the_next_caption() {
        let page = format!(
            "{}1 0 0 rg 100 550 200 50 re f 0 g\n{}",
            text(100, 620, "Fig. 1. This drawing could not be located"),
            text(100, 530, "Fig. 2. One bar"),
        );
        let found = images(&[page]);
        assert_eq!(
            found.iter().map(|i| i.whole_page).collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn panels_beside_a_short_caption_belong_to_it_unless_they_have_their_own() {
        let bars = "1 0 0 rg 80 550 180 100 re f 0 0 1 rg 340 550 180 100 re f 0 g\n";
        // Centred, and at the left margin of a page with one column.
        for x in [290, 80] {
            let one = images(&[format!("{bars}{}", text(x, 530, "Figure 1"))]);
            assert!(one[0].bbox[0] < 82. && one[0].bbox[2] > 518., "{x}");
        }
        let two = images(&[format!(
            "{bars}{}{}",
            text(80, 530, "Figure 1. Left"),
            text(340, 530, "Figure 2. Right")
        )]);
        assert!(two[0].bbox[2] < 300. && two[1].bbox[0] > 300.);
        // Body text beside the left bar: the right bar is not a part of Figure 1.
        let body: String = (0..4)
            .map(|i| {
                text(
                    300,
                    640 - 20 * i,
                    "Body text that runs along the whole right column",
                )
            })
            .collect();
        let alone = images(&[format!("{bars}{body}{}", text(80, 530, "Figure 1"))]);
        assert!(alone[0].bbox[2] < 300.);
    }

    #[test]
    fn caption_beside_its_figure_does_not_lose_panels_to_the_next_figure() {
        // Two bars at the left. The caption stands at the right, below the third bar.
        let page = format!(
            "1 0 0 rg 80 600 180 100 re f 80 450 180 100 re f 340 560 180 100 re f\n\
             0 0 1 rg 80 250 440 100 re f 0 g\n\
             BT /F1 10 Tf 340 540 Td (Figure) Tj 42 0 Td (13: Counts) Tj ET\n{}",
            text(
                80,
                230,
                "Figure 14: One wide bar below the three bars of the last figure"
            ),
        );
        let found = images(&[page]);
        assert_eq!(
            found.iter().map(|i| i.number).collect::<Vec<_>>(),
            [Some(13), Some(14)]
        );
        assert!(found[0].bbox[0] < 82. && found[0].bbox[1] < 452.);
        assert!(found[1].bbox[3] <= found[0].bbox[1]);
    }

    #[test]
    fn small_text_below_a_panel_is_not_body_text() {
        let small =
            |x: u32, y: u32, value: &str| format!("BT /F1 7 Tf {x} {y} Td ({value}) Tj ET\n");
        let page = format!(
            "1 0 0 rg 80 550 440 100 re f 0 g\n{}{}{}{}{}{}",
            small(
                80,
                535,
                "(a) The first line of the text below this panel, which is as wide as a line of body text."
            ),
            small(
                80,
                527,
                "The second line of the text below this panel, which is also as wide as a line of body text."
            ),
            text(80, 505, "Figure 7. A wide panel with its own text"),
            text(
                80,
                400,
                "Body text in a larger type, which is long enough to be a paragraph line."
            ),
            text(
                80,
                388,
                "Body text in a larger type, which is long enough to be a paragraph line."
            ),
            text(
                80,
                376,
                "Body text in a larger type, which is long enough to be a paragraph line."
            ),
        );
        let found = images(&[page]);
        assert!(!found[0].whole_page);
        assert!(found[0].bbox[3] > 645.);
    }

    #[test]
    fn caption_continues_after_a_line_with_a_tall_word() {
        // The larger word stands for an accent, which makes the first line taller.
        let page = format!(
            "BT /F1 10 Tf 100 530 Td (Fig. 1. The estimate ) Tj /F1 13 Tf (x ) Tj /F1 10 Tf (over time) Tj ET\n{}",
            text(100, 519, "and its quality."),
        );
        assert_eq!(
            images(&[page])[0].caption.as_deref(),
            Some("Fig. 1. The estimate x over time and its quality.")
        );
    }

    #[test]
    fn caption_without_a_drawing_keeps_its_place_as_the_whole_page() {
        let found = images(&[text(100, 400, "Figure 7: The drawing could not be located")]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].number, Some(7));
        assert!(found[0].whole_page);
        assert_eq!(found[0].bbox, [0., 0., 612., 792.]);
    }

    #[test]
    fn body_text_after_many_path_operators_is_not_lost() {
        // Over 256 KB of paths, then text under its own transform.
        let page = format!(
            "{}/P << /MCID 0 >> BDC q 1 0 0 1 400 500 cm {} Q EMC",
            "0 0 m 1 1 l S\n".repeat(25_000),
            text(0, 0, "Fig. 3. Kept"),
        );
        assert_eq!(images(&[page])[0].caption.as_deref(), Some("Fig. 3. Kept"));
    }

    #[test]
    fn labels_are_separated_from_mentions() {
        for (line, number) in [
            ("Fig. 3. Setup", Some(3)),
            ("FIG. 12 Measured spectrum", Some(12)),
            ("Figure 4 | Results", Some(4)),
            ("Figure 5(a) Input", Some(5)),
            ("그림 2 실험 장치", Some(2)),
            ("Fig. 3 shows the setup", None),
            ("Fig. 3(b) shows the setup", None),
            ("Figure 20231 Data", None),
            ("The Fig. 3 setup", None),
        ] {
            assert_eq!(figure_label(line).map(|f| f.0), number, "{line}");
        }
    }
}
