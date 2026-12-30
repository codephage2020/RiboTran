//! Distinguish three or more parallel passages from rows of a table.
//! Individual baselines can line up at the start of a paragraph, then drift
//! apart. Look for sustained text at each margin before grouping rows.

use super::{BLOCK_GAP, Output, Region, Row, aligned, read_rows};

const MAX_COLUMNS: usize = 8;

fn body_line(r: &Region) -> bool {
    // Numeric fields may contain a long unit, date or payment label.
    // Preserve such lines within a passage, but let other lines establish it.
    let mut chars = r.text.chars().filter(|c| c.is_alphanumeric());
    r.width() >= 7. * r.height()
        && chars.next().is_some_and(char::is_alphabetic)
        && chars.filter(|c| c.is_alphabetic()).nth(7).is_some()
}

fn margins(rows: &[Row], h: f64) -> Vec<f64> {
    let mut lefts: Vec<_> = rows
        .iter()
        .flat_map(|row| &row.cells)
        .filter(|r| body_line(r))
        .map(|r| r.left)
        .collect();
    lefts.sort_unstable_by(f64::total_cmp);
    let mut rest = lefts.as_slice();
    let mut starts = Vec::new();
    while let Some(&left) = rest.first() {
        let count = rest.iter().take_while(|&&x| x - left <= h).count();
        if count >= 4 {
            starts.push(rest[count / 2]);
        }
        rest = &rest[count..];
    }
    starts
}

fn fits(row: &Row, starts: &[f64], h: f64) -> bool {
    let mut previous = None;
    for r in &row.cells {
        let Some(i) = starts.iter().position(|x| (x - r.left).abs() <= h) else {
            return false;
        };
        // A spanning heading, or an extra field in a narrow column, ends
        // this group. Never silently absorb a price or an ID into a passage.
        if previous == Some(i) || starts.get(i + 1).is_some_and(|x| r.right > x - 0.8 * h) {
            return false;
        }
        previous = Some(i);
    }
    true
}

fn passages(rows: &[Row], starts: &[f64], h: f64) -> bool {
    if rows.len() < 5 {
        return false;
    }
    let mut latest_start = f64::NEG_INFINITY;
    let mut earliest_end = f64::INFINITY;
    let mut longest_span = 0_f64;
    let mut previous_right = f64::NEG_INFINITY;
    for &x in starts {
        let mut count = 0;
        let mut long = 0;
        let mut first = f64::INFINITY;
        let mut last = f64::NEG_INFINITY;
        let mut right = f64::NEG_INFINITY;
        for r in rows
            .iter()
            .flat_map(|row| &row.cells)
            .filter(|r| (r.left - x).abs() <= h)
        {
            if r.left - previous_right < 0.8 * h {
                return false;
            }
            count += 1;
            long += usize::from(body_line(r));
            first = first.min(r.y());
            last = last.max(r.y());
            right = right.max(r.right);
        }
        let span = last - first;
        if count < 5 || long < 4 || long * 2 < count || span > 2.1 * h * (count - 1) as f64 {
            return false;
        }
        latest_start = latest_start.max(first);
        earliest_end = earliest_end.min(last);
        longest_span = longest_span.max(span);
        previous_right = right;
    }
    earliest_end - latest_start >= 0.6 * longest_span
}

/// Isolated lines above/below the shared baselines may be narrow headings or
/// footers wholly inside a column. Preserve them at their original height.
fn margin_row(edge: &Row, neighbor: &Row, columns: usize, h: f64) -> bool {
    let gap = (edge.y - neighbor.y).abs();
    (edge.cells.len() == 1 && gap >= 1.65 * h) || (edge.cells.len() < columns && gap > 2. * h)
}

// A table can start immediately below a passage using the same margins.
// Reserve consecutive rows with a recurring numeric field for the table
// reader. Single numbered headings inside a passage remain in that passage.
fn records(a: &Row, b: &Row, h: f64) -> bool {
    let numeric = |r: &Region| {
        r.text
            .chars()
            .find(|c| c.is_alphanumeric())
            .is_some_and(char::is_numeric)
    };
    a.cells.len() >= 3
        && aligned(a, b, h) >= 3
        && a.cells
            .iter()
            .zip(&b.cells)
            .any(|(x, y)| numeric(x) && numeric(y))
}

pub(super) fn render(rows: &[Row], h: f64, out: &mut Output) {
    let mut unread = 0;
    let mut top = 0;
    for boundary in 1..=rows.len() {
        let pair = boundary < rows.len() && records(&rows[boundary - 1], &rows[boundary], h);
        if !pair
            && boundary < rows.len()
            && rows[boundary].y - rows[boundary - 1].y <= BLOCK_GAP * h
        {
            continue;
        }
        let start = top;
        top = boundary + usize::from(pair);
        let mut end = boundary - usize::from(pair);
        if end < start + 5 {
            continue;
        }
        if pair
            && aligned(&rows[end - 1], &rows[end], h) >= 3
            && rows[end - 1].cells.iter().all(|r| !body_line(r))
        {
            end -= 1; // Keep the column labels with the table.
        }
        let starts = margins(&rows[start..end], h);
        if !(3..=MAX_COLUMNS).contains(&starts.len())
            || starts.windows(2).any(|x| x[1] - x[0] < 3. * h)
        {
            continue;
        }
        let mut first = start;
        for i in start..=end {
            if i < end && fits(&rows[i], &starts, h) {
                continue;
            }
            let mut last = i;
            while last > first + 1 && margin_row(&rows[first], &rows[first + 1], starts.len(), h) {
                first += 1;
            }
            while last > first + 1 && margin_row(&rows[last - 1], &rows[last - 2], starts.len(), h)
            {
                last -= 1;
            }
            let part = &rows[first..last];
            if passages(part, &starts, h) {
                read_rows(&rows[unread..first], h, out);
                for &x in &starts {
                    out.lines(part, |r| (r.left - x).abs() <= h);
                }
                unread = last;
            }
            first = i + 1;
        }
    }
    read_rows(&rows[unread..], h, out);
}
