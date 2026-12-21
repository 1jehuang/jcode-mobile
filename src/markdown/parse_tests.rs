use super::parse::*;
use pulldown_cmark::Alignment;

fn text(block: &Block) -> &str {
    &block.inline().unwrap().text
}

#[test]
fn headings_breaks_rules_and_issue_numbers_are_distinct() {
    let blocks = parse_markdown(
        "# Title ###\r\n\r\n#123 is not a heading\ncontinued  \nnext\\\nlast<br />end\n\nSubtitle\n---\n\n***\n\n\\# literal\n\n3.5 GiB",
    ).0;
    assert_eq!(blocks.len(), 6);
    assert!(matches!(blocks[0].kind, Kind::Heading(1, _)));
    assert_eq!(text(&blocks[0]), "Title");
    assert_eq!(
        text(&blocks[1]),
        "#123 is not a heading continued\nnext\nlast\nend"
    );
    assert!(matches!(blocks[2].kind, Kind::Heading(2, _)));
    assert!(matches!(blocks[3].kind, Kind::Rule));
    assert_eq!(text(&blocks[4]), "# literal");
    assert_eq!(text(&blocks[5]), "3.5 GiB");
    assert!(parse_markdown("\r\n   \n").0.is_empty());
}

#[test]
fn lists_keep_their_continuations_and_quote_context() {
    let blocks = parse_markdown(
        "9) outer\n   still outer\n   - [x] **done**\n   - [ ] pending\n10) next\n\n    more text\n\n> **quoted**\n> continues\n>\n> > nested\n\n+ back",
    ).0;
    assert_eq!(blocks.len(), 8, "{blocks:?}");
    assert_eq!(text(&blocks[0]), "outer still outer");
    assert_eq!(blocks[0].marker, Some(Marker::Number(9)));
    assert_eq!(blocks[1].marker, Some(Marker::Task(true)));
    assert_eq!(text(&blocks[1]), "done");
    assert_eq!(blocks[1].depth, 2);
    assert_eq!(blocks[2].marker, Some(Marker::Task(false)));
    assert_eq!(blocks[3].marker, Some(Marker::Number(10)));
    assert_eq!(blocks[4].marker, None);
    assert_eq!(blocks[4].depth, 1);
    assert_eq!((blocks[5].quote, text(&blocks[5])), (1, "quoted continues"));
    assert_eq!(blocks[6].quote, 2);
    assert_eq!(blocks[7].marker, Some(Marker::Bullet));
    assert_eq!(blocks[7].quote, 0);
    let deep = (0..20)
        .map(|n| format!("{}- entry\n", "  ".repeat(n)))
        .collect::<String>();
    let items = parse_markdown(&deep).0;
    assert_eq!(items.len(), 20);
    assert_eq!(items.last().unwrap().depth, 5);
}

#[test]
fn literal_fences_respect_length_info_and_unfinished_streams() {
    let blocks = parse_markdown(
        "````rust extra\n  **raw**\n```\n````\n\n    literal *code*\n\n~~~sh\n  foo\n\n  bar\n",
    )
    .0;
    assert_eq!(blocks.len(), 3);
    for (block, (expected_language, expected_body)) in blocks.iter().zip([
        ("rust", "  **raw**\n```"),
        ("", "literal *code*"),
        ("sh", "  foo\n\n  bar"),
    ]) {
        let Kind::Code {
            language,
            body,
            diagram: false,
        } = &block.kind
        else {
            panic!("{block:?}")
        };
        assert_eq!(language.as_ref(), expected_language);
        assert_eq!(body.as_ref(), expected_body);
    }
}

#[test]
fn mermaid_requires_a_real_closing_fence_not_a_stream_prefix() {
    for src in [
        "```mermaid\ngraph TD; A-->B\n```",
        "~~~Mermaid info\r\ngraph TD; A-->B\r\n~~~~   \r\n",
        "> ```mermaid\n> graph TD; A-->B\n> ```\n",
        "- ```MERMAID\n  graph TD; A-->B\n  ```\n",
    ] {
        let doc = parse_markdown(src);
        assert!(
            matches!(&doc.0[0].kind, Kind::Code { body, diagram: true, .. }
            if body.as_ref() == "graph TD; A-->B"),
            "{doc:?}"
        );
    }
    for src in [
        "```mermaid\ngraph TD; A-->B",
        "```mermaid\ngraph TD; A-->B\n%% ```\n",
        "```mermaid\ngraph TD; A-->B\n``",
        "````mermaid\ngraph TD; A-->B\n```\n",
        "```mermaid\ngraph TD; A-->B\n~~~\n",
        "```mermaidx\ngraph TD; A-->B\n```",
        "```mermaid\ngraph TD; A[日本語]\n```",
        "    graph TD; A-->B\n",
    ] {
        let doc = parse_markdown(src);
        assert!(
            matches!(&doc.0[0].kind, Kind::Code { diagram: false, .. }),
            "{doc:?}"
        );
    }
}

#[test]
fn rich_table_cells_retain_empty_columns_escapes_and_alignment() {
    let parsed = parse_markdown(
        "| Name | Count | Side |\n| :--- | ---: | :---: |\n| **A** \\| B | `2` | ~old~ |\n| 中<br>🦀 | 1 |\n\nnext",
    );
    let Kind::Table(t) = &parsed.0[0].kind else {
        panic!("{parsed:?}")
    };
    assert_eq!(
        t.columns.iter().map(|c| c.align).collect::<Vec<_>>(),
        [Alignment::Left, Alignment::Right, Alignment::Center]
    );
    assert_eq!(t.cells.len(), 9);
    assert_eq!(t.cells[3].text.as_ref(), "A | B");
    assert!(t.cells[3].spans[0].1.bold);
    assert!(t.cells[4].spans[0].1.code);
    assert!(t.cells[5].spans[0].1.strike);
    assert_eq!(t.cells[6].text.as_ref(), "中\n🦀");
    assert!(t.cells[8].text.is_empty());
    assert_eq!(text(&parsed.0[1]), "next");
    assert!(matches!(
        parse_markdown("a | b\nnot a separator").0[0].kind,
        Kind::Paragraph(_)
    ));
}

#[test]
fn rich_references_and_explicit_autolinks_only_activate_web_targets() {
    let doc = parse_markdown(
        "[__é `x`__][guide], <https://example.org/page> and [bad](file:///x) [other](jcode://action) [unsafe](javascript:alert(1)) [hidden](https://a:b@example.org)\n\n[guide]: https://example.org/a_(b) \"Title\"",
    );
    let line = doc.0[0].inline().unwrap();
    assert_eq!(line.links.len(), 2);
    assert_eq!(line.links[0].1.as_ref(), "https://example.org/a_(b)");
    assert_eq!(&line.text[line.links[0].0.clone()], "é x");
    assert_eq!(
        &line.text[line.links[1].0.clone()],
        "https://example.org/page"
    );
    assert!(line.spans[0].1.bold && line.spans[0].1.link);
    assert!(line.spans[1].1.bold && line.spans[1].1.link && line.spans[1].1.code);
    assert_eq!(
        line.text.as_ref(),
        "é x, https://example.org/page and bad other unsafe hidden"
    );
}

#[test]
fn image_text_does_not_leak_destinations_or_create_active_links() {
    let parsed = parse_markdown(
        "![**Mountain**  lake\nat sunset](https://example.org/picture)\n![](a.png \"Second\")\n\nSee ![the map](local.png) and `![code](x)`.",
    );
    assert_eq!(parsed.0.len(), 3);
    assert_eq!(
        parsed.0[0].kind,
        Kind::Image("Mountain lake at sunset".into())
    );
    assert_eq!(parsed.0[1].kind, Kind::Image("Second".into()));
    assert_eq!(text(&parsed.0[2]), "See the map and ![code](x).");
    assert!(parsed.0[2].inline().unwrap().links.is_empty());
}

#[test]
fn sparse_tables_stay_readable_without_a_widget_per_padded_cell() {
    let table = format!(
        "{}|\n{}|\n{}",
        "|h".repeat(512),
        "|---".repeat(512),
        "|x|\n".repeat(512)
    );
    let doc = parse_markdown(&format!("{table}\n**Next**"));
    assert_eq!(doc.0.len(), 2);
    let Kind::Code { body, .. } = &doc.0[0].kind else {
        panic!("expected scrollable source")
    };
    assert_eq!(body.as_ref(), table.trim_end());
    assert_eq!(text(&doc.0[1]), "Next");
    assert!(doc.bytes() < 12_000);
    let labels =
        parse_markdown("[](https://example.org/private/path) and [![](pic)](https://example.com)");
    assert_eq!(text(&labels.0[0]), "example.org and example.com");
    assert_eq!(labels.0[0].inline().unwrap().links.len(), 2);
}

#[test]
fn streaming_and_mixed_markup_never_duplicate_or_split_shaped_bytes() {
    fn check(source: &str) {
        let parsed = parse_markdown(source);
        let check_line = |line: &ParsedInline| {
            let mut last = 0;
            for (range, _) in &line.spans {
                assert!(range.start >= last && !range.is_empty());
                assert!(line.text.get(range.clone()).is_some());
                last = range.end;
            }
            for (range, _) in &line.links {
                assert!(line.text.get(range.clone()).is_some() && !range.is_empty());
            }
        };
        for block in parsed.0 {
            if let Some(text) = block.inline() {
                check_line(text);
            }
            if let Kind::Table(table) = block.kind {
                assert!(!table.columns.is_empty());
                assert_eq!(table.cells.len() % table.columns.len(), 0);
                table.cells.iter().for_each(check_line);
            }
        }
    }
    let source = "# _Résumé_\n\n- [ ] [_**hello**_ `é`](https://example.org/link)\n\n> quote\n\n| title | 🌈 |\n|:---|---:|\n|**a**|~b~|\n\n![alt](x)\n\n~~~rs\nfn f() {}\n~~~";
    for (end, _) in source.char_indices() {
        check(&source[..end]);
    }
    let tokens = [
        "a",
        "é",
        "中",
        "🦀",
        "*",
        "**",
        "_",
        "`",
        "``",
        "\\",
        " ",
        "\n",
        "~",
        "|",
        ">",
        "[",
        "]",
        "![a](x)",
        "<br>",
        "[a](https://example.org)",
        "- ",
    ];
    let mut seed = 0x431b782au64;
    for _ in 0..2000 {
        let mut source = String::new();
        for _ in 0..80 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            source.push_str(tokens[(seed >> 32) as usize % tokens.len()]);
        }
        check(&source);
    }
}
