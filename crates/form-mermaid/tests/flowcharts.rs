use form_mermaid::{MAX_INPUT, render};

#[test]
fn identical_to_checked_filter_including_after_collection() {
    for (source, expected) in [
        (
            include_str!("fixtures/retry.mmd"),
            include_str!("fixtures/retry.svg"),
        ),
        (
            include_str!("fixtures/build.mmd"),
            include_str!("fixtures/build.svg"),
        ),
        (
            include_str!("fixtures/labels.mmd"),
            include_str!("fixtures/labels.svg"),
        ),
    ] {
        let actual = String::from_utf8(render(source).unwrap()).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn labels_are_text_not_svg() {
    let svg = String::from_utf8(
        render("graph RL; A[\"<image href='bad'/> & ok\"] -->|\"a > b\"| B(Done)").unwrap(),
    )
    .unwrap();
    assert!(svg.contains("&lt;image") && svg.contains("&amp; ok"));
    assert!(svg.contains("a &gt; b"));
    assert!(!svg.contains("<image"));
}

#[test]
fn preserve_directions_links_and_parallel_edges() {
    let td = render("graph TD; A-->B").unwrap();
    assert_eq!(td, render("flowchart TB\r\nA --> B\r\n").unwrap());
    for direction in ["TB", "BT", "LR", "RL"] {
        let src = format!(
            "flowchart {direction}\nA((Start)) --> B{{Ok?}}\nB -- yes --> C([End])\nB -->|No| A\nB ==> C"
        );
        let svg = String::from_utf8(render(&src).unwrap()).unwrap();
        assert_eq!(svg.matches("data-edge=").count(), 4);
        assert_eq!(svg.matches("data-node=").count(), 3);
    }
}

#[test]
fn unsupported_or_incomplete_is_never_a_partial_image() {
    for src in [
        "",
        "graph TD",
        "graph TD; A-->B; B-->",
        "flowchart XX; A",
        "flowchart LR\nsubgraph X\nA\nend",
        "graph LR; A[日]",
        "sequenceDiagram\nA->>B: hi",
        "graph LR; A[open",
        "graph TD; A\nclick A href \"https://example.org\"",
    ] {
        assert_eq!(render(src), None, "{src}");
    }
    assert_eq!(
        render(&format!("graph LR; A\n%%{}", " ".repeat(MAX_INPUT))),
        None
    );
}
