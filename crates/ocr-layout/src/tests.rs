use super::*;

fn region(left: f64, top: f64, width: f64, text: impl Into<String>) -> Region {
    Region {
        left,
        top,
        right: left + width,
        bottom: top + 10.,
        text: text.into(),
    }
}

/// Test determinism with both the input order reversed and the image rescaled.
fn check(mut regions: Vec<Region>, expected: &str) {
    assert_eq!(render(regions.clone()), expected);
    regions.reverse();
    for r in &mut regions {
        r.left = r.left * 0.25 + 5.;
        r.right = r.right * 0.25 + 5.;
        r.top = r.top * 0.25 + 11.;
        r.bottom = r.bottom * 0.25 + 11.;
    }
    assert_eq!(render(regions), expected);
}

#[test]
fn drops_only_whitespace_boxes_and_keeps_exact_unicode() {
    assert_eq!(render(Vec::new()), "");
    check(
        vec![
            region(0., 50., 40., "🪴  二号\n记录"),
            region(0., 0., 25., "Cafe\u{301}"),
            region(0., 20., 20., " \t\n"),
        ],
        "Cafe\u{301}\n🪴  二号\n记录",
    );
}

#[test]
fn missing_geometry_preserves_platform_order() {
    for width in [0., -2., f64::NAN, f64::INFINITY] {
        assert_eq!(
            render(vec![
                region(50., 25., 20., "first"),
                region(0., 0., width, "second"),
            ]),
            "first\nsecond"
        );
    }
}

#[test]
fn baseline_tolerance_never_chains_into_the_next_row() {
    check(
        vec![
            region(90., 0., 20., "right"),
            region(45., 4., 20., "left"),
            region(0., 8., 20., "next"),
        ],
        "left\nright\nnext",
    );
}

#[test]
fn overlapping_tilted_lines_keep_vertical_order_even_if_the_left_margin_drifts() {
    check(
        vec![
            region(12., 0., 140., "First tilted line"),
            region(10., 4., 135., "Second tilted line"),
            region(8., 8., 130., "Third tilted line"),
        ],
        "First tilted line\nSecond tilted line\nThird tilted line",
    );
}

fn columns(top: f64, offset: f64, step: f64) -> (Vec<Region>, String) {
    let mut boxes = Vec::new();
    for (x, y, label) in [
        (0., top, "Left paragraph"),
        (172., top + offset, "右栏含多种文字的完整段落"),
    ] {
        for i in 0..5 {
            let w = if i == 4 { 53. } else { 140. };
            boxes.push(region(x, y + step * i as f64, w, format!("{label} {i}")));
        }
    }
    let order = boxes
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (boxes, order)
}

#[test]
fn parallel_and_staggered_paragraphs_read_down_each_column() {
    for offset in [0., 3., 7.] {
        let (boxes, order) = columns(10., offset, 14.);
        check(boxes, &order);
    }
}

#[test]
fn small_table_text_does_not_interleave_a_larger_heading_and_two_columns() {
    let (mut page, body) = columns(65., 2., 19.);
    let mut title = region(0., 21., 145., "Schedule");
    title.bottom += 9.;
    page.extend([
        region(0., 0., 78., "Announcement"),
        title,
        region(220., 4., 68., "Section"),
        region(220., 20., 65., "Version"),
    ]);
    let mut expected = format!("Announcement\nSchedule\nSection\nVersion\n{body}");
    for i in 0..7 {
        let fields = [format!("AB-{i}"), format!("{i}0"), format!("{i}.25")];
        expected.push('\n');
        expected.push_str(&fields.join("\t"));
        for (j, text) in fields.into_iter().enumerate() {
            let mut cell = region(j as f64 * 80., 192. + i as f64 * 12., 48., text);
            cell.bottom = cell.top + 6.;
            page.push(cell);
        }
    }
    check(page, &expected);
}

#[test]
fn notes_on_offset_baselines_follow_the_whole_article() {
    let mut page = Vec::new();
    for i in 0..16 {
        page.push(region(
            0.,
            13. * i as f64,
            155.,
            format!("A passage in the article {i}"),
        ));
    }
    for i in 0..10 {
        page.push(region(
            210.,
            4. + 20.3 * i as f64,
            55.,
            format!("Side note {i}"),
        ));
    }
    let expected = page
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    check(page, &expected);
}

#[test]
fn spanning_titles_restart_column_order_and_footer_stays_last() {
    let (mut page, first) = columns(17., 1., 14.);
    let (bottom, second) = columns(103., 4., 14.);
    page.extend(bottom);
    page.extend([
        region(0., 0., 300., "Page title"),
        region(4., 87., 297., "Another section"),
        region(0., 176., 280., "Footnotes"),
        region(0., 220., 28., "Source"),
        region(240., 220., 18., "12"),
    ]);
    check(
        page,
        &format!("Page title\n{first}\nAnother section\n{second}\nFootnotes\nSource\n12"),
    );
}

#[test]
fn separated_title_and_metadata_read_down_each_stack() {
    for offset in [0., 3., 6.] {
        for tall_first in [false, true] {
            let mut title = region(1., if tall_first { 0. } else { 13. }, 122., "Main title");
            title.bottom += 8.;
            let caption = region(0., if tall_first { 20. } else { 0. }, 70., "Edition");
            let boxes = vec![
                title,
                caption,
                region(210., offset, 72., "Reference"),
                region(211., 19. + offset / 2., 64., "Published"),
                region(0., 64., 280., "Start of the article"),
            ];
            let left = if tall_first {
                "Main title\nEdition"
            } else {
                "Edition\nMain title"
            };
            check(
                boxes,
                &format!("{left}\nReference\nPublished\nStart of the article"),
            );
        }
    }
}

#[test]
fn ordinary_two_row_labels_and_close_fields_keep_row_order() {
    for (right, height) in [(170., 10.), (56., 17.)] {
        let mut first = region(0., 0., 47., "One");
        first.bottom = height;
        check(
            vec![
                first,
                region(right, 3., 41., "A"),
                region(0., 19., 47., "Two"),
                region(right, 19., 47., "B"),
            ],
            "One\nA\nTwo\nB",
        );
    }
}

#[test]
fn detached_narrow_headings_frame_two_columns_then_a_table() {
    let (mut page, order) = columns(30., 0., 14.);
    page.extend([
        region(172., 4., 47., "Overview"),
        region(0., 114., 115., "Passenger summary"),
    ]);
    let mut lines = vec!["Overview".to_owned(), order, "Passenger summary".to_owned()];
    for (i, cells) in [
        ["Route", "Day", "Count"],
        ["North", "Mon", "12"],
        ["South", "Tue", "14"],
    ]
    .iter()
    .enumerate()
    {
        for (j, &text) in cells.iter().enumerate() {
            page.push(region(j as f64 * 120., 136. + i as f64 * 16., 48., text));
        }
        lines.push(cells.join("\t"));
    }
    check(page, &lines.join("\n"));
}

#[test]
fn closely_spaced_tails_in_a_longer_column_stay_with_their_text() {
    let (mut page, order) = columns(0., 0., 14.);
    page.extend([
        region(0., 70., 118., "This is another sentence"),
        region(0., 88., 56., "on the left."),
    ]);
    check(
        page,
        &order.replacen(
            "\n右栏",
            "\nThis is another sentence\non the left.\n右栏",
            1,
        ),
    );
}

#[test]
fn independently_wrapped_narrow_notes_stay_after_the_article_and_before_the_footer() {
    for (article, note) in [
        (
            "A continuous passage spanning several lines",
            "试做时请保留底稿。",
        ),
        ("这是一段带有解释和例子的连续长文。", "Set aside."),
    ] {
        let mut page = vec![region(0., 0., 165., "Chapter heading")];
        for i in 0..14 {
            page.push(region(
                i as f64 * 0.3,
                30. + i as f64 * 13.,
                150.,
                format!("{article} {i}"),
            ));
        }
        for i in 0..10 {
            let text = if i % 5 == 0 { "Notes" } else { note };
            page.push(region(
                198. + i as f64 * 0.3,
                43. + i as f64 * 16.,
                55.,
                format!("{text} {i}"),
            ));
        }
        page.extend([
            region(0., 229., 60., "Appendix"),
            region(0., 245., 72., "First field"),
            region(102., 245., 62., "Second field"),
            region(0., 262., 250., "A full-width reference"),
        ]);
        let expected = page
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        check(page, &expected);
    }
}

#[test]
fn successive_passages_with_only_two_shared_lines_stay_in_vertical_order() {
    let mut page = Vec::new();
    for i in 0..10 {
        page.push(region(
            0.,
            i as f64 * 14.,
            145.,
            format!("A full length sentence {i}"),
        ));
        page.push(region(
            198.,
            (i + 8) as f64 * 14.,
            59.,
            format!("Second part {i}"),
        ));
    }
    page.sort_by(|a, b| a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left)));
    let order = page
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    check(page, &order);
}

#[test]
fn timestamps_aligned_fields_and_drifting_labels_stay_with_their_rows() {
    for (offset, label, drift) in [
        (0., "Reviewed", 0.),
        (6., "12:20:15", 0.),
        (6., "Long label", 5.),
    ] {
        let mut page = Vec::new();
        for i in 0..12 {
            page.push(region(
                0.,
                i as f64 * 14.,
                143.,
                format!("A report for this date {i}"),
            ));
            page.push(region(
                195. + i as f64 * drift,
                i as f64 * 14. + if i < 6 { 0. } else { offset },
                56.,
                format!("{label} {i}"),
            ));
        }
        page.sort_by(|a, b| a.top.total_cmp(&b.top));
        let expected = page
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        check(page, &expected);
    }
}

#[test]
fn sparse_long_lines_keep_their_row_order() {
    let (boxes, _) = columns(0., 0., 30.);
    let lines = (0..5)
        .map(|i| format!("Left paragraph {i}\n右栏含多种文字的完整段落 {i}"))
        .collect::<Vec<_>>();
    check(boxes, &lines.join("\n"));
    let (staggered, _) = columns(0., 4., 24.);
    check(staggered, &lines.join("\n"));
}

#[test]
fn alternating_chat_messages_stay_in_time_order() {
    let boxes: Vec<_> = (0..16)
        .map(|i| {
            region(
                (i % 2) as f64 * 200.,
                i as f64 * 10.,
                125.,
                format!("A long message {i}"),
            )
        })
        .collect();
    let order = boxes
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    check(boxes, &order);
}

#[test]
fn short_labels_and_log_prefixes_do_not_make_two_paragraphs() {
    for (a, w, b) in [
        ("Key", 100., "Value"),
        (
            "10:10:15 INFO",
            72.,
            "Starting the test server on port 8888",
        ),
    ] {
        let mut boxes = Vec::new();
        for i in 0..6 {
            boxes.push(region(0., i as f64 * 14., w, a));
            boxes.push(region(160., i as f64 * 14., 205., b));
        }
        check(boxes, &vec![format!("{a}\n{b}"); 6].join("\n"));
    }
}

#[test]
fn compact_timestamped_records_keep_messages_and_status_on_the_same_line() {
    check(
        vec![
            region(0., 0., 90., "Monitoring"),
            region(0., 15., 68., "[07:20:07]"),
            region(93., 16., 42., "开始"),
            region(0., 30., 88., "07:20:08.019"),
            region(94., 31., 28., "PUT"),
            region(135., 29., 67., "/archive"),
            region(300., 30., 20., "202"),
            region(357., 30., 35., "9 ms"),
            region(0., 45., 182., "07:20:09  reading  file"),
            region(0., 60., 92., "07:20:10  "),
            region(105., 61., 60., "完成"),
            region(0., 75., 85., "Other labels"),
            region(103., 75., 42., "exit"),
        ],
        "Monitoring\n[07:20:07] 开始\n07:20:08.019 PUT /archive 202 9 ms\n07:20:09  reading  file\n07:20:10  完成\nOther labels\nexit",
    );
}

#[test]
fn dated_records_keep_their_content_but_stable_tables_take_priority() {
    let mut boxes = Vec::new();
    let dates = ["2020-05-08", "2020-05-09", "2020-05-10"];
    for (i, date) in dates.iter().enumerate() {
        let y = i as f64 * 16.;
        boxes.push(region(0., y, 58., *date));
        boxes.push(region(76., y, 30., "open"));
    }
    check(
        boxes.clone(),
        "2020-05-08 open\n2020-05-09 open\n2020-05-10 open",
    );
    for i in 0..3 {
        boxes.push(region(187., i as f64 * 16., 28., "100"));
    }
    check(
        boxes,
        "2020-05-08\topen\t100\n2020-05-09\topen\t100\n2020-05-10\topen\t100",
    );
}

#[test]
fn sparse_incomplete_or_interrupted_times_leave_independent_labels_alone() {
    for (times, step) in [
        (["08:00", "08:15", "08:30"], 16.),
        (["23:58:17", "25:77:08", "00:01:32"], 16.),
        (["08:30:00", "09:30:00", "10:30:00"], 29.),
        (["2016-11-03", "2016-11-04", "Details"], 16.),
    ] {
        let mut boxes = Vec::new();
        let mut expected = Vec::new();
        for (i, time) in times.into_iter().enumerate() {
            let y = i as f64 * step;
            boxes.push(region(0., y, 70., time));
            boxes.push(region(88., y, 34., "notes"));
            expected.extend([time, "notes"]);
        }
        check(boxes, &expected.join("\n"));
    }
}

#[test]
fn two_rows_and_sparse_or_touching_fragments_do_not_imply_a_table() {
    for (n, spacing, gap) in [(2, 15., 16.), (5, 60., 16.), (4, 15., 1.)] {
        let mut boxes = Vec::new();
        for i in 0..n {
            for (j, word) in ["one", "two", "three"].into_iter().enumerate() {
                boxes.push(region(
                    j as f64 * (gap + 20.),
                    spacing * i as f64,
                    20.,
                    word,
                ));
            }
        }
        check(boxes, &vec!["one\ntwo\nthree"; n].join("\n"));
    }
}

#[test]
fn aligned_tables_win_over_two_columns_of_long_text() {
    let (mut boxes, _) = columns(0., 0., 14.);
    let mut lines = Vec::new();
    for i in 0..5 {
        boxes.push(region(330., i as f64 * 14., 10., i.to_string()));
        lines.push(format!(
            "Left paragraph {i}\t右栏含多种文字的完整段落 {i}\t{i}"
        ));
    }
    check(boxes, &lines.join("\n"));
}

fn passages(cols: usize, top: f64, stagger: f64) -> (Vec<Region>, String) {
    let mut boxes = Vec::new();
    for i in 0..cols {
        let x = i as f64 * 160.;
        let y = top + (i % 3) as f64 * stagger;
        boxes.push(region(x, y, 48., format!("Part {i}")));
        for j in 1..=6 {
            let text = match j {
                3 => format!("12:00 Section {i}"),
                _ if i % 2 == 0 => format!("正文段落介绍具体操作 {i}/{j}"),
                _ => format!("A passage of continuous prose {i}/{j}"),
            };
            let width = if j == 3 { 65. } else { 128. };
            boxes.push(region(x + (j % 2) as f64, y + j as f64 * 14., width, text));
        }
    }
    let order = boxes
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (boxes, order)
}

#[test]
fn sustained_text_at_every_margin_reads_down_three_or_more_columns() {
    for cols in [3, 4, 6, 8] {
        for stagger in [0., 3., 6.] {
            let (boxes, order) = passages(cols, 0., stagger);
            check(boxes, &order);
        }
    }
}

#[test]
fn narrow_marginal_titles_and_a_spanning_section_break_stay_in_place() {
    let (mut boxes, first) = passages(3, 23., 1.);
    let (second, next) = passages(3, 141., 2.);
    boxes.extend(second);
    boxes.extend([
        region(160., 0., 46., "Edition"),
        region(0., 126., 412., "An independent section"),
        region(0., 252., 38., "Notes"),
        region(320., 252., 15., "17"),
    ]);
    check(
        boxes,
        &format!("Edition\n{first}\nAn independent section\n{next}\nNotes\n17"),
    );
}

#[test]
fn extra_lines_of_the_first_column_remain_with_their_passage() {
    let (mut boxes, order) = passages(3, 0., 0.);
    boxes.extend([
        region(0., 98., 121., "This passage continues"),
        region(0., 112., 127., "for two additional lines."),
    ]);
    let expected = order.replace(
        "\nPart 1",
        "\nThis passage continues\nfor two additional lines.\nPart 1",
    );
    check(boxes, &expected);
}

#[test]
fn times_amounts_and_descriptions_retain_their_table_columns() {
    // All five fields can be wide, even when time and cost include units.
    for (time, cost) in [
        ("13:45", "€12.50"),
        ("13:45 Checkpoint reached", "$17.20 amount pending"),
    ] {
        let fields = [
            time,
            "Origin terminal",
            "Destination terminal",
            "Payment reference",
            cost,
        ];
        let mut boxes = Vec::new();
        for row in 0..7 {
            for (col, &text) in fields.iter().enumerate() {
                boxes.push(region(col as f64 * 168., row as f64 * 14., 132., text));
            }
        }
        check(boxes, &vec![fields.join("\t"); 7].join("\n"));
    }
}

#[test]
fn a_schedule_sharing_the_passage_margins_still_reads_by_row() {
    let (mut boxes, first) = passages(3, 0., 0.);
    let mut lines = vec![first];
    for (i, fields) in [
        ["Time", "Journey", "Fare"],
        ["11:20", "Central station", "€12.00"],
        ["12:30", "Airport express", "€19.00"],
        ["13:45", "Harbour station", "€12.00"],
    ]
    .into_iter()
    .enumerate()
    {
        for (j, s) in fields.iter().enumerate() {
            boxes.push(region(
                j as f64 * 160.,
                107. + i as f64 * 15.,
                s.len() as f64 * 6.,
                *s,
            ));
        }
        lines.push(fields.join("\t"));
    }
    check(boxes, &lines.join("\n"));
}

#[test]
fn sparse_rows_of_long_fields_and_short_parallel_grids_still_use_tabs() {
    for (count, step) in [(7, 27.), (3, 14.)] {
        let mut boxes = Vec::new();
        let fields = ["Account status", "Department name", "Purchasing office"];
        for i in 0..count {
            for (j, &field) in fields.iter().enumerate() {
                boxes.push(region(j as f64 * 148., i as f64 * step, 116., field));
            }
        }
        check(boxes, &vec![fields.join("\t"); count].join("\n"));
    }
}

#[test]
fn a_missing_numeric_cell_keeps_subsequent_right_aligned_values_in_place() {
    let mut boxes = vec![region(0., 0., 250., "Statement")];
    for (i, row) in [
        ["Code", "Name", "Units", "Unit cost", "Total"],
        ["A1", "Product A", "20", "2.70", "54.00"],
        ["B5", "Product B", "", "12.25", "24.50"],
        ["C2", "Product C", "8", "11.10", "88.80"],
    ]
    .iter()
    .enumerate()
    {
        for (j, &s) in row.iter().enumerate() {
            if !s.is_empty() {
                let w = s.len() as f64 * 5.;
                let x = j as f64 * 64. + if j < 2 { 0. } else { 50. - w };
                boxes.push(region(x, 20. + i as f64 * 19. + (j % 2) as f64, w, s));
            }
        }
    }
    boxes.push(region(0., 100., 240., "Pay on receipt"));
    check(
        boxes,
        "Statement\nCode\tName\tUnits\tUnit cost\tTotal\nA1\tProduct A\t20\t2.70\t54.00\nB5\tProduct B\t\t12.25\t24.50\nC2\tProduct C\t8\t11.10\t88.80\nPay on receipt",
    );
}

#[test]
fn a_partial_middle_row_keeps_its_empty_column() {
    let mut boxes = Vec::new();
    for row in 0..3 {
        for col in 0..3 {
            if row != 1 || col != 1 {
                boxes.push(region(
                    col as f64 * 50.,
                    row as f64 * 15.,
                    20.,
                    format!("{row}{col}"),
                ));
            }
        }
    }
    check(boxes, "00\t01\t02\n10\t\t12\n20\t21\t22");
}

#[test]
fn sidebar_precedes_cards_and_each_title_keeps_its_description() {
    let mut boxes = vec![
        region(0., 0., 40., "Navigation"),
        region(0., 12., 48., "Edit"),
        region(0., 33., 60., "Preferences"),
        region(0., 48., 30., "Help"),
        region(0., 72., 35., "Exit"),
        region(105., 0., 55., "Options"),
    ];
    for (x, y, title, body) in [
        (105., 17., "A", "Alpha"),
        (215., 17., "B", "Bravo"),
        (105., 65., "C", "Charlie"),
        (215., 65., "D", "Delta"),
    ] {
        boxes.push(region(x, y, 35., title));
        boxes.push(region(x, y + 16., 54., body));
    }
    let panes = "Navigation\nEdit\nPreferences\nHelp\nExit\nOptions\nA\nAlpha\nB\nBravo\nC\nCharlie\nD\nDelta";
    check(boxes.clone(), panes);

    // The upper title crosses the sidebar gutter. The controls below it
    // occupy both columns, but belong to a single page-wide toolbar.
    for r in &mut boxes {
        r.top += 56.;
        r.bottom += 56.;
    }
    boxes.extend([
        region(0., 0., 275., "Workspace"),
        region(0., 28., 42., "Source"),
        region(53., 28., 32., "Local"),
        region(173., 28., 40., "Target"),
        region(240., 28., 30., "Cloud"),
    ]);
    check(
        boxes,
        &format!("Workspace\nSource\nLocal\nTarget\nCloud\n{panes}"),
    );
}

#[test]
fn a_centered_action_follows_the_whole_heading() {
    check(
        vec![
            region(0., 0., 40., "Heading"),
            region(230., 7., 55., "Select"),
            region(0., 14., 134., "Description"),
        ],
        "Heading\nDescription\nSelect",
    );
}

#[test]
fn a_tall_heading_can_share_a_baseline_with_its_centered_action() {
    let mut title = region(12., 27., 55., "Details");
    title.bottom = 47.;
    check(
        vec![
            region(0., 0., 32., "Account"),
            title,
            region(192., 32., 36., "Select"),
            region(28., 40., 93., "More information"),
            region(0., 70., 40., "Next group"),
        ],
        "Account\nDetails\nMore information\nSelect\nNext group",
    );
}

#[test]
fn ordinary_aligned_labels_stay_in_their_own_row() {
    check(
        vec![
            region(0., 0., 48., "Status"),
            region(192., 0., 40., "Ready"),
            region(0., 16., 69., "Last activity"),
        ],
        "Status\nReady\nLast activity",
    );
}

#[test]
fn a_large_sparse_page_keeps_every_region_once() {
    let mut boxes = Vec::new();
    let mut expected = Vec::new();
    for i in 0..20_000 {
        expected.push(i.to_string());
        boxes.push(region(
            (i % 83) as f64 * 40.,
            i as f64 * 15.,
            22.,
            i.to_string(),
        ));
    }
    check(boxes, &expected.join("\n"));
}

fn pairs(values: &[(&str, &str)]) -> Vec<Region> {
    values
        .iter()
        .enumerate()
        .flat_map(|(i, &(a, b))| {
            let y = i as f64 * 20.;
            [
                region((i % 2) as f64, y, if i == 0 { 35. } else { 95. }, a),
                region(135. + (i % 3) as f64, y + (i % 2) as f64, 55., b),
            ]
        })
        .collect()
}

#[test]
fn aligned_two_column_records_preserve_headers_and_surrounding_text() {
    for values in [
        [
            ("Command", "Keys"),
            ("Add a folder", "Alt+N"),
            ("Move up", "Alt + Up"),
            ("移除草稿", "Shift+Alt+Del"),
        ],
        [
            ("批次", "状态"),
            ("BX-15", "在途"),
            ("RX-06", "入库"),
            ("DB-12", "待查"),
        ],
        [
            ("Product", "Price"),
            ("Red ink", "£12.50"),
            ("Pen case", "£6.90"),
            ("Paper", "£0.45"),
        ],
    ] {
        let mut page = pairs(&values);
        page.extend([
            region(0., -25., 230., "Overview"),
            region(0., 80., 90., "Next"),
            region(135., 81., 40., "Topic"),
            region(0., 98., 250., "Further information"),
        ]);
        let rows = values
            .iter()
            .map(|(a, b)| format!("{a}\t{b}"))
            .collect::<Vec<_>>();
        check(
            page,
            &format!(
                "Overview\n{}\nNext\nTopic\nFurther information",
                rows.join("\n")
            ),
        );
    }
}

#[test]
fn paired_labels_glosses_chat_and_unheaded_lists_keep_independent_lines() {
    for values in [
        [
            ("Name", "State"),
            ("Preview", "On"),
            ("Clipboard", "Off"),
            ("Reading", "On"),
        ],
        [
            ("Word", "Usage"),
            ("open", "noun/verb"),
            ("light", "noun/adj"),
            ("clean", "verb/adj"),
        ],
        [
            ("Term", "Meaning"),
            ("instant", "short-lived"),
            ("quiet", "low-noise"),
            ("clear", "well-defined"),
        ],
        [
            ("Chat", "Time"),
            ("Hello", "12:33"),
            ("Meet soon", "13:45"),
            ("Sure", "14:00"),
        ],
        [
            ("View", "Shift+V"),
            ("Undo", "Shift+U"),
            ("Find", "Shift+F"),
            ("Copy", "Shift+C"),
        ],
        [
            ("Title", "Action"),
            ("Audio", "A+B"),
            ("Formats", "A+B"),
            ("Text", "A+B"),
        ],
        [("Notes", "Field"), ("A", "A+B"), ("B", "B-C"), ("C", "C/D")],
        [
            ("Section", "Total"),
            ("First", "+"),
            ("Second", "++"),
            ("Third", "+++"),
        ],
    ] {
        let expected = values
            .iter()
            .flat_map(|&(a, b)| [a, b])
            .collect::<Vec<_>>()
            .join("\n");
        check(pairs(&values), &expected);
    }
}

#[test]
fn sparse_drifting_or_broken_pairs_do_not_start_a_table() {
    let values = [
        ("Room", "Code"),
        ("Oak", "R-12"),
        ("Elm", "R-16"),
        ("Ash", "R-17"),
    ];
    for mode in 0..5 {
        let mut page = pairs(&values);
        match mode {
            0 => page.truncate(6),
            1 => {
                for r in &mut page {
                    r.top *= 2.;
                    r.bottom = r.top + 10.;
                }
            }
            2 => {
                page[5].left += 21.;
                page[5].right += 21.;
            }
            3 => {
                page[4].right = page[5].left - 2.;
            }
            _ => {
                for r in &mut page[4..6] {
                    r.top += 7.;
                    r.bottom += 7.;
                }
            }
        }
        let expected = page
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        check(page, &expected);
    }
}

#[test]
fn visible_grid_preserves_wrapped_descriptions_and_numbers() {
    let rows = vec![
        region(14., 15., 38., "项目"),
        region(110., 15., 51., "说明"),
        region(14., 35., 58., "纸笔"),
        region(110., 35., 103., "税后合计 42.70"),
        region(110., 47., 30., "元。"),
        region(14., 67., 60., "Camera"),
        region(110., 67., 90., "Lens check"),
        region(110., 79., 42., "only"),
        region(14., 99., 29., "D2"),
        region(110., 99., 52., "Ready"),
    ];
    let plain = render(rows.clone());
    assert!(!plain.contains('\t'));
    for bg in [0u8, 255] {
        let mut rgb = vec![bg; 240 * 130 * 3];
        for y in [10, 30, 62, 94, 114] {
            rgb[720 * y..720 * (y + 1)].fill(255 - bg);
        }
        // Horizontal stripes in a list provide no evidence for a column divider.
        assert_eq!(render_rgb(rows.clone(), 240, &rgb), plain);
        for row in rgb.as_chunks_mut::<720>().0 {
            row[300..303].fill(255 - bg);
        }
        assert_eq!(
            render_rgb(rows.clone(), 240, &rgb),
            "项目\t说明\n纸笔\t税后合计 42.70元。\nCamera\tLens check only\nD2\tReady"
        );
        assert_eq!(render_rgb(rows.clone(), 240, &rgb[..720 * 110]), plain);
        let mut missing = rows.clone();
        missing[3].text.clear();
        assert_eq!(render_rgb(missing.clone(), 240, &rgb), render(missing));
        let mut amount = rows.clone();
        amount[4].text = "-84.60".to_string();
        assert_eq!(render_rgb(amount.clone(), 240, &rgb), render(amount));
    }
}

#[test]
fn shaded_two_column_page_needs_an_unbroken_rule_for_every_description() {
    let mut rows = vec![
        region(20., 24., 32., "Item"),
        region(158., 24., 44., "Notes"),
        region(20., 45., 91., "First stop"),
        region(158., 45., 180., "Locate the trail"),
        region(158., 57., 64., "at dawn."),
        region(20., 77., 127., "Second research"),
        region(158., 77., 179., "Mark the original"),
        region(20., 89., 52., "site"),
        region(158., 89., 61., "location."),
        region(20., 109., 72., "Last check"),
        region(158., 109., 149., "Return by 17:30."),
    ];
    for r in &mut rows[..2] {
        r.bottom += 2.;
    }
    let mut rgb = vec![255; 360 * 140 * 3];
    let line = |y: usize| 1080 * y..1080 * (y + 1);
    for y in [20, 40, 72, 104, 124] {
        rgb[line(y)].fill(100);
    }
    for x in [32, 171] {
        rgb[1080 * 30 + 3 * x..1080 * 30 + 3 * x + 9].fill(10);
    }
    let plain = render(rows.clone());
    assert!(!plain.contains('\t'));
    assert_eq!(render_rgb(rows.clone(), 360, &rgb), plain);
    for y in 21..40 {
        if y != 30 {
            rgb[line(y)].fill(216);
        }
    }
    assert_eq!(
        render_rgb(rows.clone(), 360, &rgb),
        "Item\tNotes\nFirst stop\tLocate the trail at dawn.\nSecond research site\tMark the original location.\nLast check\tReturn by 17:30."
    );
    let mut amount = rows.clone();
    amount[4].text = "42.50".into();
    assert_eq!(render_rgb(amount.clone(), 360, &rgb), render(amount));
    // Two parallel lists can share a title color, but have a narrow gutter.
    rgb[1080 * 72 + 3 * 118..1080 * 72 + 3 * 126].fill(255);
    assert_eq!(render_rgb(rows, 360, &rgb), plain);
}
