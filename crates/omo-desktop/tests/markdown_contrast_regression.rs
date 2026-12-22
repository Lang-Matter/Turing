use omo_desktop::contrast::{
    contrast_ratio, dark_tokens, light_tokens, tokens, PalTokens, WCAG_AA_NON_TEXT_CONTRAST,
    WCAG_AA_TEXT_CONTRAST,
};
use omo_desktop::markdown::{
    fence_close, fence_open, parse_inline, parse_markdown, parse_markdown_elements, ColumnAlign,
    InlineSpan, MdBlock, MdElement, MdTable,
};

fn inline_text(spans: &[InlineSpan]) -> String {
    spans
        .iter()
        .map(|span| match span {
            InlineSpan::Plain(s)
            | InlineSpan::Code(s)
            | InlineSpan::Bold(s)
            | InlineSpan::Italic(s) => s.as_str(),
        })
        .collect()
}

fn has_raw_backtick(spans: &[InlineSpan]) -> bool {
    spans.iter().any(|span| match span {
        InlineSpan::Plain(s)
        | InlineSpan::Code(s)
        | InlineSpan::Bold(s)
        | InlineSpan::Italic(s) => s.contains('`'),
    })
}

#[test]
fn gfm_table_emits_headers_alignments_and_cells_with_escaped_pipes() {
    let src = "\
| Name | Value |
|:-----|------:|
| a | 1 |
| b \\| c | 2 |
| short |
";
    let blocks = parse_markdown_elements(src);
    assert_eq!(
        blocks,
        vec![MdElement::Table(MdTable {
            headers: vec!["Name".into(), "Value".into()],
            alignments: vec![ColumnAlign::Left, ColumnAlign::Right],
            rows: vec![
                vec!["a".into(), "1".into()],
                vec!["b | c".into(), "2".into()],
                vec!["short".into(), String::new()],
            ],
        })]
    );
}

#[test]
fn table_is_not_emitted_when_delimiter_width_mismatches() {
    let blocks = parse_markdown_elements("| a | b |\n|---|\n");
    assert!(!blocks.iter().any(|b| matches!(b, MdElement::Table(_))));
}

#[test]
fn tables_inside_fenced_code_are_not_parsed_as_tables() {
    let blocks = parse_markdown("```md\n| a | b |\n|---|---|\n| 1 | 2 |\n```\n");
    assert_eq!(
        blocks,
        vec![MdBlock::CodeBlock {
            lang: "md".into(),
            code: "| a | b |\n|---|---|\n| 1 | 2 |".into(),
        }]
    );
}

#[test]
fn literal_think_close_in_code_fence_and_backticks_stays_inside_think_block() {
    let src = "\
<think>
before
```
</think>
```
inline `</think>` literal
</think>
after";
    let blocks = parse_markdown(src);
    assert_eq!(blocks.len(), 2);
    match &blocks[0] {
        MdBlock::ThinkBlock { content, closed } => {
            assert!(closed);
            assert!(content.contains("before"));
            assert!(content.contains("```\n</think>\n```"));
            assert!(content.contains("inline `</think>` literal"));
        }
        other => panic!("expected ThinkBlock, got {other:?}"),
    }
    assert_eq!(blocks[1], MdBlock::Paragraph { text: "after".into() });
}

#[test]
fn bold_containing_code_span_does_not_leak_raw_backticks() {
    let spans = parse_inline("**bold `cmd` tail**");
    assert!(!has_raw_backtick(&spans));
    assert!(spans.contains(&InlineSpan::Code("cmd".into())));
    assert!(spans.contains(&InlineSpan::Bold("bold ".into())));
    assert!(spans.contains(&InlineSpan::Bold(" tail".into())));
    assert_eq!(inline_text(&spans), "bold cmd tail");

    let only_code = parse_inline("**`only`**");
    assert_eq!(only_code, vec![InlineSpan::Code("only".into())]);
}

#[test]
fn nested_list_items_preserve_indentation() {
    let src = "- root\n  - child\n    - grand\n  1. ordered child";
    let blocks = parse_markdown(src);
    assert_eq!(
        blocks,
        vec![
            MdBlock::Bullet { text: "root".into() },
            MdBlock::Bullet { text: "  child".into() },
            MdBlock::Bullet { text: "    grand".into() },
            MdBlock::OrderedItem {
                number: "1.".into(),
                text: "  ordered child".into(),
            },
        ]
    );
}

#[test]
fn raw_markdown_links_emit_label_and_url_without_brackets() {
    let spans = parse_inline("see [docs](https://example.com/a) now");
    let rendered = inline_text(&spans);
    assert_eq!(rendered, "see docs (https://example.com/a) now");
    assert!(!rendered.contains('['));
    assert!(!rendered.contains(']'));
}

#[test]
fn tilde_fences_parse_and_close_with_matching_length() {
    assert_eq!(fence_open("~~~rust"), Some((3, "rust".into())));
    assert!(fence_close("~~~", 3));
    assert!(fence_close("~~~~", 3));
    assert!(!fence_close("~~~", 4));

    let blocks = parse_markdown("~~~md\n</think>\n~~~\nafter");
    assert_eq!(
        blocks,
        vec![
            MdBlock::CodeBlock {
                lang: "md".into(),
                code: "</think>".into(),
            },
            MdBlock::Paragraph { text: "after".into() },
        ]
    );

    let mixed = parse_markdown("```md\n~~~\n```");
    assert_eq!(
        mixed,
        vec![MdBlock::CodeBlock {
            lang: "md".into(),
            code: "~~~".into(),
        }]
    );
}

#[test]
fn headings_levels_four_through_six_and_horizontal_rules_parse() {
    let src = "#### Four\n##### Five\n###### Six\n---\n***\n___";
    let blocks = parse_markdown_elements(src);
    assert_eq!(
        blocks,
        vec![
            MdElement::Block(MdBlock::Heading { level: 4, text: "Four".into() }),
            MdElement::Block(MdBlock::Heading { level: 5, text: "Five".into() }),
            MdElement::Block(MdBlock::Heading { level: 6, text: "Six".into() }),
            MdElement::HorizontalRule,
            MdElement::HorizontalRule,
            MdElement::HorizontalRule,
        ]
    );
}

#[test]
fn inline_parser_handles_multibyte_utf8_around_markers() {
    let spans = parse_inline("こんにちは **世界** と `🔥` と *斜体* [リンク](https://例.jp)");
    assert!(spans.contains(&InlineSpan::Bold("世界".into())));
    assert!(spans.contains(&InlineSpan::Code("🔥".into())));
    assert!(spans.contains(&InlineSpan::Italic("斜体".into())));
    assert_eq!(
        inline_text(&spans),
        "こんにちは 世界 と 🔥 と 斜体 リンク (https://例.jp)"
    );
    assert!(!has_raw_backtick(&spans));
}

const THEMES: [(&str, PalTokens); 2] = [("light", light_tokens()), ("dark", dark_tokens())];

#[test]
fn contrast_all_text_tokens_pass_wcag_aa_on_every_surface_in_both_themes() {
    for (theme_name, t) in THEMES {
        assert_eq!(tokens(theme_name), t);
        let surfaces = [
            ("page", t.page),
            ("panel", t.panel),
            ("panel_hover", t.panel_hover),
            ("card", t.card),
            ("user_bubble", t.user_bubble),
            ("code_bg", t.code_bg),
        ];
        let foregrounds = [
            ("text", t.text),
            ("text_base", t.text_base),
            ("text_weak", t.text_weak),
            ("text_weaker", t.text_weaker),
            ("accent", t.accent),
            ("success", t.success),
            ("warning", t.warning),
            ("danger", t.danger),
            ("info", t.info),
        ];
        for (fg_name, fg) in foregrounds {
            for (surface_name, bg) in surfaces {
                let ratio = contrast_ratio(fg, bg);
                assert!(
                    ratio >= WCAG_AA_TEXT_CONTRAST,
                    "{theme_name}: {fg_name} on {surface_name} = {ratio:.2}:1 (<{WCAG_AA_TEXT_CONTRAST}:1)"
                );
            }
        }
        let selected_foregrounds = [
            ("text", t.text),
            ("text_base", t.text_base),
            ("text_weak", t.text_weak),
            ("accent", t.accent),
            ("success", t.success),
            ("warning", t.warning),
            ("danger", t.danger),
            ("info", t.info),
        ];
        for (surface_name, bg) in [
            ("selected", t.selected),
            ("inline_code_bg", t.inline_code_bg),
        ] {
            for (fg_name, fg) in selected_foregrounds {
                let ratio = contrast_ratio(fg, bg);
                assert!(
                    ratio >= WCAG_AA_TEXT_CONTRAST,
                    "{theme_name}: {fg_name} on {surface_name} = {ratio:.2}:1 (<{WCAG_AA_TEXT_CONTRAST}:1)"
                );
            }
        }
    }
}

#[test]
fn contrast_chip_fg_and_icon_pass_aa_in_both_themes() {
    for (theme_name, t) in THEMES {
        let chip = contrast_ratio(t.chip_fg, t.accent);
        assert!(
            chip >= WCAG_AA_TEXT_CONTRAST,
            "{theme_name}: chip_fg on accent = {chip:.2}:1"
        );
        let icon = contrast_ratio(t.icon, t.panel);
        assert!(
            icon >= WCAG_AA_NON_TEXT_CONTRAST,
            "{theme_name}: icon on panel = {icon:.2}:1"
        );
    }
}

#[test]
fn contrast_issue_71_dark_chip_fg_passes_on_accent() {
    let d = dark_tokens();
    assert_ne!(d.chip_fg, 0xededed);
    let ratio = contrast_ratio(d.chip_fg, d.accent);
    assert!(ratio >= WCAG_AA_TEXT_CONTRAST, "dark chip_fg on accent = {ratio:.2}:1");
}
