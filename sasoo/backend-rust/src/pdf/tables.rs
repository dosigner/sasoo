//! One table per "Table N" caption: find the ruled or aligned block next to the caption, then
//! split its words into rows and columns.
use super::figures::{Analysis, Bounds, height, overlap, union, union_all, width};
use std::collections::BTreeMap;

const MAX_TABLES: usize = 200;
/// Largest distance from a caption to the first rule or row of its table, in points.
const REACH: f64 = 45.;
/// A page with more words than this is not laid out as tables. It would take too long to read.
const MAX_WORDS: usize = 20_000;
const MAX_CELLS: usize = 20_000;

#[derive(Debug)]
pub(super) struct Table {
    pub label: String,
    pub page_index: usize,
    pub caption: String,
    /// None when no table was found next to the caption.
    pub region: Option<Bounds>,
    pub rows: Vec<Vec<String>>,
}

/// Every table label in the paper, once, in reading order.
pub(super) fn locate(pages: &[Analysis]) -> Vec<Table> {
    let mut best: BTreeMap<String, ((bool, bool), Table)> = BTreeMap::new();
    for (page_index, page) in pages.iter().enumerate() {
        for (i, region) in regions(page).into_iter().enumerate() {
            let caption = &page.captions[i];
            let Some(label) = &caption.table else {
                continue;
            };
            let score = (caption.separated, region.is_some());
            if best.get(label).is_none_or(|(old, _)| score > *old) {
                best.insert(
                    label.clone(),
                    (
                        score,
                        Table {
                            label: label.clone(),
                            page_index,
                            // A small-capital font can separate the first letter.
                            caption: caption
                                .text
                                .replacen("T able", "Table", 1)
                                .replacen("T ABLE", "TABLE", 1),
                            region,
                            rows: region.map(|b| grid(page, b)).unwrap_or_default(),
                        },
                    ),
                );
            }
        }
    }
    let mut tables: Vec<_> = best.into_values().map(|(_, table)| table).collect();
    tables.sort_by_key(|t| (t.page_index, number(&t.label)));
    tables.truncate(MAX_TABLES);
    tables
}

/// "4" and "IV" are both 4.
fn number(label: &str) -> u32 {
    label.parse().unwrap_or_else(|_| {
        let value = |c| match c {
            'X' => 10,
            'V' => 5,
            _ => 1,
        };
        // From the right: a digit before a larger one counts as negative.
        let (sum, _) = label
            .chars()
            .rev()
            .map(value)
            .fold((0, 0), |(sum, last), d| {
                (if d < last { sum - d } else { sum + d }, d)
            });
        sum
    })
}

/// One region per caption, in the order of `page.captions`. Two captions never share a table:
/// the nearest caption keeps it.
fn regions(page: &Analysis) -> Vec<Option<Bounds>> {
    let mut found: Vec<(f64, usize, Bounds)> = Vec::new();
    for i in 0..page.captions.len() {
        if page.captions[i].table.is_some() {
            for above in [false, true] {
                found.extend(ruled(page, i, above).map(|(d, b)| (d, i, b)));
            }
        }
    }
    let mut out = vec![None; page.captions.len()];
    let assign = |mut found: Vec<(f64, usize, Bounds)>, out: &mut Vec<Option<Bounds>>| {
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, i, b) in found {
            let taken = out.iter().flatten().any(|a: &Bounds| {
                overlap(a[0], a[2], b[0], b[2]) * overlap(a[1], a[3], b[1], b[3])
                    > 0.3 * width(&b) * height(&b)
            });
            if out[i].is_none() && !taken {
                out[i] = Some(b);
            }
        }
    };
    assign(found, &mut out);
    let mut found = Vec::new();
    for (i, done) in out.iter().enumerate() {
        if page.captions[i].table.is_some() && done.is_none() {
            for above in [false, true] {
                found.extend(aligned(page, i, above).map(|(d, b)| (d, i, b)));
            }
            found.extend(beside(page, i).map(|(d, b)| (d, i, b)));
        }
    }
    assign(found, &mut out);
    out
}

/// Distance from the caption, measured away from it. Negative means behind the caption.
fn distance(own: &Bounds, b: &Bounds, above: bool) -> f64 {
    if above { b[1] - own[3] } else { own[1] - b[3] }
}

/// How far a table of this caption can reach: up to the next caption or the page edge.
fn reach(page: &Analysis, caption: usize, above: bool) -> f64 {
    let own = &page.captions[caption].bounds;
    page.captions
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != caption)
        .flat_map(|(_, c)| &c.lines)
        .filter(|b| overlap(b[0], b[2], own[0], own[2]) > 0.3 * width(b).min(width(own)))
        .map(|b| distance(own, b, above))
        .filter(|d| *d > -2.)
        .fold(f64::INFINITY, f64::min)
}

/// A table between two rules of the same width.
fn ruled(page: &Analysis, caption: usize, above: bool) -> Option<(f64, Bounds)> {
    let own = page.captions[caption].bounds;
    let limit = reach(page, caption, above);
    let mut rules: Vec<(f64, Bounds)> = page
        .rules
        .iter()
        .filter(|r| overlap(r[0], r[2], own[0], own[2]) > 0.4 * width(r).min(width(&own)))
        .map(|r| (distance(&own, r, above), *r))
        .filter(|(d, _)| *d > -2. && *d < limit)
        .collect();
    rules.sort_by(|a, b| a.0.total_cmp(&b.0));
    let &(near, first) = rules.first()?;
    if near > REACH
        || page.paragraphs.iter().any(|p| {
            overlap(p[0], p[2], own[0], own[2]) > 0.3 * width(p)
                && distance(&own, p, above) > -2.
                && distance(&own, p, above) + height(p) < near
        })
    {
        return None;
    }
    let mut region = frame(rules.iter().map(|(_, r)| r), &first)?;
    // A table can consist of stacked parts of different widths.
    for (_, next) in &rules {
        let gap = if above {
            next[1] - region[3]
        } else {
            region[1] - next[3]
        };
        let text = page.paragraphs.iter().any(|p| {
            overlap(p[0], p[2], region[0], region[2]) > 1.
                && overlap(p[1], p[3], next[1].min(region[3]), next[3].max(region[1])) > 1.
        });
        let (low, high) = if above {
            (region[3], next[1])
        } else {
            (next[3], region[1])
        };
        // Far parts belong together when only rows of cells stand between them.
        let rows_between = || {
            let words: Vec<Word> = page
                .words
                .iter()
                .filter(|(_, b)| b[1] > low - 2. && b[3] < high + 2.)
                .filter(|(_, b)| b[0] > region[0] - 10. && b[2] < region[2] + 10.)
                .cloned()
                .collect();
            let size = size(&words).unwrap_or(1.);
            lines(&words)
                .iter()
                .all(|row| runs(row, size, &[]).len() > 2)
        };
        if gap > 0.
            && !text
            && overlap(next[0], next[2], region[0], region[2]) > 0.8 * width(&region)
            && (gap < 25. || rows_between())
            && let Some(part) = frame(rules.iter().map(|(_, r)| r), next)
        {
            region = union(region, part);
        }
    }
    Some((near, edge_rows(page, region)))
}

/// The block between the outermost rules that are as wide as `first`.
fn frame<'a>(rules: impl Iterator<Item = &'a Bounds>, first: &Bounds) -> Option<Bounds> {
    let same = rules.filter(|r| (r[0] - first[0]).abs() < 6. && (r[2] - first[2]).abs() < 6.);
    union_all(same.copied()).filter(|b| height(b) > 12.)
}

/// Some tables have no rule after the last row. Add a row of cells that touches the frame.
fn edge_rows(page: &Analysis, mut region: Bounds) -> Bounds {
    let around: Vec<Word> = page
        .words
        .iter()
        .filter(|(_, b)| {
            b[0] > region[0] - 3.
                && b[2] < region[2] + 3.
                && (b[1] > region[3] - 2. || b[3] < region[1] + 2.)
                && b[1] < region[3] + 20.
                && b[3] > region[1] - 20.
        })
        .cloned()
        .collect();
    let Some(size) = size(&around) else {
        return region;
    };
    let mut rows = lines(&around);
    // Start with the rows next to the frame.
    rows.sort_by(|a, b| {
        let gap = |row: &[Word]| (row[0].1[1] - region[3]).max(region[1] - row[0].1[3]);
        gap(a).total_cmp(&gap(b))
    });
    for row in rows {
        let b = row.iter().map(|w| w.1).reduce(union).unwrap();
        let gap = (b[1] - region[3]).max(region[1] - b[3]);
        let caption = page.captions.iter().flat_map(|c| &c.lines);
        if gap < 0.4 * size
            && runs(&row, size, &[]).len() > 1
            && !caption.chain(&page.paragraphs).any(|p| {
                overlap(p[0], p[2], b[0], b[2]) > 1. && overlap(p[1], p[3], b[1], b[3]) > 1.
            })
        {
            // A word box ends at the baseline.
            region = union(region, [b[0], b[1] - 0.25 * size, b[2], b[3]]);
        }
    }
    region
}

/// A ruled table next to its caption, on the same height.
fn beside(page: &Analysis, caption: usize) -> Option<(f64, Bounds)> {
    let own = page.captions[caption].bounds;
    let gap = |b: &Bounds| (b[0] - own[2]).max(own[0] - b[2]);
    page.rules
        .iter()
        .filter(|r| gap(r) > 0. && gap(r) < REACH)
        .filter_map(|first| {
            let near = page.rules.iter().filter(|r| (r[1] - own[1]).abs() < 200.);
            let region = frame(near, first)?;
            let shared = overlap(region[1], region[3], own[1], own[3]);
            (shared > 0.5 * height(&own).min(height(&region))).then_some((gap(first), region))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// Rows of separate cells without rules around them.
fn aligned(page: &Analysis, caption: usize, above: bool) -> Option<(f64, Bounds)> {
    let own = page.captions[caption].bounds;
    let limit = reach(page, caption, above);
    let middle = (page.page[0] + page.page[2]) / 2.;
    let margin = 0.06 * width(&page.page);
    let (left, right) = if own[0] < middle - margin && own[2] > middle + margin {
        (page.page[0], page.page[2])
    } else if own[0] + own[2] < 2. * middle {
        (page.page[0], middle)
    } else {
        (middle, page.page[2])
    };
    let mut near: Vec<_> = page
        .words
        .iter()
        .filter(|(_, b)| b[0] >= left - 2. && b[2] <= right + 2.)
        .filter(|(_, b)| {
            let d = distance(&own, b, above);
            d > -2. && d < limit
        })
        .cloned()
        .collect();
    let line = size(&near)?;
    near.sort_by(|a, b| distance(&own, &a.1, above).total_cmp(&distance(&own, &b.1, above)));
    let mut rows = lines(&near);
    if above {
        rows.reverse();
    }
    let mut kept: Vec<(Bounds, bool)> = Vec::new();
    let mut edge = 0.;
    for row in rows {
        let bounds = union_all(row.iter().map(|w| w.1))?;
        let gap = distance(&own, &bounds, above) - edge;
        let text = page
            .paragraphs
            .iter()
            .any(|p| overlap(p[1], p[3], bounds[1], bounds[3]) > 0.5 * height(p));
        if text || gap > if kept.is_empty() { REACH } else { 2.2 * line } {
            break;
        }
        edge = distance(&own, &bounds, above) + height(&bounds);
        kept.push((bounds, runs(&row, line, &[]).len() > 1));
    }
    while kept.last().is_some_and(|(_, cells)| !cells) {
        kept.pop();
    }
    if kept.iter().filter(|(_, cells)| *cells).count() < 2 {
        return None;
    }
    let near = distance(&own, &kept[0].0, above);
    let mut region = union_all(kept.iter().map(|(b, _)| *b))?;
    region[1] -= 0.25 * line;
    Some((near, region))
}

pub(super) type Word = (String, Bounds);

pub(super) fn size(words: &[Word]) -> Option<f64> {
    let mut sizes: Vec<f64> = words.iter().map(|w| height(&w.1)).collect();
    sizes.sort_by(f64::total_cmp);
    sizes.get(sizes.len() / 2).copied().filter(|s| *s > 0.)
}

/// Words on one baseline, top line first. A superscript stays on the line that it overlaps.
pub(super) fn lines(words: &[Word]) -> Vec<Vec<Word>> {
    let Some(size) = size(words).filter(|_| words.len() <= MAX_WORDS) else {
        return Vec::new();
    };
    let middle = |b: &Bounds| (b[1] + b[3]) / 2.;
    let mut sorted = words.to_vec();
    sorted.sort_by(|a, b| middle(&b.1).total_cmp(&middle(&a.1)));
    let mut out: Vec<Vec<Word>> = Vec::new();
    for word in sorted {
        let same = out.last().is_some_and(|row| {
            let center = row.iter().map(|w| middle(&w.1)).sum::<f64>() / row.len() as f64;
            center - middle(&word.1) <= 0.5 * size
        });
        if !same {
            out.push(Vec::new());
        }
        out.last_mut().unwrap().push(word);
    }
    for row in &mut out {
        row.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
    }
    out
}

/// "95.3", "1,024", "72%" and "15.3h", but not "2" or "ResNet-50".
fn is_value(text: &str) -> bool {
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    digits >= 2 && letters <= 1 && !text.contains(['(', '[', ' ']) && !text.ends_with(',')
}

fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

/// Words that belong together because only a word space separates them. Two values are two cells.
/// `walls` are the vertical lines of a closed grid. They separate the cells when they exist.
pub(super) fn runs(row: &[Word], size: f64, walls: &[f64]) -> Vec<Word> {
    let column = |b: &Bounds| walls.iter().filter(|x| **x < (b[0] + b[2]) / 2.).count();
    let mut end = 0;
    let mut out: Vec<Word> = Vec::new();
    let mut last = "";
    for (text, b) in row {
        match out.last_mut() {
            Some((run, r))
                if {
                    let gap = b[0] - r[2];
                    if walls.is_empty() {
                        gap < 0.45 * size
                            && !(gap > 0.18 * size && is_value(last) && is_value(text))
                    } else {
                        column(b) == end
                    }
                } =>
            {
                if b[0] - r[2] > 0.14 * size {
                    run.push(' ');
                }
                run.push_str(text);
                *r = union(*r, *b);
            }
            _ => out.push((text.clone(), *b)),
        }
        last = text;
        end = column(b);
    }
    out
}

struct Row {
    bounds: Bounds,
    cells: Vec<String>,
    /// Width of the last text line in each cell.
    widths: Vec<f64>,
}

fn grid(page: &Analysis, region: Bounds) -> Vec<Vec<String>> {
    let words: Vec<Word> = page
        .words
        .iter()
        .filter(|(_, b)| {
            let (x, y) = ((b[0] + b[2]) / 2., (b[1] + b[3]) / 2.);
            x > region[0] - 3. && x < region[2] + 3. && y > region[1] && y < region[3]
        })
        .cloned()
        .collect();
    let Some(size) = size(&words) else {
        return Vec::new();
    };
    let inside = |b: &&Bounds| {
        overlap(b[0], b[2], region[0], region[2]) + overlap(b[1], b[3], region[1], region[3]) > 0.
            && b[0] > region[0] - 3.
            && b[2] < region[2] + 3.
            && b[1] > region[1] - 3.
            && b[3] < region[3] + 3.
    };
    let rules: Vec<&Bounds> = page
        .rules
        .iter()
        .filter(inside)
        .filter(|b| width(b) > 0.9 * width(&region))
        .collect();
    let ruled = page.bars.iter().filter(inside).any(|b| {
        height(b) > 0.5 * height(&region) && b[0] > region[0] + 5. && b[0] < region[2] - 5.
    });
    // In a closed grid, vertical lines run along both sides and between all columns.
    let mut walls: Vec<f64> = page
        .bars
        .iter()
        .filter(inside)
        .filter(|b| height(b) > 0.5 * height(&region))
        .map(|b| b[0])
        .collect();
    walls.sort_by(f64::total_cmp);
    walls.dedup_by(|a, b| *a - *b < 3.);
    let closed =
        walls.len() > 2 && walls[0] < region[0] + 4. && walls[walls.len() - 1] > region[2] - 4.;
    let walls = if closed {
        &walls[1..walls.len() - 1]
    } else {
        &[]
    };
    let extent = |row: &[Word]| row.iter().map(|w| w.1).reduce(union).unwrap();
    let mut rows_of_runs: Vec<Vec<Word>> = Vec::new();
    for line in lines(&words) {
        let line = runs(&line, size, walls);
        // A cell centred beside two lines sits between them. It belongs to the first one.
        if let Some(last) = rows_of_runs.last_mut()
            && extent(&line)[3] - extent(last)[1] > 0.15 * size
            && !line.iter().any(|(_, a)| {
                last.iter()
                    .any(|(_, b)| overlap(a[0] - 2., a[2] + 2., b[0], b[2]) > 0.)
            })
        {
            last.extend(line);
            last.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
        } else {
            rows_of_runs.push(line);
        }
    }
    let lines = rows_of_runs;
    let columns = if closed {
        walls.to_vec()
    } else {
        columns(&lines)
    };
    if lines.len() * (columns.len() + 1) > MAX_CELLS {
        return Vec::new();
    }
    let place = |b: &Bounds| columns.iter().filter(|x| **x < b[0] + 1.).count();
    // Lines between the same two rules are one row, unless several of them hold values in all
    // columns.
    let band = |b: &Bounds| rules.iter().filter(|r| r[1] > (b[1] + b[3]) / 2.).count();
    let one_row = |at: usize| {
        let full = |l: &&Vec<Word>| {
            band(&extent(l)) == at
                && l.len() > columns.len()
                && l[1..].iter().any(|(text, _)| starts_with_digit(text))
        };
        closed && rules.len() > 3 && lines.iter().filter(full).count() < 2
    };
    // The width that a wrapped cell fills: the widest text that stays in its column.
    let mut room = vec![0_f64; columns.len() + 1];
    for (_, b) in lines.iter().flatten() {
        let at = place(b);
        if columns.get(at).is_none_or(|end| b[2] <= *end + 1.) {
            room[at] = room[at].max(width(b));
        }
    }
    let mut rows: Vec<Row> = Vec::new();
    for line in &lines {
        let mut row = Row {
            bounds: extent(line),
            cells: vec![String::new(); columns.len() + 1],
            widths: vec![0.; columns.len() + 1],
        };
        let mut lead = vec![0.; columns.len() + 1];
        for (text, b) in line {
            // A cell that spans several columns goes to the first one.
            let at = place(b);
            if row.cells[at].is_empty() {
                let letters = text.chars().count().max(1) as f64;
                let word = text.split(' ').next().unwrap_or("").chars().count() as f64;
                lead[at] = width(b) * word / letters;
            }
            append(&mut row.cells[at], text);
            row.widths[at] += width(b);
        }
        let Some(last) = rows.last_mut() else {
            rows.push(row);
            continue;
        };
        let filled = |cells: &[String]| cells.iter().filter(|c| !c.is_empty()).count();
        let mut both = row.cells.iter().zip(&last.cells).enumerate();
        let split = rules
            .iter()
            .any(|r| r[1] < last.bounds[1] + 2. && r[3] > row.bounds[3] - 2.);
        let close = last.bounds[1] - row.bounds[3] < 0.6 * size;
        let shorter = ruled && filled(&row.cells) < filled(&last.cells);
        // A row name can only continue with text that cannot start a row.
        let named = !ruled && !row.cells[0].is_empty();
        let continues = both.all(|(i, (a, b))| {
            let full = last.widths[i] + 0.25 * size + lead[i] > room[i];
            let middle =
                a.starts_with(|c: char| c.is_lowercase() || c == '(') || b.ends_with(['-', ',']);
            let values = is_value(a) || starts_with_digit(a) && starts_with_digit(b);
            a.is_empty()
                || !b.is_empty()
                    && !values
                    && b.chars().any(char::is_alphabetic)
                    && (full || shorter)
                    && (!named || middle)
        });
        let at = band(&row.bounds);
        if !split && (close && continues || at == band(&last.bounds) && one_row(at)) {
            for (i, cell) in row.cells.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
                append(&mut last.cells[i], cell);
                last.widths[i] = row.widths[i];
            }
            last.bounds = union(last.bounds, row.bounds);
        } else {
            rows.push(row);
        }
    }
    // A formula font can map its symbols to control characters.
    let clean = |cell: String| cell.chars().filter(|c| !c.is_control()).collect();
    rows.into_iter()
        .map(|row| row.cells.into_iter().map(clean).collect())
        .collect()
}

pub(super) fn append(cell: &mut String, text: &str) {
    if cell.ends_with('-') && text.starts_with(char::is_lowercase) {
        cell.pop();
    } else if !cell.is_empty() {
        cell.push(' ');
    }
    cell.push_str(text);
}

/// The x positions where columns start. At a column gap, few rows have text and most have text on
/// both sides.
fn columns(rows: &[Vec<Word>]) -> Vec<f64> {
    const STEP: f64 = 0.5;
    let Some(all) = rows.iter().flatten().map(|w| w.1).reduce(union) else {
        return Vec::new();
    };
    let bins = (width(&all) / STEP).ceil() as usize;
    let mut gaps: Vec<(f64, f64, f64)> = Vec::new();
    let mut open: Option<(f64, usize, f64, f64)> = None;
    for bin in 0..=bins {
        let x = all[0] + STEP * (bin as f64 + 0.5);
        let (mut free, mut covered) = (0, 0);
        // A row with one text is a heading over the table, or a wrapped cell.
        let single = |row: &[Word]| row.len() == 1 && rows.len() > 3;
        for row in rows.iter().filter(|row| !single(row)) {
            if row.iter().any(|w| w.1[0] < x && w.1[2] > x) {
                covered += 1;
            } else if row.iter().any(|w| w.1[2] <= x) && row.iter().any(|w| w.1[0] >= x) {
                free += 1;
            }
        }
        let gap = 2 * covered < free && (free >= 2 || rows.len() < 3 || covered == 0);
        open = match (open, gap) {
            (None, true) => Some((x, covered, x, x)),
            (Some((start, least, from, to)), true) => {
                if covered < least {
                    Some((start, covered, x, x))
                } else if covered == least && x - to < 1.5 * STEP {
                    Some((start, least, from, x))
                } else {
                    Some((start, least, from, to))
                }
            }
            (Some((start, _, from, to)), false) => {
                gaps.push((start, (from + to) / 2., x));
                None
            }
            (None, false) => None,
        };
    }
    let mut out = Vec::new();
    for (i, &(start, middle, end)) in gaps.iter().enumerate() {
        let before = if i == 0 { all[0] } else { gaps[i - 1].2 };
        let after = gaps.get(i + 1).map_or(all[2], |g| g.0);
        // A column that most rows leave empty lies inside the gap. Its rows have text on both
        // sides; a heading over two columns does not.
        let mut sparse: Vec<Bounds> = rows
            .iter()
            .filter(|row| {
                let text = |a: f64, b: f64| row.iter().any(|w| overlap(w.1[0], w.1[2], a, b) > 1.);
                text(before, start) && text(end, after)
            })
            .flatten()
            .map(|w| w.1)
            .filter(|b| b[0] > start && b[2] < end)
            .collect();
        sparse.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut right = f64::NEG_INFINITY;
        for b in &sparse {
            if b[0] > right {
                out.push(b[0] - 1.);
            }
            right = right.max(b[2]);
        }
        out.push(if sparse.is_empty() {
            middle
        } else {
            right + 0.5
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{
        enrichment::Table,
        figures::tests::{document, text},
    };

    fn tables(pages: &[String]) -> Vec<Table> {
        document(pages).tables
    }

    fn rule(x: u32, y: u32, width: u32) -> String {
        format!("{x} {y} {width} 0.5 re f\n")
    }

    /// Cells at x = 100, 220 and 320 between three rules.
    fn plain(top: u32, rows: &[[&str; 3]]) -> String {
        let mut page = rule(95, top + 12, 300);
        for (i, row) in rows.iter().enumerate() {
            let y = top - 14 * i as u32;
            for (x, cell) in [100, 220, 320].into_iter().zip(row) {
                page += &text(x, y, cell);
            }
            if i == 0 || i + 1 == rows.len() {
                page += &rule(95, y - 4, 300);
            }
        }
        page
    }

    #[test]
    fn a_table_follows_its_caption_number_and_keeps_its_cells() {
        let page = format!(
            "{}{}{}",
            text(95, 720, "TABLE II. Synthetic results"),
            plain(
                690,
                &[
                    ["Model", "Score (%)", "Open"],
                    ["Base", "71.3", ""],
                    ["Large", "86.4", ""]
                ]
            ),
            "BT /F2 10 Tf 330 662 Td (X) Tj ET\n",
        );
        let found = tables(&[page, text(95, 700, "Table II shows the results.")]);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].label.as_str(), found[0].image.page), ("II", 1));
        assert!(!found[0].image.whole_page);
        assert_eq!(
            found[0].rows,
            [
                ["Model", "Score (%)", "Open"],
                ["Base", "71.3", ""],
                ["Large", "86.4", "\u{2713}"]
            ]
        );
    }

    #[test]
    fn raised_numbers_do_not_join_the_value_before_them() {
        let small =
            |x: u32, y: u32, value: &str| format!("BT /F1 7 Tf {x} {y} Td ({value}) Tj ET\n");
        // Helvetica digits are 0.556 em wide, so each small number touches the word before it.
        let page = [
            text(95, 720, "Table 1. Costs"),
            plain(690, &[["Model", "FLOPs", "Error"], ["Base", "71", "1.3"]]),
            text(100, 662, "CO"),
            small(115, 660, "2"),
            text(220, 662, "10"),
            small(231, 666, "19"),
            text(320, 662, "1.1"),
            small(334, 666, "1"),
            text(100, 648, "Unit"),
            text(220, 648, "m"),
            small(228, 652, "-2/3"),
            text(320, 648, "9.5"),
            rule(95, 642, 300),
        ]
        .concat();
        assert_eq!(
            tables(&[page])[0].rows,
            [
                ["Model", "FLOPs", "Error"],
                ["Base", "71", "1.3"],
                ["CO2", "10¹⁹", "1.1¹"],
                ["Unit", "m^-2/3", "9.5"]
            ]
        );
    }

    #[test]
    fn a_closed_grid_splits_cells_at_its_lines() {
        // The last column has two text lines per row. Its words are far apart.
        let mut page = text(95, 720, "Table 1. Closed grid");
        for y in [700, 680, 650, 620] {
            page += &rule(95, y, 300);
        }
        for x in [95, 180, 260, 395] {
            page += &format!("{x} 620 0.5 80 re f\n");
        }
        for (x, y, cell) in [
            (100, 686, "Case"),
            (185, 686, "Time"),
            (265, 686, "Finding"),
            (100, 668, "First"),
            (185, 668, "16 s"),
            (265, 668, "walk"),
            (330, 668, "with"),
            (265, 656, "one"),
            (330, 656, "turn"),
            (100, 638, "Second"),
            (185, 638, "49 s"),
            (265, 638, "stand"),
            (265, 626, "still"),
        ] {
            page += &text(x, y, cell);
        }
        assert_eq!(
            tables(&[page])[0].rows,
            [
                ["Case", "Time", "Finding"],
                ["First", "16 s", "walk with one turn"],
                ["Second", "49 s", "stand still"]
            ]
        );
    }

    #[test]
    fn a_heading_right_below_the_caption_stays_in_the_table() {
        let rows = [["Step", "Rate", "Loss"], ["1000", "1.77", "0.95"]];
        let page = text(95, 705, "Table 4: Rates and losses over many steps") + &plain(691, &rows);
        let found = tables(&[page]);
        assert_eq!(found[0].rows, rows);
        assert_eq!(
            found[0].image.caption.as_deref(),
            Some("Table 4: Rates and losses over many steps")
        );
    }

    #[test]
    fn tables_at_the_top_of_a_few_pages_are_not_running_marks() {
        let rows = [["Step", "Rate", "Loss"], ["1000", "1.77", "0.95"]];
        let mut pages: Vec<String> = (1..=3)
            .map(|i| plain(740, &rows) + &text(95, 700, &format!("Table {i}: Rates")))
            .collect();
        pages.resize(12, text(95, 400, "Body text"));
        let found = tables(&pages);
        assert_eq!(found.len(), 3);
        assert!(found.iter().all(|t| t.rows == rows));
    }

    #[test]
    fn a_caption_without_a_table_shows_the_whole_page() {
        let found = tables(&[text(95, 400, "Table 3: The table could not be located")]);
        assert_eq!(found.len(), 1);
        assert!(found[0].image.whole_page);
        assert!(found[0].rows.is_empty());
    }

    #[test]
    fn roman_numbers_have_values() {
        let values = ["4", "I", "IV", "VII", "IX", "XIV"].map(super::number);
        assert_eq!(values, [4, 1, 4, 7, 9, 14]);
    }

    #[test]
    fn exports_escape_untrusted_cells() {
        let mut table = tables(&[text(95, 400, "Table 3: Any")]).remove(0);
        table.rows = [
            ["a|b", "$5_x"],
            ["=1+1", "-0.7"],
            ["- \"text\"", "-1+cmd|x"],
        ]
        .map(|row| row.map(str::to_owned).to_vec())
        .to_vec();
        assert_eq!(
            table.markdown().lines().take(2).collect::<Vec<_>>(),
            ["| a\\|b | \\$5\\_x |", "| --- | --- |"]
        );
        assert_eq!(
            table.csv(),
            "\u{feff}\"a|b\",\"$5_x\"\r\n\"'=1+1\",\"-0.7\"\r\n\"'- \"\"text\"\"\",\"'-1+cmd|x\"\r\n"
        );
        table.label = "../1".into();
        assert!(table.stage(std::path::Path::new("/nonexistent")).is_err());
    }
}
