//! One entry per printed reference. The list starts below its heading. Numbers or the hanging
//! indent separate the entries, because the plain page text has neither columns nor indents.
use super::{
    figures::{Analysis, Bounds, height, width},
    tables,
};
use regex::Regex;
use std::{collections::HashMap, sync::LazyLock};

const MAX_ENTRIES: usize = 3000;
const MAX_ENTRY_CHARS: usize = 4000;
/// "1." also starts other lists, so only the last ones are tried when no heading exists.
const MAX_STARTS: usize = 20;

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}
// Matched without spaces, because small capitals split the word: "R EFERENCES".
regex!(
    HEADING,
    r"^(?:\d{1,2}\.?|[IVX]+\.)?(?:R(?i:eferences?(?:andnotes|cited)?)|B(?i:ibliography)|L(?i:iteraturecited)|참고문헌)[:.]?$"
);
regex!(NUMBER, r"^(?:\[\d+\]|\(\d+\)|\d+\.)$");
regex!(FIRST, r"^(?:\[1\]|1\.\s)");
regex!(
    CAPTION,
    r"^(?:Fig(?:ure|\.)|FIG\.|T(?:able|ABLE))\s*[A-Z]?\d+[a-z]?\s*[.:|]"
);
regex!(RUNNING_HEAD, r"^\d+\s|\s\d+$");
regex!(
    BACK_MATTER,
    r"(?i)^(?:[A-Z]\.?\s+)?(?:appendi(?:x|ces)|supplementa(?:ry|l)|acknowledge?ments?|author contributions?|additional information|competing interests?|funding|data availability)\b"
);
regex!(
    SIGNAL,
    r"(?i)\b(?:18|19|20)\d{2}[a-z]?\b|doi|https?:|arxiv|et al\.|in press"
);
/// "[12] Text", "12. Text", "(12) Text" and "12 Text".
static MARKERS: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
        r"^\[(\d{1,4})\]\s*(.*)$",
        r"^(\d{1,3})\.(?:\s+(.*)|([^\d\s].*)?)$",
        r"^\((\d{1,3})\)\s*(.*)$",
        r"^(\d{1,3})\s+(\D.*)$",
    ]
    .map(|p| Regex::new(p).unwrap())
});

struct Row {
    /// Page and column. Distances have a meaning only inside one block.
    block: (usize, usize),
    bounds: Bounds,
    /// Median height of the words.
    size: f64,
    text: String,
    /// Distance from the row above it in the same block.
    gap: Option<f64>,
    /// The row is as wide as the page, but other rows of the page are in two columns.
    wide: bool,
}

pub(super) fn locate(pages: &[Analysis]) -> Vec<String> {
    // The space between the columns, when at least a third of the pages has two.
    let gutters: Vec<f64> = pages
        .iter()
        .filter_map(|page| match columns(&page.drawn, &page.page)[..] {
            [_, x] => Some(x),
            _ => None,
        })
        .collect();
    let gutter = median(gutters.clone()).filter(|_| gutters.len() * 3 >= pages.len());
    let rows: Vec<Vec<Row>> = pages
        .iter()
        .enumerate()
        .map(|(i, page)| page_rows(i, page, &page.drawn, gutter, |_, _| true))
        .collect();
    let starts = |matches: &dyn Fn(&str) -> bool| -> Vec<(usize, Bounds)> {
        rows.iter()
            .flatten()
            .filter(|row| matches(&row.text))
            .map(|row| (row.block.0, row.bounds))
            .collect()
    };
    // The next column starts at its top, or beside the heading when both columns end there.
    let longest = |starts: &[(usize, Bounds)], below: bool| {
        starts
            .iter()
            .flat_map(|start| [(start, false), (start, true)])
            .map(|((page, b), beside)| {
                let top = if below { b[1] } else { b[3] } + 1.;
                let words: Vec<_> = pages[*page]
                    .drawn
                    .iter()
                    .filter(|(_, b)| b[3] < top)
                    .cloned()
                    .collect();
                let first = page_rows(*page, &pages[*page], &words, gutter, |column, word| {
                    column[1] > b[0] && (word[3] < top || !beside && column[0] > b[0])
                });
                entries(first.iter().chain(rows[page + 1..].iter().flatten()))
            })
            .max_by_key(Vec::len)
            .unwrap_or_default()
    };
    let found = longest(
        &starts(&|text| HEADING.is_match(&text.replace(' ', ""))),
        true,
    );
    if found.len() >= 3 {
        return found;
    }
    // Some journals print the list without a heading.
    let firsts = starts(&|text| FIRST.is_match(text));
    let found = longest(&firsts[firsts.len().saturating_sub(MAX_STARTS)..], false);
    let real = found.iter().filter(|e| SIGNAL.is_match(e)).count();
    if found.len() >= 5 && real * 3 > found.len() * 2 {
        found
    } else {
        Vec::new()
    }
}

/// The left limit of each text column.
fn columns(words: &[tables::Word], page: &Bounds) -> Vec<f64> {
    let bins = width(page).clamp(1., 5000.) as usize + 1;
    let bin = |x: f64| ((x - page[0]).max(0.) as usize).min(bins - 1);
    let mut cover = vec![0; bins];
    let mut starts = vec![0; bins];
    // The numbers of a list stand between two columns and hide the space there.
    for (_, b) in words.iter().filter(|(text, _)| !NUMBER.is_match(text)) {
        starts[bin(b[0])] += 1;
        for count in &mut cover[bin(b[0])..=bin(b[2])] {
            *count += 1;
        }
    }
    let mut splits = Vec::new();
    split(&cover, &starts, 0, bins / 6, &mut splits);
    splits.sort_unstable();
    std::iter::once(f64::MIN)
        .chain(splits.iter().map(|x| page[0] + *x as f64))
        .collect()
}

/// Find the widest vertical space without words. A few titles or captions can cross it.
fn split(cover: &[usize], starts: &[usize], offset: usize, narrowest: usize, out: &mut Vec<usize>) {
    let Some(first) = cover.iter().position(|c| *c > 0) else {
        return;
    };
    let last = cover.iter().rposition(|c| *c > 0).unwrap();
    let most = cover.iter().max().unwrap() / 5;
    for crossing in 0..=most {
        let mut at = 0;
        let space = cover
            .chunk_by(|a, b| (*a > crossing) == (*b > crossing))
            .map(|run| {
                at += run.len();
                (at - run.len(), at)
            })
            .filter(|&(from, to)| {
                let aligned: usize = starts[to.min(starts.len() - 1)..].iter().take(3).sum();
                cover[from] <= crossing
                    && from > first + narrowest
                    && to + narrowest < last
                    && (to - from >= 12 || to - from >= 4 && aligned >= 3)
            })
            .max_by_key(|(from, to)| to - from);
        if let Some((from, to)) = space {
            // The numbers belong to the right column, so cut close to the left one. A title or a
            // page number can cross the space. A wider strip is a column with few lines.
            let strip = cover[..from].iter().rev().take_while(|c| **c <= most);
            let from = from - Some(strip.count()).filter(|n| *n <= 60).unwrap_or(0);
            let fewest = cover[from..to].iter().min().unwrap();
            let edge = cover[from..to].iter().position(|c| *c <= fewest + 2);
            out.push(offset + from + edge.unwrap_or(0) + 1);
            split(&cover[..from], &starts[..from], offset, narrowest, out);
            split(&cover[to..], &starts[to..], offset + to, narrowest, out);
            return;
        }
    }
}

/// The text rows of a page in reading order. `sample` decides where the columns are when the full
/// page shows none, and `keep` gets the limits of a column and a word.
fn page_rows(
    index: usize,
    page: &Analysis,
    sample: &[tables::Word],
    gutter: Option<f64>,
    keep: impl Fn([f64; 2], &Bounds) -> bool,
) -> Vec<Row> {
    let mut limits = columns(&page.drawn, &page.page);
    if limits.len() == 1 && sample.len() >= 60 {
        limits = columns(sample, &page.page);
    }
    let band = gutter
        .filter(|_| limits.len() == 1)
        .and_then(|x| Some((x, two_columns(sample, x)?)));
    let all = [f64::MIN, f64::MAX];
    // Left and right limits, then bottom and top limits.
    let areas: Vec<([f64; 2], [f64; 2])> = match band {
        Some((x, [low, high])) => vec![
            (all, [high, f64::MAX]),
            ([f64::MIN, x], [low, high]),
            ([x, f64::MAX], [low, high]),
            (all, [f64::MIN, low]),
        ],
        None => limits
            .iter()
            .enumerate()
            .map(|(i, x)| ([*x, limits.get(i + 1).copied().unwrap_or(f64::MAX)], all))
            .collect(),
    };
    let mut out = Vec::new();
    for (i, (x, y)) in areas.iter().enumerate() {
        let words: Vec<_> = page
            .drawn
            .iter()
            .filter(|(_, b)| {
                (x[0]..x[1]).contains(&((b[0] + b[2]) / 2.))
                    && (y[0]..y[1]).contains(&((b[1] + b[3]) / 2.))
                    && keep(*x, b)
            })
            .cloned()
            .collect();
        let wide = band.is_some() && *x == all;
        out.extend(
            block(&words, (index, i), &page.page)
                .into_iter()
                .map(|row| Row { wide, ..row }),
        );
    }
    out
}

/// The bottom and top of the part with two columns, when figures as wide as the page fill the rest.
fn two_columns(words: &[tables::Word], gutter: f64) -> Option<[f64; 2]> {
    let size = tables::size(words)?;
    let is_left = |b: &Bounds| b[0] + b[2] < 2. * gutter;
    let crosses = |line: &[tables::Word]| {
        line.iter()
            .any(|(_, b)| b[0] < gutter - 5. && b[2] > gutter + 5.)
            || line.windows(2).any(|pair| {
                let (a, b) = (&pair[0].1, &pair[1].1);
                is_left(a) && !is_left(b) && b[0] - a[2] < 0.7 * size
            })
    };
    tables::lines(words)
        .chunk_by(|a, b| crosses(a) == crosses(b))
        .filter(|part| !crosses(&part[0]))
        .map(|part| part.concat())
        .filter(|part| {
            let left = part.iter().filter(|w| is_left(&w.1)).count();
            left.min(part.len() - left) >= 8
        })
        .max_by_key(Vec::len)
        .and_then(|part| {
            let middles = part.iter().map(|(_, b)| (b[1] + b[3]) / 2.);
            Some([
                middles.clone().min_by(f64::total_cmp)? - 1.,
                middles.max_by(f64::total_cmp)? + 1.,
            ])
        })
}

fn block(words: &[tables::Word], id: (usize, usize), page: &Bounds) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    for line in tables::lines(words) {
        let Some(size) = tables::size(&line) else {
            continue;
        };
        // One wall right of the page keeps the whole line in one run.
        let Some((text, bounds)) = tables::runs(&line, size, &[f64::INFINITY]).pop() else {
            continue;
        };
        out.push(Row {
            block: id,
            gap: out.last().map(|r| r.bounds[1] - bounds[1]),
            bounds,
            size,
            text,
            wide: false,
        });
    }
    // Page numbers and running heads stand apart in the margin.
    // A distance that repeats is the distance between lines or entries.
    let gaps: Vec<f64> = out.iter().filter_map(|r| r.gap).collect();
    let rare = |gap: f64| gaps.iter().filter(|g| **g > 0.9 * gap).count() < 4;
    let apart = |row: &Row| row.gap.is_some_and(|g| g > 1.7 * row.size && rare(g));
    let high = page[1] + 0.9 * height(page);
    let low = page[1] + 0.1 * height(page);
    if let Some(end) = out.iter().rposition(|r| r.bounds[1] < low && apart(r)) {
        out.truncate(end);
    }
    if let Some(start) = (1..out.len())
        .take_while(|&i| out[i - 1].bounds[1] > high)
        .filter(|&i| apart(&out[i]))
        .last()
    {
        out.drain(..start);
    }
    out
}

/// The distance to a row in the same block. Rows between the two can be left out of the list.
fn below(above: &Row, row: &Row) -> Option<f64> {
    (above.block == row.block).then(|| above.bounds[1] - row.bounds[1])
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied()
}

/// Split the rows below the heading into entries. Numbered entries start with "12. ".
fn entries<'a>(rows: impl Iterator<Item = &'a Row>) -> Vec<String> {
    let mut rows: Vec<&Row> = rows.collect();
    // A caption as wide as the page is not a part of a list in two columns.
    if rows.first().is_some_and(|row| !row.wide) {
        rows.retain(|row| !row.wide);
    }
    let Some(size) = median(rows.iter().take(10).map(|r| r.size).collect()) else {
        return Vec::new();
    };
    // Figures and headings have another type size.
    let mut list: Vec<&Row> = rows
        .iter()
        .filter(|row| (row.size - size).abs() < 0.12 * size)
        .copied()
        .collect();
    // The usual distance between two lines of one entry.
    let mut gaps: Vec<f64> = list.iter().filter_map(|r| r.gap).collect();
    gaps.sort_by(f64::total_cmp);
    let pitch = gaps.get(gaps.len() / 4).copied().unwrap_or(size);
    // The left edge of a block. One caption or title can stand further left.
    let mut edges: HashMap<(usize, usize), Vec<f64>> = HashMap::new();
    for row in &list {
        edges.entry(row.block).or_default().push(row.bounds[0]);
    }
    let left: HashMap<_, f64> = edges
        .into_iter()
        .map(|(block, mut xs)| {
            xs.sort_by(f64::total_cmp);
            let enough = if xs.len() < 10 {
                1
            } else {
                (xs.len() / 20).max(2)
            };
            let edge = (0..xs.len())
                .find(|&i| xs[i..].iter().take_while(|x| **x - xs[i] < 1.).count() >= enough)
                .unwrap_or(0);
            (block, xs[edge])
        })
        .collect();
    let indent = |row: &Row| row.bounds[0] - left[&row.block];
    // Labels and centered captions of a figure do not start near the left edge. "[10]" can start
    // left of "[9]".
    list.retain(|row| {
        (-4. ..45.).contains(&indent(row)) || MARKERS.iter().any(|m| m.is_match(&row.text))
    });
    let hanging = list
        .iter()
        .filter(|r| (4. ..45.).contains(&indent(r)))
        .count()
        * 5
        > list.len();

    let numbered = MARKERS
        .iter()
        .map(|marker| {
            let mut found: Vec<(u32, Vec<&Row>)> = Vec::new();
            for (i, row) in list.iter().enumerate() {
                let next = found.last().map_or(1, |e| e.0 + 1);
                let number = marker
                    .captures(&row.text)
                    .and_then(|m| m[1].parse::<u32>().ok())
                    .filter(|n| (next..next + 6).contains(n))
                    // A line inside an entry can start with "12.", but not with "[12]".
                    .filter(|_| indent(row) < 8. || row.text.starts_with('['));
                match number {
                    Some(n) if !found.is_empty() || n == 1 && i < 3 => found.push((n, vec![row])),
                    _ => {
                        if let Some(entry) = found.last_mut() {
                            entry.1.push(row);
                        }
                    }
                }
            }
            (marker, found)
        })
        .max_by_key(|(_, found)| found.len())
        .filter(|(_, found)| found.len() >= 3);
    if let Some((marker, mut found)) = numbered {
        if let Some((_, rows)) = found.last_mut() {
            let end = rows.windows(2).position(|pair| {
                let (last, row) = (pair[0], pair[1]);
                BACK_MATTER.is_match(&row.text)
                    || below(last, row).is_some_and(|g| g > 1.7 * pitch)
                    || if row.block == last.block {
                        hanging && indent(row) < 2.5
                    } else {
                        last.text.ends_with(['.', ')']) || last.text.ends_with(char::is_numeric)
                    }
            });
            rows.truncate(end.map_or(rows.len(), |i| i + 1));
        }
        let mut out = Vec::new();
        for (i, (number, rows)) in found.iter().enumerate() {
            let text = join(rows);
            let text = marker.captures(&text).map_or(text.clone(), |m| {
                m.iter()
                    .skip(2)
                    .flatten()
                    .next()
                    .map_or("", |t| t.as_str())
                    .to_owned()
            });
            let next = found.get(i + 1).map_or(u32::MAX, |e| e.0);
            split_inner(*number, &text, next, &mut out);
        }
        out.truncate(MAX_ENTRIES);
        return out;
    }

    // A larger title after the first entries starts another section. A page number shows that the
    // row is a running head.
    let end = rows.iter().skip(10).find(|r| {
        r.size > 1.08 * size
            && r.text.chars().any(char::is_alphabetic)
            && !(r.gap.is_none() && RUNNING_HEAD.is_match(&r.text))
    });
    let mut found: Vec<Vec<&Row>> = Vec::new();
    for (i, row) in list.iter().enumerate() {
        let after = end.is_some_and(|e| {
            row.block > e.block || row.block == e.block && row.bounds[1] < e.bounds[1]
        });
        if after || found.len() >= 3 && BACK_MATTER.is_match(&row.text) {
            break;
        }
        let complete = i == 0 || list[i - 1].text.ends_with('.');
        let alone = !list.iter().any(|r| r.block == row.block && indent(r) >= 4.);
        let starts = if CAPTION.is_match(&row.text) {
            true
        } else if hanging && !alone {
            indent(row) < 2.5
        } else {
            let gap = i.checked_sub(1).and_then(|above| below(list[above], row));
            gap.map_or(complete, |g| g > 1.25 * pitch)
        };
        match found.last_mut() {
            Some(entry) if !starts => entry.push(row),
            _ => found.push(vec![row]),
        }
    }
    let mut out: Vec<String> = found.iter().map(|rows| join(rows)).collect();
    out.retain(|entry| !CAPTION.is_match(entry));
    // Text without years after the list is an appendix.
    let real = |entry: &String| SIGNAL.is_match(entry);
    let end = (0..out.len().saturating_sub(2)).find(|&i| {
        let rest = &out[i..];
        !rest[..3].iter().any(real) && rest.iter().filter(|e| real(e)).count() * 2 < rest.len()
    });
    out.truncate(end.unwrap_or(out.len()).min(MAX_ENTRIES));
    out.truncate(out.iter().rposition(real).map_or(0, |last| last + 1));
    out
}

fn join(rows: &[&Row]) -> String {
    let mut out = String::new();
    for row in rows {
        tables::append(&mut out, &row.text);
    }
    out.chars().take(MAX_ENTRY_CHARS).collect()
}

/// Add an entry. When the numbers up to `next` are missing, find them inside the text: some lists
/// have several entries on one line.
fn split_inner(number: u32, text: &str, next: u32, out: &mut Vec<String>) {
    let mut from = 0;
    let mut n = number;
    while n + 1 < next {
        let marks = [format!("{}. ", n + 1), format!("[{}] ", n + 1)];
        let found = marks.iter().find_map(|mark| {
            text[from..].match_indices(mark.as_str()).find(|(i, _)| {
                let before = text[from..from + i].trim_end();
                let after = &text[from + i + mark.len()..];
                before.ends_with(['.', ')', ']'])
                    && SIGNAL.is_match(before)
                    && after.starts_with(char::is_uppercase)
            })
        });
        let Some((at, mark)) = found else {
            break;
        };
        out.push(format!("{n}. {}", text[from..from + at].trim()));
        from += at + mark.len();
        n += 1;
    }
    out.push(format!("{n}. {}", text[from..].trim()));
}

#[cfg(test)]
mod tests {
    use super::super::figures::tests::{document, text};

    fn references(pages: &[String]) -> Vec<String> {
        document(pages).document.references
    }

    fn lines(x: u32, top: u32, rows: &[&str]) -> String {
        rows.iter()
            .zip(0..)
            .map(|(row, i)| {
                // A leading ">" is a hanging indent.
                let indent = if row.starts_with('>') { 12 } else { 0 };
                text(x + indent, top - 12 * i, row.trim_start_matches('>'))
            })
            .collect()
    }

    const BODY: [&str; 12] = ["The beam moves through the air and the lens."; 12];

    #[test]
    fn a_numbered_list_continues_in_the_next_column() {
        let page = [
            lines(60, 700, &BODY),
            lines(60, 540, &["References"]),
            lines(
                60,
                520,
                &[
                    "[1] A. Kim, Wave optics, Opt. Express 1,",
                    ">10 (2001).",
                    "[2] B. Lee, Adaptive lens de-",
                    ">sign, Opt. Lett. 2, 20 (2002).",
                ],
            ),
            lines(
                330,
                700,
                &[
                    "[3] C. Park, Phase masks, Nature 3, 30 (2003).",
                    "[4] D. Choi, Long range links, IEEE Access 4,",
                    ">40 (2004).",
                ],
            ),
            lines(330, 620, &BODY),
        ]
        .concat();
        assert_eq!(
            references(&[page]),
            [
                "1. A. Kim, Wave optics, Opt. Express 1, 10 (2001).",
                "2. B. Lee, Adaptive lens design, Opt. Lett. 2, 20 (2002).",
                "3. C. Park, Phase masks, Nature 3, 30 (2003).",
                "4. D. Choi, Long range links, IEEE Access 4, 40 (2004).",
            ]
        );
    }

    #[test]
    fn a_hanging_indent_separates_entries_without_numbers() {
        let first = [
            lines(60, 700, &["REFERENCES"]),
            lines(
                60,
                680,
                &[
                    "Kim, A. 2001. Wave optics in the lab and in the field. Optics",
                    ">Letters 1, 10.",
                    "Lee, B. and Park, C. 2002. Adaptive lens design. Optica 2, 20.",
                    "Park, C. 2003. Phase masks for long links. Applied Optics 3,",
                    ">30.",
                ],
            ),
        ]
        .concat();
        let second = [
            lines(60, 700, &["Figure 1. A caption between two entries."]),
            lines(
                60,
                660,
                &[
                    "Song, D. 2004. Links between two moving stations. Optics",
                    ">Express 4, 40.",
                ],
            ),
        ]
        .concat();
        assert_eq!(
            references(&[first, second]),
            [
                "Kim, A. 2001. Wave optics in the lab and in the field. Optics Letters 1, 10.",
                "Lee, B. and Park, C. 2002. Adaptive lens design. Optica 2, 20.",
                "Park, C. 2003. Phase masks for long links. Applied Optics 3, 30.",
                "Song, D. 2004. Links between two moving stations. Optics Express 4, 40.",
            ]
        );
    }

    #[test]
    fn entries_on_one_line_are_separated() {
        let page = lines(
            60,
            700,
            &[
                "References and notes",
                "1. A. Kim, Opt. Express 1, 10 (2001). 2. B. Lee, Opt. Lett. 2, 20 (2002).",
                "3. C. Park, Nature 3, 30 (2003).",
                "4. D. Choi, IEEE Access 4, 40 (2004). 5. E. Song, Optica 5, 50 (2005).",
            ],
        );
        assert_eq!(
            references(&[page]),
            [
                "1. A. Kim, Opt. Express 1, 10 (2001).",
                "2. B. Lee, Opt. Lett. 2, 20 (2002).",
                "3. C. Park, Nature 3, 30 (2003).",
                "4. D. Choi, IEEE Access 4, 40 (2004).",
                "5. E. Song, Optica 5, 50 (2005).",
            ]
        );
    }

    #[test]
    fn other_numbered_lists_are_not_references() {
        let steps = [
            "1. Turn on the laser.",
            "2. Move the lens.",
            "3. Read the camera.",
            "4. Save the image.",
            "5. Turn off the laser.",
        ];
        assert!(references(&[lines(60, 700, &steps)]).is_empty());
        assert!(references(&[lines(60, 700, &BODY)]).is_empty());
    }
}
