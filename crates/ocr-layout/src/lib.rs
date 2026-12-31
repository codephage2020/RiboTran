//! Reading order for line-level OCR. All distances are relative to the text
//! height, so a retina screenshot and a thumbnail use the same rules.

mod columns;
mod pixels;
mod ruled;
pub use pixels::flatten_alpha;

const BLOCK_GAP: f64 = 3.4;
const BASELINE_TOLERANCE: f64 = 0.45;

#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub text: String,
}

impl Region {
    fn width(&self) -> f64 {
        self.right - self.left
    }

    fn height(&self) -> f64 {
        self.bottom - self.top
    }

    fn y(&self) -> f64 {
        self.top.midpoint(self.bottom)
    }

    fn x(&self) -> f64 {
        self.left.midpoint(self.right)
    }
}

struct Row<'a> {
    y: f64,
    cells: Vec<&'a Region>,
}

impl Row<'_> {
    fn accepts(&self, r: &Region) -> bool {
        // Use a fixed reference so baseline jitter cannot chain across rows.
        // Tilted lines can have tall bounding boxes that overlap vertically
        // even when both contain text across the full width of the page.
        let first = self.cells[0];
        let overlap = first.right.min(r.right) - first.left.max(r.left);
        r.y() - self.y <= BASELINE_TOLERANCE * r.height().min(first.height())
            && overlap <= 0.5 * r.width().min(first.width())
    }
}

/// Render boxes in top-left pixel coordinates. Keep each recognized line
/// intact. Repeated table rows use tabs so they can be pasted into a sheet.
pub fn render(regions: Vec<Region>) -> String {
    render_rgb(regions, 0, &[])
}

/// Use visible rules and header bands in a tightly packed RGB8 raster to
/// distinguish two-column tables from independent labels and paragraphs.
pub fn render_rgb(mut regions: Vec<Region>, width: u32, rgb: &[u8]) -> String {
    regions.retain(|r| !r.text.trim().is_empty());
    if regions.iter().any(|r| {
        !r.width().is_finite() || !r.height().is_finite() || r.width() <= 0. || r.height() <= 0.
    }) {
        // A platform can return text with unavailable word bounds. Its
        // original order is the only reliable ordering in that case.
        return regions
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    if regions.is_empty() {
        return String::new();
    }
    let mut heights: Vec<_> = regions.iter().map(Region::height).collect();
    let h = *heights
        .select_nth_unstable_by(regions.len() / 2, f64::total_cmp)
        .1;
    regions.sort_by(|a, b| a.y().total_cmp(&b.y()).then(a.left.total_cmp(&b.left)));
    let mut rows = Vec::<Row>::new();
    for r in &regions {
        if let Some(row) = rows.last_mut()
            && row.accepts(r)
        {
            row.cells.push(r);
        } else {
            rows.push(Row {
                y: r.y(),
                cells: vec![r],
            });
        }
    }
    for row in &mut rows {
        row.cells.sort_by(|a, b| a.left.total_cmp(&b.left));
    }

    let mut out = Output::default();
    if width > 0 && rgb.len().is_multiple_of(3) && (rgb.len() / 3).is_multiple_of(width as usize) {
        ruled::render(&rows, h, width as usize, rgb.as_chunks::<3>().0, &mut out);
    } else {
        columns::render(&rows, h, &mut out);
    }
    out.0
}

fn read_rows(rows: &[Row], h: f64, out: &mut Output) {
    let mut start = 0;
    let mut i = 0;
    while i < rows.len() {
        if let Some((master, count)) = table(&rows[i..], h) {
            block(&rows[start..i], h, out);
            for row in &rows[i..i + count] {
                out.table_row(row, master);
            }
            i += count;
            start = i;
        } else if let Some(count) = log_run(&rows[i..], h) {
            block(&rows[start..i], h, out);
            for row in &rows[i..i + count] {
                out.log_row(row);
            }
            i += count;
            start = i;
        } else if (i == start || rows[i].y - rows[i - 1].y > 2. * h)
            && let Some((heading, count)) = action_heading(&rows[i..], h)
        {
            block(&rows[start..i], h, out);
            for cell in heading {
                out.line(cell);
            }
            i += count;
            start = i;
        } else {
            if i > start && rows[i].y - rows[i - 1].y > BLOCK_GAP * h {
                block(&rows[start..i], h, out);
                start = i;
            }
            i += 1;
        }
    }
    block(&rows[start..], h, out);
}

#[derive(Default)]
struct Output(String);

impl Output {
    fn line(&mut self, r: &Region) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        self.0.push_str(&r.text);
    }

    fn lines(&mut self, rows: &[Row], keep: impl Fn(&Region) -> bool) {
        for r in rows.iter().flat_map(|row| &row.cells) {
            if keep(r) {
                self.line(r);
            }
        }
    }

    fn log_row(&mut self, row: &Row) {
        self.line(row.cells[0]);
        for cell in &row.cells[1..] {
            if !self.0.ends_with(char::is_whitespace) && !cell.text.starts_with(char::is_whitespace)
            {
                self.0.push(' ');
            }
            self.0.push_str(&cell.text);
        }
    }

    fn table_row(&mut self, row: &Row, master: &Row) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        let mut cells = row.cells.iter().copied().peekable();
        for (i, reference) in master.cells.iter().enumerate() {
            if i > 0 {
                self.0.push('\t');
            }
            let Some(&cell) = cells.peek() else { break };
            // A missed cell must leave an empty column, otherwise prices or
            // quantities can end up under a different heading.
            if cells.len() < master.cells.len() - i
                && let Some(next) = master.cells.get(i + 1)
                && distance(cell, next) < distance(cell, reference)
            {
                continue;
            }
            self.0.push_str(&cell.text);
            cells.next();
        }
    }
}

// Text can be left, center or right aligned within a column.
fn distance(a: &Region, b: &Region) -> f64 {
    (a.left - b.left)
        .abs()
        .min((a.right - b.right).abs())
        .min((a.x() - b.x()).abs())
}

fn aligned(a: &Row, b: &Row, h: f64) -> usize {
    let (mut i, mut j, mut matches) = (0, 0, 0);
    while let (Some(x), Some(y)) = (a.cells.get(i), b.cells.get(j)) {
        if distance(x, y) <= 0.8 * h {
            matches += 1;
            i += 1;
            j += 1;
        } else if x.x() < y.x() {
            i += 1;
        } else {
            j += 1;
        }
    }
    matches
}

// A compact sequence sharing a delimiter can identify a field in a narrow
// table. Keep ordinary hyphenated words and slash-separated glosses as text.
fn field_separator(text: &str) -> Option<char> {
    let value = text.trim().trim_start_matches(['$', '€', '¥', '£']);
    let sep = value
        .chars()
        .find(|c| !c.is_alphanumeric() && !c.is_whitespace())?;
    if sep != '+' && (!matches!(sep, '-' | '.' | '/') || !value.chars().any(char::is_numeric)) {
        return None;
    }
    value
        .split(sep)
        .map(str::trim)
        .all(|part| !part.is_empty() && part.chars().all(char::is_alphanumeric))
        .then_some(sep)
}

// Two aligned margins alone are just as common in lists, chats and prose.
// Require a short heading over three or more distinct, regularly spaced
// records with a recurring field format in the same column.
fn paired_table(rows: &[Row], h: f64) -> Option<usize> {
    let head = &rows[0];
    if head.cells.len() != 2
        || head.cells[1].left - head.cells[0].right < h
        || head.cells.iter().any(|c| {
            c.width() > 8. * h
                || !c
                    .text
                    .chars()
                    .all(|s| s.is_alphabetic() || s.is_whitespace())
        })
    {
        return None;
    }
    let first = rows.get(1)?;
    let pitch = first.y - head.y;
    if first.cells.len() != 2 || !(1.2 * h..=3.2 * h).contains(&pitch) {
        return None;
    }
    for col in 0..2 {
        let Some(sep) = field_separator(&first.cells[col].text) else {
            continue;
        };
        let mut count = 1;
        let mut varied = false;
        for pair in rows.windows(2) {
            let row = &pair[1];
            if row.cells.len() != 2
                || row.cells[1].left - row.cells[0].right < h
                || (row.y - pair[0].y - pitch).abs() > 0.45 * h
                || aligned(head, row, h) != 2
                || field_separator(&row.cells[col].text) != Some(sep)
            {
                break;
            }
            varied |= row.cells[col].text != first.cells[col].text;
            count += 1;
        }
        if count >= 4 && varied {
            return Some(count);
        }
    }
    None
}

/// Require three successive rows with a common column template before
/// assigning tabs. Two-column tables need additional evidence.
fn table<'a>(rows: &'a [Row<'a>], h: f64) -> Option<(&'a Row<'a>, usize)> {
    let seed = rows.get(..3)?;
    let master = seed.iter().max_by_key(|r| r.cells.len())?;
    let n = master.cells.len();
    if n == 2 {
        return paired_table(rows, h).map(|count| (&rows[0], count));
    }
    if n < 3
        || master
            .cells
            .windows(2)
            .any(|pair| pair[1].left - pair[0].right < 0.5 * h)
    {
        return None;
    }
    let fits = |r: &Row| {
        (n - 1..=n).contains(&r.cells.len()) && aligned(r, master, h) >= (r.cells.len() - 1).max(3)
    };
    let mut count = 0;
    for (i, r) in rows.iter().enumerate() {
        if i > 0 && r.y - rows[i - 1].y > 4.5 * h {
            break;
        }
        // A partial three-column row needs evidence on both sides.
        let interior = n == 3
            && i > 0
            && r.cells.len() == 2
            && aligned(r, master, h) == 2
            && rows
                .get(i + 1)
                .is_some_and(|next| next.y - r.y <= 4.5 * h && fits(next));
        if !fits(r) && !interior {
            break;
        }
        count += 1;
    }
    (count >= 3).then_some((master, count))
}

fn timestamp(text: &str) -> bool {
    // Accept complete times (including fractional seconds) or ISO dates.
    // Short times such as 09:30 are common on their own in ordinary UIs.
    let token = text
        .trim_start()
        .trim_start_matches('[')
        .split([' ', '\t', ']', '.', ',', 'T', 'Z', '+'])
        .next()
        .unwrap_or_default();
    let two_digits = |s: &str, min, max| {
        s.len() == 2
            && s.bytes().all(|b| b.is_ascii_digit())
            && s.parse::<u8>().is_ok_and(|n| (min..=max).contains(&n))
    };
    let mut clock = token.split(':');
    if let (Some(hour), Some(min), Some(sec), None) =
        (clock.next(), clock.next(), clock.next(), clock.next())
    {
        return two_digits(hour, 0, 23) && two_digits(min, 0, 59) && two_digits(sec, 0, 59);
    }
    let mut date = token.split('-');
    matches!((date.next(), date.next(), date.next(), date.next()),
        (Some(year), Some(month), Some(day), None)
        if year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit())
            && two_digits(month, 1, 12) && two_digits(day, 1, 31))
}

/// Variable-width records can put the status, message and duration at
/// different horizontal positions. Join only compact timestamped runs,
/// leaving isolated time labels and side-by-side panes alone.
fn log_run(rows: &[Row], h: f64) -> Option<usize> {
    let seed = rows.get(..3)?;
    if seed.iter().filter(|r| r.cells.len() > 1).count() < 2 {
        return None;
    }
    let left = seed[0].cells[0].left;
    let mut count = 0;
    for (i, row) in rows.iter().enumerate() {
        let prefix = row.cells[0];
        if (prefix.left - left).abs() > h
            || (i > 0 && row.y - rows[i - 1].y > 2.5 * h)
            || row
                .cells
                .get(1)
                .is_some_and(|c| c.left - prefix.right > 4. * h)
            || !timestamp(&prefix.text)
        {
            break;
        }
        count += 1;
    }
    (count >= 3).then_some(count)
}

/// Sweep horizontal extents once. A small number of spanning headings
/// may cross a gutter; each such heading starts a new reading section.
fn gutters(rows: &[Row], h: f64) -> Vec<f64> {
    let mut edges: Vec<_> = rows
        .iter()
        .flat_map(|r| &r.cells)
        .flat_map(|r| [(r.left, true), (r.right, false)])
        .collect();
    let n = edges.len() / 2;
    edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let (mut left, mut right) = (0, n);
    let mut gaps = Vec::new();
    for pair in edges.windows(2) {
        let (x, start) = pair[0];
        if start {
            right -= 1;
        } else {
            left += 1;
        }
        let width = pair[1].0 - x;
        let crossed = n - left - right;
        if width >= 0.8 * h && left.min(right) >= 4 && crossed <= n / 5 {
            let score = width * left.min(right) as f64 / (1 + crossed) as f64;
            gaps.push((score, x.midpoint(pair[1].0)));
        }
    }
    // Bounded candidates keep all subsequent passes linear, including on
    // large, sparse scans with thousands of distinct x positions.
    gaps.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    gaps.into_iter().take(8).map(|(_, x)| x).collect()
}

fn spans(row: &Row, x: f64) -> bool {
    row.cells.iter().any(|r| r.left < x && r.right > x)
}

fn prose(rows: &[Row], x: f64, h: f64) -> Option<std::ops::Range<usize>> {
    // A narrow section heading or footer can fit entirely to one side of
    // the gutter. Keep a detached line outside the two passages, even when
    // the space before a table is smaller than the page-wide block gap.
    let detached = |a: &Row, b: &Row| a.cells.len() == 1 && (a.y - b.y).abs() > 2. * h;
    let mut start = 0;
    let mut end = rows.len();
    while end > start + 1 && detached(&rows[start], &rows[start + 1]) {
        start += 1;
    }
    while end > start + 1 && detached(&rows[end - 1], &rows[end - 2]) {
        end -= 1;
    }
    let rows = &rows[start..end];
    if rows.len() < 4 {
        return None;
    }
    if paragraphs(rows, x, h, false) {
        return Some(start..end);
    }
    // A narrow set of notes can have much shorter lines. Check between
    // larger vertical gaps so a multi-line header or footer stays outside.
    for part in rows.chunk_by(|a, b| b.y - a.y <= 2.4 * h) {
        if part.len() >= 8 && paragraphs(part, x, h, true) {
            return Some(start..start + part.len());
        }
        start += part.len();
    }
    None
}

fn paragraphs(rows: &[Row], x: f64, h: f64, with_notes: bool) -> bool {
    let mut count = [0_usize; 2];
    let mut long = [0_usize; 2];
    let mut text = [0_usize; 2];
    let mut margins = [None; 2];
    let mut width = [0_f64; 2];
    let mut first = [f64::INFINITY; 2];
    let mut last = [f64::NEG_INFINITY; 2];
    let mut paired = 0;
    for row in rows {
        let mut present = [false; 2];
        for r in &row.cells {
            let s = usize::from(r.left >= x);
            if with_notes {
                // One stable margin on each side of a wide, empty gutter.
                if present[s]
                    || (r.left - *margins[s].get_or_insert(r.left)).abs() > h
                    || (r.left - x).abs().min((r.right - x).abs()) < h
                {
                    return false;
                }
                if r.width() >= 4. * r.height()
                    && r.text
                        .chars()
                        .filter(|c| c.is_alphabetic())
                        .nth(5)
                        .is_some()
                {
                    text[s] += 1;
                }
            }
            if present[s] {
                continue;
            }
            present[s] = true;
            count[s] += 1;
            // Each column can sit slightly above or below the shared baseline.
            first[s] = first[s].min(r.y());
            last[s] = last[s].max(r.y());
            width[s] = width[s].max(r.width());
            if r.width() >= 7. * r.height() && r.text.chars().take(10).count() >= 10 {
                long[s] += 1;
            }
        }
        paired += usize::from(present == [true, true]);
    }
    // Require simultaneous, sustained paragraphs. Sparse lists, timestamps
    // next to log messages and alternating chat bubbles stay chronological.
    let span = [last[0] - first[0], last[1] - first[1]];
    let overlap = last[0].min(last[1]) - first[0].max(first[1]);
    if with_notes {
        // Independent wrapping gives both shared and unpaired baselines.
        // Keep aligned fields and alternating messages in their row order.
        let wide = usize::from(width[1] > width[0]);
        return paired >= 2
            && overlap >= 0.55 * span[0].min(span[1])
            && width[1 - wide] < 0.65 * width[wide]
            && long[wide] * 2 >= count[wide]
            && (0..2).all(|s| {
                count[s] >= 6
                    && count[s] >= paired + 2
                    && text[s] * 2 >= count[s]
                    // Allow baseline jitter once across the whole passage.
                    && span[s] <= h * (2. * (count[s] - 1) as f64 + BASELINE_TOLERANCE)
            });
    }
    (0..2).all(|s| {
        count[s] >= 4
            && long[s] >= 3
            && long[s] * 2 >= count[s]
            && span[s] <= 2.3 * h * (count[s] - 1) as f64
    }) && overlap >= span[0].min(span[1]) * 0.55
        && width[0].min(width[1]) >= 0.5 * width[0].max(width[1])
        && (paired >= 2 || span[0].max(span[1]) <= 1.65 * h * (count[0].max(count[1]) - 1) as f64)
}

/// A centered action can share a baseline with a tall heading or sit on a
/// separate baseline. Require overlap with both lines plus space around the
/// group, so unrelated adjacent labels keep their normal reading order.
fn action_heading<'a>(rows: &[Row<'a>], h: f64) -> Option<([&'a Region; 3], usize)> {
    let (title, action, description, count) = match (
        rows.first()?.cells.as_slice(),
        rows.get(1)?.cells.as_slice(),
    ) {
        ([title, action], [description]) => (*title, *action, *description, 2),
        ([title], [action]) => {
            let [description] = rows.get(2)?.cells.as_slice() else {
                return None;
            };
            (*title, *action, *description, 3)
        }
        _ => return None,
    };
    (title.left < description.right
        && description.left < title.right
        && action.left > title.right.max(description.right) + 2. * h
        && action.top < title.bottom
        && action.bottom > description.top
        && rows
            .get(count)
            .is_none_or(|r| r.y - description.y() > 2. * h))
    .then_some(([title, description, action], count))
}

/// A short masthead can contain a heading and a caption on the left and
/// two lines of metadata on the right. Require a distinct title size and a
/// wide gap so ordinary label/value pairs keep their row order.
fn masthead<'a>(rows: &[Row<'a>], h: f64) -> Option<[&'a Region; 4]> {
    let mut cells = rows.iter().flat_map(|r| r.cells.iter().copied());
    let mut boxes = [cells.next()?, cells.next()?, cells.next()?, cells.next()?];
    if cells.next().is_some() {
        return None;
    }
    boxes.sort_by(|a, b| a.left.total_cmp(&b.left));
    for pair in boxes.as_chunks_mut::<2>().0 {
        pair.sort_by(|a, b| a.y().total_cmp(&b.y()));
        // A tall title moves the centers apart even with a normal gap.
        let extra =
            (pair[0].height().midpoint(pair[1].height()) - h).clamp(0., BASELINE_TOLERANCE * h);
        if distance(pair[0], pair[1]) > h
            || !(0.8 * h..=2.5 * h + extra).contains(&(pair[1].y() - pair[0].y()))
        {
            return None;
        }
    }
    let [a, b, c, d] = boxes;
    (c.left.min(d.left) - a.right.max(b.right) > 3. * h
        && a.y().max(c.y()) < b.y().min(d.y())
        && a.height().max(b.height()) > 1.35 * h.max(a.height().min(b.height())))
    .then_some(boxes)
}

fn block(rows: &[Row], h: f64, out: &mut Output) {
    // A dense table can make the page-wide median too small for adjacent
    // prose. Estimate line spacing here with a single vote per baseline.
    if rows.len() < 2 {
        out.lines(rows, |_| true);
        return;
    }
    let mut heights: Vec<_> = rows
        .iter()
        .map(|row| row.cells.iter().map(|r| r.height()).fold(0., f64::max))
        .collect();
    // The lower median avoids using a single large title as the line height.
    let median = heights
        .select_nth_unstable_by((rows.len() - 1) / 2, f64::total_cmp)
        .1;
    let line_height = h.max(*median);
    if let Some(heading) = masthead(rows, line_height) {
        for cell in heading {
            out.line(cell);
        }
        return;
    }
    if rows.len() >= 4 {
        let mut gaps = gutters(rows, h);
        for &x in &gaps {
            if rows
                .split(|row| spans(row, x))
                .any(|part| prose(part, x, line_height).is_some())
            {
                for section in rows.split_inclusive(|row| spans(row, x)) {
                    let end = section.len() - usize::from(spans(&section[section.len() - 1], x));
                    let (part, spanning) = section.split_at(end);
                    if let Some(body) = prose(part, x, line_height) {
                        out.lines(&part[..body.start], |_| true);
                        out.lines(&part[body.clone()], |r| r.right <= x);
                        out.lines(&part[body.clone()], |r| r.left >= x);
                        out.lines(&part[body.end..], |_| true);
                    } else {
                        out.lines(part, |_| true);
                    }
                    out.lines(spanning, |_| true);
                }
                return;
            }
        }
        gaps.sort_by(|a, b| b.total_cmp(a));
        for x in gaps.into_iter().chain([f64::NEG_INFINITY]) {
            if cards(rows, x, h, out) {
                return;
            }
        }
    }
    out.lines(rows, |_| true);
}

/// A grid of stacked cards has two levels of spacing: close label/detail
/// pairs, then larger gaps between card rows. Read the independent sidebar
/// first. Small detached icons are preserved but do not vote on the grid.
fn cards(rows: &[Row], x: f64, h: f64, out: &mut Output) -> bool {
    let mut pairs = Vec::new();
    let mut prior: Option<(usize, f64, f64, f64)> = None;
    for (i, row) in rows.iter().enumerate() {
        let mut cells = row
            .cells
            .iter()
            .copied()
            .filter(|r| r.left >= x && r.width() > 1.3 * r.height());
        let Some(a) = cells.next() else { continue };
        if let Some(b) = cells.next()
            && cells.next().is_none()
            && b.left - a.right > 2. * h
        {
            if let Some((j, y, left, right)) = prior.take()
                && row.y - y < 2.6 * h
                && (a.left - left).abs() < h
                && (b.left - right).abs() < h
            {
                pairs.push((j, i, left, a.right.midpoint(b.left)));
                continue;
            }
            prior = Some((i, row.y, a.left, b.left));
        } else {
            prior = None;
        }
    }
    if pairs.len() < 2
        || pairs
            .windows(2)
            .any(|p| rows[p[1].0].y - rows[p[0].1].y < 2.8 * h)
    {
        return false;
    }
    // A toolbar can have controls on both sides of the sidebar gutter. A
    // separate row whose right-side content starts well beyond the first
    // card is part of the page header. Keep aligned pane headings in place.
    let (first, _, column, _) = pairs[0];
    let mut start = rows[..first]
        .iter()
        .enumerate()
        .rposition(|(i, row)| {
            spans(row, x)
                || (row.cells[0].right <= x
                    && rows[i + 1].y - row.y > 2. * h
                    && row
                        .cells
                        .iter()
                        .find(|r| r.left >= x)
                        .is_some_and(|r| r.left > column + 1.5 * h))
        })
        .map_or(0, |i| i + 1);
    if rows[start..].iter().any(|row| spans(row, x)) {
        return false;
    }
    out.lines(&rows[..start], |_| true);
    out.lines(&rows[start..], |r| r.right <= x);
    for (i, j, _, mid) in pairs {
        out.lines(&rows[start..i], |r| r.left >= x);
        out.lines(&rows[i..=j], |r| r.left >= x && r.left < mid);
        out.lines(&rows[i..=j], |r| r.left >= mid);
        start = j + 1;
    }
    out.lines(&rows[start..], |r| r.left >= x);
    true
}

#[cfg(test)]
mod tests;
