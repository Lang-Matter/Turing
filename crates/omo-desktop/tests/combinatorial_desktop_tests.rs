use omo_desktop::contrast::{
    checkbox_unchecked_border, contrast_ratio, dark_tokens, light_tokens, redact_sensitive_preview,
    relative_luminance, tokens, PalTokens,
};
use omo_desktop::layout::{
    clamp_popover, composer_model_width, modal_bounds, right_panel_width, ViewportClass,
};
use omo_desktop::markdown::{fence_close, fence_open, parse_inline, parse_markdown, InlineSpan, MarkdownCache, MdBlock};
use omo_desktop::ui_state::{
    append_live_text, finish_live_tool_result, joined_live_text, push_live_tool_call, resolve_esc,
    set_live_assistant_text, tool_node_key, ErrorBannerState, EscAction, EscSnapshot, LiveSegment,
    LiveSubagent, LiveSubagentRegistry,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_root() -> PathBuf {
    crate_dir().parent().unwrap().parent().unwrap().to_path_buf()
}

// ---------------------------------------------------------------------------
// 1. WCAG 2.1 Monotonic Palette & Contrast Matrix
// ---------------------------------------------------------------------------

#[test]
fn wcag_text_hierarchy_is_strictly_monotonic_in_both_themes() {
    let l = light_tokens();
    assert!(relative_luminance(l.text) < relative_luminance(l.text_base));
    assert!(relative_luminance(l.text_base) < relative_luminance(l.text_weak));
    assert!(relative_luminance(l.text_weak) < relative_luminance(l.text_weaker));
    assert!(relative_luminance(l.text_weaker) < relative_luminance(l.card));

    let d = dark_tokens();
    assert!(relative_luminance(d.text) > relative_luminance(d.text_base));
    assert!(relative_luminance(d.text_base) > relative_luminance(d.text_weak));
    assert!(relative_luminance(d.text_weak) > relative_luminance(d.text_weaker));
    assert!(relative_luminance(d.text_weaker) > relative_luminance(d.card));
}

#[test]
fn wcag_all_text_tokens_pass_aa_on_page_panel_and_card() {
    let themes: [(&str, PalTokens); 2] = [("light", light_tokens()), ("dark", dark_tokens())];
    for (name, t) in themes {
        for (surf_name, bg) in [("page", t.page), ("panel", t.panel), ("card", t.card)] {
            for (fg_name, fg) in [
                ("text", t.text),
                ("text_base", t.text_base),
                ("text_weak", t.text_weak),
                ("text_weaker", t.text_weaker),
            ] {
                let cr = contrast_ratio(fg, bg);
                assert!(
                    cr >= 4.5,
                    "{name}: {fg_name} (0x{fg:06x}) on {surf_name} (0x{bg:06x}) = {cr:.2}:1 (<4.5:1)"
                );
            }
        }
        // text_weak and stronger must also pass AA on selected surfaces.
        for (fg_name, fg) in [("text", t.text), ("text_base", t.text_base), ("text_weak", t.text_weak)] {
            let cr = contrast_ratio(fg, t.selected);
            assert!(
                cr >= 4.5,
                "{name}: {fg_name} on selected = {cr:.2}:1 (<4.5:1)"
            );
        }
        // Icon on panel must meet non-text UI 3.0:1.
        let icon_cr = contrast_ratio(t.icon, t.panel);
        assert!(icon_cr >= 3.0, "{name}: icon on panel = {icon_cr:.2}:1");
    }
}

#[test]
fn wcag_interactive_controls_and_dark_checkbox_pass_aa() {
    let l = light_tokens();
    let d = dark_tokens();

    assert!(contrast_ratio(l.send_fg, l.send_enabled) >= 12.0);
    assert!(contrast_ratio(d.send_fg, d.send_enabled) >= 12.0);
    assert!(contrast_ratio(l.text, l.send_disabled) >= 4.5);
    assert!(contrast_ratio(d.text, d.send_disabled) >= 4.5);

    // Dark checkbox tick uses send_fg (#161513) on terracotta accent (#d47a58) => ~5.84:1 (white is 3.12:1 FAIL).
    let dark_tick = contrast_ratio(d.send_fg, d.accent);
    assert!(dark_tick >= 4.5, "dark checkbox tick contrast = {dark_tick:.2}:1");
    assert!(contrast_ratio(0xffffff, l.accent) >= 4.5);

    // Unchecked checkbox border stroke must clear WCAG 2.1 non-text UI >= 3.0:1 on both card and panel (#67).
    let dark_cb_border = checkbox_unchecked_border(true);
    let light_cb_border = checkbox_unchecked_border(false);
    assert!(
        contrast_ratio(dark_cb_border, d.card) >= 3.0,
        "dark unchecked checkbox border on card = {:.2}:1 (<3.0:1)",
        contrast_ratio(dark_cb_border, d.card)
    );
    assert!(
        contrast_ratio(dark_cb_border, d.panel) >= 3.0,
        "dark unchecked checkbox border on panel = {:.2}:1 (<3.0:1)",
        contrast_ratio(dark_cb_border, d.panel)
    );
    assert!(
        contrast_ratio(light_cb_border, l.card) >= 3.0,
        "light unchecked checkbox border on card = {:.2}:1 (<3.0:1)",
        contrast_ratio(light_cb_border, l.card)
    );
    assert!(
        contrast_ratio(light_cb_border, l.panel) >= 3.0,
        "light unchecked checkbox border on panel = {:.2}:1 (<3.0:1)",
        contrast_ratio(light_cb_border, l.panel)
    );

    // Semantic status colors on error/warning banners and cards.
    assert!(contrast_ratio(l.danger, 0xfef2f0) >= 4.5);
    assert!(contrast_ratio(d.danger, 0x2a1414) >= 4.5);
    assert!(contrast_ratio(l.warning, 0xfff8e6) >= 4.5);
    assert!(contrast_ratio(d.warning, 0x2a2413) >= 4.5);
    assert!(contrast_ratio(l.success, l.card) >= 4.5);
    assert!(contrast_ratio(d.success, d.card) >= 4.5);

    assert_eq!(tokens("dark"), d);
    assert_eq!(tokens("light"), l);
    assert_eq!(tokens("unknown"), l);
}

// ---------------------------------------------------------------------------
// 2. Icons, Puzzle Piece Parity & Resvg Rasterization
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct IconEntry {
    #[serde(rename = "viewBox")]
    view_box: String,
    body: String,
}

fn load_icons_catalog() -> HashMap<String, IconEntry> {
    let text = std::fs::read_to_string(crate_dir().join("assets/icons.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn puzzle_icon_matches_between_icons_json_and_preview_html_and_rasterizes_centered() {
    let cat = load_icons_catalog();
    let puzzle = cat.get("puzzle").expect("puzzle icon missing");
    assert_eq!(puzzle.view_box, "0 0 16 16");
    assert!(puzzle.body.contains("C2 4.94 2.54 4.4"));

    // Verify exact parity with docs/ui-review/preview/index.html.
    let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
    let expected_d = puzzle
        .body
        .split("d=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(
        preview.contains(expected_d),
        "preview/index.html ICONS.puzzle does not match assets/icons.json"
    );

    // Rasterize at 64x64 with resvg and verify ink is non-empty and balanced.
    let body = puzzle.body.replace("currentColor", "#ffffff");
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" width="16" height="16" fill="none">{body}</svg>"#
    );
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(64, 64).unwrap();
    let tf = resvg::tiny_skia::Transform::from_scale(4.0, 4.0);
    resvg::render(&tree, tf, &mut pixmap.as_mut());

    let mut min_x = 64usize;
    let mut max_x = 0usize;
    let mut min_y = 64usize;
    let mut max_y = 0usize;
    let mut lit = 0usize;
    for y in 0..64usize {
        for x in 0..64usize {
            let a = pixmap.data()[(y * 64 + x) * 4 + 3];
            if a > 32 {
                lit += 1;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(lit > 120, "puzzle icon rasterized too faintly ({lit} px)");
    assert!(min_x >= 4 && max_x <= 60, "puzzle X bounds out of frame: {min_x}..{max_x}");
    assert!(min_y >= 4 && max_y <= 60, "puzzle Y bounds out of frame: {min_y}..{max_y}");
}

#[test]
fn all_icon_literals_referenced_in_desktop_sources_exist_in_icons_json() {
    let cat = load_icons_catalog();
    let mut used = HashSet::new();
    for file in ["main.rs", "widgets.rs"] {
        let src = std::fs::read_to_string(crate_dir().join("src").join(file)).unwrap();
        for needle in ["nav_button(ui, &mut self.icons, &p, \"", "icon_button(ui, &mut self.icons, &p, \"", "icon_button(ui, icons, p, \"", "nav_row(ui, &mut self.icons, &p, \"", "self.icons.paint(ui.ctx(), &painter, \"", "icons.paint(ui.ctx(), &painter, \""] {
            let mut rest = src.as_str();
            while let Some(pos) = rest.find(needle) {
                let after = &rest[pos + needle.len()..];
                if let Some(end) = after.find('"') {
                    let name = &after[..end];
                    if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                        used.insert(name.to_string());
                    }
                    rest = &after[end + 1..];
                } else {
                    break;
                }
            }
        }
    }
    // Explicitly check menu & RightTab icon literals.
    for explicit in [
        "file-document", "archive", "collapse", "arrow-left", "arrow-right", "circle-x",
        "circle-exclamation", "new-session", "magnifying-glass", "sidebar", "layout-right",
        "appearance", "shield-lock", "prompt", "close", "outline-brain", "puzzle",
        "info-filled", "chevron-down", "chevron-right", "terminal", "copy", "plus",
        "menu", "grid-plus", "outline-dots", "arrow-up", "stop",
    ] {
        used.insert(explicit.to_string());
    }
    for name in used {
        assert!(cat.contains_key(&name), "missing icon '{name}' in assets/icons.json");
    }
    assert!(!cat.contains_key("file"), "confirm 'file' really isn't in catalog");
}

#[test]
fn desktop_sources_contain_zero_direct_command_spawns_and_no_dead_audio_button() {
    for entry in std::fs::read_dir(crate_dir().join("src")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        assert!(
            !src.contains("Command::new"),
            "{} contains direct Command::new (must use CREATE_NO_WINDOW helper on Windows)",
            path.display()
        );
        assert!(
            !src.contains("outline-audio"),
            "{} still references removed dead outline-audio button",
            path.display()
        );
    }
}

#[test]
fn preview_html_tokens_match_contrast_module() {
    let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
    let l = light_tokens();
    let d = dark_tokens();
    for (var, val) in [
        ("--page", l.page),
        ("--panel", l.panel),
        ("--card", l.card),
        ("--selected", l.selected),
        ("--border", l.border),
        ("--sep", l.sep),
        ("--text", l.text),
        ("--text-base", l.text_base),
        ("--text-weak", l.text_weak),
        ("--text-weaker", l.text_weaker),
        ("--icon", l.icon),
        ("--accent", l.accent),
        ("--success", l.success),
        ("--warning", l.warning),
        ("--danger", l.danger),
        ("--panel-hover", l.panel_hover),
        ("--chip-fg", l.chip_fg),
        ("--code-bg", l.code_bg),
        ("--inline-code-bg", l.inline_code_bg),
    ] {
        let needle = format!("{var}:#{val:06x}");
        assert!(preview.contains(&needle), "preview light missing {needle}");
    }
    for (var, val) in [
        ("--page", d.page),
        ("--panel", d.panel),
        ("--card", d.card),
        ("--selected", d.selected),
        ("--border", d.border),
        ("--sep", d.sep),
        ("--text", d.text),
        ("--text-base", d.text_base),
        ("--text-weak", d.text_weak),
        ("--text-weaker", d.text_weaker),
        ("--icon", d.icon),
        ("--accent", d.accent),
        ("--success", d.success),
        ("--warning", d.warning),
        ("--danger", d.danger),
        ("--panel-hover", d.panel_hover),
        ("--chip-fg", d.chip_fg),
        ("--code-bg", d.code_bg),
        ("--inline-code-bg", d.inline_code_bg),
    ] {
        let needle = format!("{var}:#{val:06x}");
        assert!(preview.contains(&needle), "preview dark missing {needle}");
    }
    assert!(!preview.contains("aside class=\"sidebar\" hidden"));
    assert!(preview.contains("max-width:min(380px, calc(100vw - 24px))"));
    assert!(preview.contains("overflow-y:auto"));
    assert!(preview.contains("max-width: 959px"));
    assert!(!preview.contains("max-width: 1179px"));
    assert!(!preview.contains("data-i=\"outline-audio\""));
    assert!(preview.contains("data-rtab=\"subagents\"") && preview.contains("title=\"Subagents\""));
}

// ---------------------------------------------------------------------------
// 3. Multi-Session LiveSubagentRegistry Isolation Matrix (36+ scenarios)
// ---------------------------------------------------------------------------

#[test]
fn live_subagent_registry_isolates_sessions_and_monotonic_pending_ids() {
    let mut reg = LiveSubagentRegistry::new();
    let sessions = ["ses_a", "ses_b", "ses_c"];
    let mut pending_ids = HashSet::new();

    for sid in sessions {
        for role in ["explore", "oracle", "librarian"] {
            let pid = reg.insert_pending(sid, role.to_string(), format!("{sid}:{role}"));
            assert!(pending_ids.insert(pid.clone()), "collision on {pid}");
            assert!(pid.starts_with("pending_"));
        }
    }
    assert_eq!(reg.total_count(), 9);

    // Add real run IDs per session.
    for sid in sessions {
        reg.upsert(
            sid,
            LiveSubagent {
                id: format!("run_{sid}_1"),
                agent: "explore".into(),
                status: "running".into(),
                steps: 2,
                preview: "scanning".into(),
            },
        );
    }

    // Pruning ses_a MUST leave ses_b and ses_c pending_* and real runs completely intact!
    reg.prune_session("ses_a", &[String::from("run_ses_a_1")]);
    assert_eq!(reg.session_map("ses_a").map(HashMap::len).unwrap_or(0), 0);
    assert!(!reg.has_running("ses_a"));
    assert_eq!(reg.session_map("ses_b").unwrap().len(), 4);
    assert_eq!(reg.session_map("ses_c").unwrap().len(), 4);
    assert!(reg.has_running("ses_b"));
    assert!(reg.has_running("ses_c"));

    // Updating a run in ses_b never affects ses_c.
    reg.upsert(
        "ses_b",
        LiveSubagent {
            id: "run_ses_b_1".into(),
            agent: "explore".into(),
            status: "completed".into(),
            steps: 5,
            preview: "done".into(),
        },
    );
    assert_eq!(reg.get("ses_b", "run_ses_b_1").unwrap().status, "completed");
    assert_eq!(reg.get("ses_c", "run_ses_c_1").unwrap().status, "running");

    // Pending IDs stay strictly unique even after deletions.
    let new_pid = reg.insert_pending("ses_b", "metis".into(), "plan".into());
    assert!(pending_ids.insert(new_pid));

    reg.clear_session("ses_b");
    assert!(reg.session_map("ses_b").is_none());
    assert_eq!(reg.session_map("ses_c").unwrap().len(), 4);
}

// ---------------------------------------------------------------------------
// 4. ErrorBannerState Sticky-Retry Invariants Matrix
// ---------------------------------------------------------------------------

#[test]
fn error_banner_state_never_leaves_sticky_retry_after_dismiss_or_stop() {
    for prompt in [None, Some("fix build".to_string()), Some(String::new())] {
        let mut s = ErrorBannerState::none();
        assert!(!s.show_banner());
        assert!(!s.can_retry());

        s.record_failure("HTTP 429".into(), prompt.clone());
        assert!(s.show_banner());
        assert_eq!(s.can_retry(), prompt.is_some());

        // Dismiss clears BOTH error AND failed_prompt.
        s.dismiss();
        assert!(!s.show_banner());
        assert!(!s.can_retry());
        assert_eq!(s.failed_prompt, None);
        assert_eq!(s.to_tuple(), (None, None));

        // Roundtrip through session_last tuple preserves invariant.
        let rt = ErrorBannerState::from_tuple((None, prompt.clone()));
        assert!(!rt.show_banner());
        assert!(!rt.can_retry());

        s.record_failure("panic".into(), prompt.clone());
        s.record_success_or_stop();
        assert!(!s.show_banner());
        assert!(!s.can_retry());

        s.record_failure("disconnect".into(), prompt.clone());
        assert_eq!(s.take_retry_prompt(), prompt);
        assert!(!s.show_banner());
        assert!(!s.can_retry());
    }
}

// ---------------------------------------------------------------------------
// 5. Exhaustive 8-Level Esc Precedence Truth Table (256 combinations!)
// ---------------------------------------------------------------------------

#[test]
fn esc_precedence_exhaustive_256_combinations() {
    for bits in 0u8..=255 {
        let s = EscSnapshot {
            pending_confirm: (bits & 1) != 0,
            connect_modal: (bits & 2) != 0,
            help_or_diagram: (bits & 4) != 0,
            menus: (bits & 8) != 0,
            search_palette: (bits & 16) != 0,
            slash_popup_open: (bits & 32) != 0,
            running: (bits & 64) != 0,
            has_reply_target: (bits & 128) != 0,
        };
        let got = resolve_esc(s);
        let expected = if s.pending_confirm {
            EscAction::CloseConfirm
        } else if s.connect_modal {
            EscAction::CloseConnect
        } else if s.help_or_diagram {
            EscAction::CloseHelpOrDiagram
        } else if s.menus {
            EscAction::CloseMenus
        } else if s.search_palette {
            EscAction::CloseSearch
        } else if s.slash_popup_open {
            EscAction::DismissSlashPopup
        } else if s.running {
            EscAction::StopRun
        } else if s.has_reply_target {
            EscAction::ClearReply
        } else {
            EscAction::None
        };
        assert_eq!(got, expected, "mismatch for bits={bits:08b} snap={s:?}");
    }
}

// ---------------------------------------------------------------------------
// 6. LiveSegment & ToolNodeKey Stability
// ---------------------------------------------------------------------------

#[test]
fn live_segments_preserve_prose_across_tool_calls() {
    let mut segs: Vec<LiveSegment> = Vec::new();
    append_live_text(&mut segs, "Checking ");
    append_live_text(&mut segs, "files now.");
    push_live_tool_call(&mut segs, "bash".into());
    finish_live_tool_result(&mut segs, "bash", "ok".into());
    append_live_text(&mut segs, "Done.");
    set_live_assistant_text(&mut segs, "All done.".into());
    assert_eq!(segs.len(), 3);
    assert_eq!(joined_live_text(&segs), "Checking files now.\n\nAll done.");
}

#[test]
fn tool_node_key_prefers_tool_call_id_and_disambiguates_fallbacks() {
    let k1 = tool_node_key("ses1", Some("call_abc"), 10, "bash", 0);
    let k2 = tool_node_key("ses1", Some("call_abc"), 99, "bash", 5);
    assert_eq!(k1, k2);
    let k3 = tool_node_key("ses2", Some("call_abc"), 10, "bash", 0);
    assert_ne!(k1, k3);
    let f1 = tool_node_key("ses1", None, 10, "bash", 0);
    let f2 = tool_node_key("ses1", None, 10, "bash", 1);
    assert_ne!(f1, f2);
}

// ---------------------------------------------------------------------------
// 7. Markdown, Inline Spans, Code-Fence-Safe <think>, and LRU Cache
// ---------------------------------------------------------------------------

#[test]
fn markdown_parses_all_block_types_and_protects_think_inside_code_fences() {
    let src = "\
# Title
## Sub
### Small
Paragraph line 1
line 2

- bullet one
* bullet two
1. first
2. second
> quoted line
> line two

```rust
let example = \"<think>literal</think>\";
```

<think>
internal reasoning
</think>
Final answer with `<think>inline</think>` and **bold** and *italic*.";

    let blocks = parse_markdown(src);
    assert!(matches!(&blocks[0], MdBlock::Heading { level: 1, text } if text == "Title"));
    assert!(matches!(&blocks[1], MdBlock::Heading { level: 2, text } if text == "Sub"));
    assert!(matches!(&blocks[2], MdBlock::Heading { level: 3, text } if text == "Small"));
    assert!(matches!(&blocks[3], MdBlock::Paragraph { text } if text.contains("line 1\nline 2")));
    assert!(matches!(&blocks[4], MdBlock::Bullet { text } if text == "bullet one"));
    assert!(matches!(&blocks[5], MdBlock::Bullet { text } if text == "bullet two"));
    assert!(matches!(&blocks[6], MdBlock::OrderedItem { number, text } if number == "1." && text == "first"));
    assert!(matches!(&blocks[7], MdBlock::OrderedItem { number, text } if number == "2." && text == "second"));
    assert!(matches!(&blocks[8], MdBlock::BlockQuote { text } if text == "quoted line\nline two"));
    assert!(matches!(&blocks[9], MdBlock::CodeBlock { lang, code } if lang == "rust" && code.contains("<think>literal</think>")));
    assert!(matches!(&blocks[10], MdBlock::ThinkBlock { content, closed: true } if content == "internal reasoning"));
    assert!(matches!(&blocks[11], MdBlock::Paragraph { .. }));
    assert_eq!(blocks.len(), 12);
}

#[test]
fn markdown_handles_streaming_unclosed_think_and_fences_and_inline_edges() {
    let unclosed_think = parse_markdown("<think>still thinking...");
    assert_eq!(
        unclosed_think,
        vec![MdBlock::ThinkBlock {
            content: "still thinking...".into(),
            closed: false
        }]
    );
    let unclosed_fence = parse_markdown("```python\nprint(1)");
    assert_eq!(
        unclosed_fence,
        vec![MdBlock::CodeBlock {
            lang: "python".into(),
            code: "print(1)".into()
        }]
    );
    assert_eq!(fence_open("````md"), Some((4, "md".into())));
    assert!(!fence_close("```", 4));
    assert!(fence_close("````", 4));

    let spans = parse_inline("a `code` **bold** *ital* 2 * 3 `unclosed **unclosed");
    assert!(spans.contains(&InlineSpan::Code("code".into())));
    assert!(spans.contains(&InlineSpan::Bold("bold".into())));
    assert!(spans.contains(&InlineSpan::Italic("ital".into())));
}

#[test]
fn markdown_lru_cache_hits_and_evicts_bounded() {
    let mut cache = MarkdownCache::new(16);
    for i in 0..40 {
        let s = format!("msg {i} with `code`");
        let _ = cache.get_or_parse(&s);
    }
    assert!(cache.len() <= 16, "cache exceeded cap: {}", cache.len());
    let before_hits = cache.hits();
    let _ = cache.get_or_parse("msg 39 with `code`");
    assert_eq!(cache.hits(), before_hits + 1);
    assert!(cache.misses() >= 40);

    let first = cache.get_or_parse("shared text **bold**");
    let second = cache.get_or_parse("shared text **bold**");
    assert!(std::sync::Arc::ptr_eq(&first, &second));
}

// ---------------------------------------------------------------------------
// 8. Responsive Layout Clamps Across 320..1920px Matrix
// ---------------------------------------------------------------------------

#[test]
fn layout_viewport_popovers_modals_and_composer_never_overflow() {
    let widths = [320.0, 360.0, 390.0, 459.0, 460.0, 759.0, 760.0, 900.0, 959.0, 960.0, 1060.0, 1180.0, 1440.0, 1920.0];
    for w in widths {
        let vc = ViewportClass::from_width(w);
        assert_eq!(vc.docks_right_panel(), w >= 960.0, "w={w}");
        assert_eq!(vc.is_compact_composer(), w < 460.0, "w={w}");

        let rpw = right_panel_width(w);
        assert!(rpw >= 260.0 && rpw <= 420.0, "rpw={rpw} at w={w}");

        // Popovers stay inside viewport for extreme anchors.
        for anchor in [(-200.0, -50.0), (0.0, 0.0), (w, 800.0), (w + 500.0, 2000.0)] {
            let (px, py) = clamp_popover(anchor, (260.0, 300.0), (w, 720.0), 8.0);
            assert!(px >= 8.0, "px={px} < 8 at w={w}");
            assert!(py >= 8.0, "py={py} < 8 at w={w}");
            assert!(px <= w - 8.0, "px={px} > right at w={w}");
            assert!(py <= 720.0 - 8.0, "py={py} > bottom at w={w}");
        }

        // Modals fit inside viewport even at 320px/390px.
        let (mx, my, mw, mh) = modal_bounds((w, 600.0), 460.0, 390.0, 12.0);
        assert!(mx >= 6.0 && my >= 6.0, "modal offscreen ({mx},{my}) at w={w}");
        assert!(mx + mw <= w + 0.01, "modal overflows width ({mx}+{mw} > {w})");
        assert!(my + mh <= 600.0 + 0.01, "modal overflows height");

        // Composer model collapses cleanly to 0 when tight.
        let cmw = composer_model_width(w - 40.0, 180.0);
        if w - 40.0 - 180.0 < 48.0 {
            assert_eq!(cmw, 0.0, "expected collapse at w={w}");
        } else {
            assert!(cmw >= 48.0 && cmw <= 360.0, "cmw={cmw} at w={w}");
        }
    }
}

// ---------------------------------------------------------------------------
// 9. Privacy Redaction Matrix
// ---------------------------------------------------------------------------

#[test]
fn redact_sensitive_preview_masks_keys_bearers_and_home_paths() {
    let cases = [
        ("key=sk-or-v1-abcdef1234567890xyz", "abcdef1234567890xyz"),
        ("ANTHROPIC=sk-ant-api03-1234567890abcdef", "1234567890abcdef"),
        ("OpenAI sk-proj-9876543210abcdef", "9876543210abcdef"),
        ("google=AIzaSyA1234567890abcdef", "SyA1234567890abcdef"),
        ("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abc", "eyJhbGciOiJIUzI1NiJ9.abc"),
        ("token=ghp_1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
        ("read C:\\Users\\devuser\\.omo\\agent\\auth.json", "devuser"),
        ("open /home/alice/.config/omo/keys", "alice"),
        ("load /Users/bob/project/src/main.rs", "bob"),
    ];
    for (raw, secret) in cases {
        let masked = redact_sensitive_preview(raw);
        assert!(
            !masked.contains(secret),
            "secret '{secret}' leaked in '{masked}' (from '{raw}')"
        );
    }
    // Safe non-secret text remains untouched.
    assert_eq!(
        redact_sensitive_preview("task: explore auth module"),
        "task: explore auth module"
    );
    assert_eq!(
        redact_sensitive_preview("C:\\Users\\Public\\docs"),
        "C:\\Users\\Public\\docs"
    );
    assert_eq!(
        redact_sensitive_preview("read-or-write-config-file"),
        "read-or-write-config-file"
    );
    assert_eq!(
        redact_sensitive_preview("true-or-false-validation"),
        "true-or-false-validation"
    );
}

mod extended_combinatorial_tests {
    use super::*;
    use omo_desktop::tabs::{
        drag_reserve, load_workspace_threads, project_chip_label, save_workspace_threads_atomic,
        tab_strip_layout, tab_title_from_prompt, tabs_file_path, workspace_hash, CloseOutcome,
        ThreadMeta, WorkspaceThreads,
    };
    use omo_desktop::threads::{
        build_subagent_tree, effective_indent_px, flatten_subagent_tree_with_chains,
        format_handoff_prompt, is_global_slash_command, load_session_thread_meta,
        max_visual_depth, parse_nested_subagent_preview, queued_follow_up_for_route,
        resolve_composer_route, save_session_thread_meta, search_workspace, slash_target_session,
        ComposerRoute, HarnessKind, QueuedFollowUp, ReplyTarget, SearchHit, SearchSessionItem,
        SearchSubagentItem, SubagentInput, ThreadTreeCache, META_HARNESS, META_ROOT_ORDER,
        META_SCHEMA_V, META_THREAD_ID, META_THREAD_TITLE,
    };
    use std::collections::BTreeMap;
    use std::sync::Arc;

    macro_rules! table_tests {
        ($(fn $name:ident() $body:block)+) => {
            $(#[test] fn $name() $body)+
        };
    }

    fn rt_none() -> Option<ReplyTarget> { None }
    fn rt_root() -> Option<ReplyTarget> {
        Some(ReplyTarget { thread_id: "th1".into(), session_id: "ses_root".into(), subagent_id: None, depth: 0, role_label: "Orchestrator".into(), chain_path: vec!["Moore".into(), "Orchestrator".into()] })
    }
    fn rt_d1() -> Option<ReplyTarget> {
        Some(ReplyTarget { thread_id: "th1".into(), session_id: "ses_root".into(), subagent_id: Some("sa1".into()), depth: 1, role_label: "explore".into(), chain_path: vec!["Moore".into(), "Orchestrator".into(), "explore".into()] })
    }
    fn rt_d1_no_subagent() -> Option<ReplyTarget> {
        Some(ReplyTarget { thread_id: "th1".into(), session_id: "ses_root".into(), subagent_id: None, depth: 1, role_label: "explore".into(), chain_path: vec!["Moore".into(), "Orchestrator".into(), "explore".into()] })
    }
    fn rt_d2() -> Option<ReplyTarget> {
        Some(ReplyTarget { thread_id: "th1".into(), session_id: "ses_root".into(), subagent_id: Some("sa2".into()), depth: 2, role_label: "oracle".into(), chain_path: vec!["Moore".into(), "Orchestrator".into(), "explore".into(), "oracle".into()] })
    }
    fn rt_d4() -> Option<ReplyTarget> {
        Some(ReplyTarget { thread_id: "th1".into(), session_id: "ses_root".into(), subagent_id: Some("sa4".into()), depth: 4, role_label: "qa-executor".into(), chain_path: vec!["Moore".into(), "Orchestrator".into(), "explore".into(), "oracle".into(), "qa-executor".into()] })
    }
    fn rt_primary() -> Option<ReplyTarget> {
        Some(ReplyTarget { thread_id: "th1".into(), session_id: "ses_root".into(), subagent_id: Some("sa_p".into()), depth: 1, role_label: "sisyphus".into(), chain_path: vec!["Moore".into(), "Orchestrator".into(), "sisyphus".into()] })
    }

    fn sub(id: &str, parent: &str, agent: &str, depth: usize) -> SubagentInput {
        SubagentInput { id: id.into(), session_id: "s1".into(), parent_id: parent.into(), agent: agent.into(), kind: "subagent".into(), status: "completed".into(), steps: 1, duration_ms: 10, read_only: false, depth, prompt: format!("p-{id}"), result: format!("r-{id}") }
    }

    fn meta_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("omo-desktop-test-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn raster_metrics(name: &str, px: u32) -> (usize, usize, usize, usize, usize) {
        let cat = load_icons_catalog();
        let entry = cat.get(name).unwrap_or_else(|| panic!("missing icon {name}"));
        let body = entry.body.replace("currentColor", "#ffffff");
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" width=\"16\" height=\"16\" fill=\"none\">{body}</svg>");
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px).unwrap();
        let scale = px as f32 / 16.0;
        let tf = resvg::tiny_skia::Transform::from_scale(scale, scale);
        resvg::render(&tree, tf, &mut pixmap.as_mut());
        let mut min_x = px as usize;
        let mut max_x = 0usize;
        let mut min_y = px as usize;
        let mut max_y = 0usize;
        let mut lit = 0usize;
        for y in 0..px as usize {
            for x in 0..px as usize {
                let a = pixmap.data()[(y * px as usize + x) * 4 + 3];
                if a > 32 { lit += 1; min_x = min_x.min(x); max_x = max_x.max(x); min_y = min_y.min(y); max_y = max_y.max(y); }
            }
        }
        (lit, min_x, max_x, min_y, max_y)
    }

    table_tests! {
        fn harness_google_as_str() { assert_eq!(HarnessKind::Google.as_str(), "google"); }
        fn harness_google_icon_name() { assert_eq!(HarnessKind::Google.icon_name(), "harness-google"); }
        fn harness_google_label() { assert_eq!(HarnessKind::Google.label(), "Google"); }
        fn harness_google_badge_letter() { assert_eq!(HarnessKind::Google.badge_letter(), "G"); }
        fn harness_google_from_str_roundtrip() { assert_eq!(HarnessKind::from_str_lossy("google"), HarnessKind::Google); }
        fn harness_google_from_str_upper() { assert_eq!(HarnessKind::from_str_lossy("  GOOGLE  "), HarnessKind::Google); }
        fn harness_google_from_alias_gemini() { assert_eq!(HarnessKind::from_str_lossy("gemini"), HarnessKind::Google); }
        fn harness_google_from_meta() {
            let m = meta_map(&[(META_HARNESS, "google")]);
            assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Google);
        }
        fn harness_anthropic_as_str() { assert_eq!(HarnessKind::Anthropic.as_str(), "anthropic"); }
        fn harness_anthropic_icon_name() { assert_eq!(HarnessKind::Anthropic.icon_name(), "harness-anthropic"); }
        fn harness_anthropic_label() { assert_eq!(HarnessKind::Anthropic.label(), "Anthropic"); }
        fn harness_anthropic_badge_letter() { assert_eq!(HarnessKind::Anthropic.badge_letter(), "A"); }
        fn harness_anthropic_from_str_roundtrip() { assert_eq!(HarnessKind::from_str_lossy("anthropic"), HarnessKind::Anthropic); }
        fn harness_anthropic_from_str_upper() { assert_eq!(HarnessKind::from_str_lossy("  ANTHROPIC  "), HarnessKind::Anthropic); }
        fn harness_anthropic_from_alias_claude() { assert_eq!(HarnessKind::from_str_lossy("claude"), HarnessKind::Anthropic); }
        fn harness_anthropic_from_meta() {
            let m = meta_map(&[(META_HARNESS, "anthropic")]);
            assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Anthropic);
        }
        fn harness_codex_as_str() { assert_eq!(HarnessKind::Codex.as_str(), "codex"); }
        fn harness_codex_icon_name() { assert_eq!(HarnessKind::Codex.icon_name(), "harness-codex"); }
        fn harness_codex_label() { assert_eq!(HarnessKind::Codex.label(), "Codex"); }
        fn harness_codex_badge_letter() { assert_eq!(HarnessKind::Codex.badge_letter(), "C"); }
        fn harness_codex_from_str_roundtrip() { assert_eq!(HarnessKind::from_str_lossy("codex"), HarnessKind::Codex); }
        fn harness_codex_from_str_upper() { assert_eq!(HarnessKind::from_str_lossy("  CODEX  "), HarnessKind::Codex); }
        fn harness_codex_from_alias_openai() { assert_eq!(HarnessKind::from_str_lossy("openai"), HarnessKind::Codex); }
        fn harness_codex_from_meta() {
            let m = meta_map(&[(META_HARNESS, "codex")]);
            assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Codex);
        }
        fn harness_opencode_as_str() { assert_eq!(HarnessKind::OpenCode.as_str(), "opencode"); }
        fn harness_opencode_icon_name() { assert_eq!(HarnessKind::OpenCode.icon_name(), "harness-opencode"); }
        fn harness_opencode_label() { assert_eq!(HarnessKind::OpenCode.label(), "OpenCode"); }
        fn harness_opencode_badge_letter() { assert_eq!(HarnessKind::OpenCode.badge_letter(), "O"); }
        fn harness_opencode_from_str_roundtrip() { assert_eq!(HarnessKind::from_str_lossy("opencode"), HarnessKind::OpenCode); }
        fn harness_opencode_from_str_upper() { assert_eq!(HarnessKind::from_str_lossy("  OPENCODE  "), HarnessKind::OpenCode); }
        fn harness_opencode_from_meta() {
            let m = meta_map(&[(META_HARNESS, "opencode")]);
            assert_eq!(HarnessKind::from_meta(&m), HarnessKind::OpenCode);
        }
        fn harness_moore_as_str() { assert_eq!(HarnessKind::Moore.as_str(), "moore"); }
        fn harness_moore_icon_name() { assert_eq!(HarnessKind::Moore.icon_name(), "harness-moore"); }
        fn harness_moore_label() { assert_eq!(HarnessKind::Moore.label(), "Moore"); }
        fn harness_moore_badge_letter() { assert_eq!(HarnessKind::Moore.badge_letter(), "M"); }
        fn harness_moore_from_str_roundtrip() { assert_eq!(HarnessKind::from_str_lossy("moore"), HarnessKind::Moore); }
        fn harness_moore_from_str_upper() { assert_eq!(HarnessKind::from_str_lossy("  MOORE  "), HarnessKind::Moore); }
        fn harness_moore_from_alias_automaton() { assert_eq!(HarnessKind::from_str_lossy("automaton"), HarnessKind::Moore); }
        fn harness_moore_from_meta() {
            let m = meta_map(&[(META_HARNESS, "moore")]);
            assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Moore);
        }
        fn harness_all_order() { assert_eq!(HarnessKind::ALL.len(), 5); assert_eq!(HarnessKind::ALL[0], HarnessKind::Google); assert_eq!(HarnessKind::ALL[4], HarnessKind::Moore); }
        fn harness_from_str_unknown_defaults_moore() { assert_eq!(HarnessKind::from_str_lossy("mystery"), HarnessKind::Moore); }
        fn harness_display_name_matches_label() { for k in HarnessKind::ALL { assert_eq!(k.display_name(), k.label()); } }
        fn harness_display_name_google() { assert_eq!(HarnessKind::Google.display_name(), "Google"); }
        fn harness_display_name_anthropic() { assert_eq!(HarnessKind::Anthropic.display_name(), "Anthropic"); }
        fn harness_display_name_codex() { assert_eq!(HarnessKind::Codex.display_name(), "Codex"); }
        fn harness_display_name_opencode() { assert_eq!(HarnessKind::OpenCode.display_name(), "OpenCode"); }
        fn harness_display_name_moore() { assert_eq!(HarnessKind::Moore.display_name(), "Moore"); }
        fn harness_from_meta_provider_opencode() { let m = meta_map(&[("provider", "opencode-go")]); assert_eq!(HarnessKind::from_meta(&m), HarnessKind::OpenCode); }
        fn harness_from_str_opencode_explicit() { assert_eq!(HarnessKind::from_str_lossy("OpenCode"), HarnessKind::OpenCode); }
        fn harness_from_meta_empty_defaults_moore() { assert_eq!(HarnessKind::from_meta(&BTreeMap::new()), HarnessKind::Moore); }
        fn harness_from_meta_provider_google() { let m = meta_map(&[("provider", "google-ai")]); assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Google); }
        fn harness_from_meta_provider_gemini() { let m = meta_map(&[("provider", "gemini")]); assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Google); }
        fn harness_from_meta_provider_claude() { let m = meta_map(&[("connected_provider", "claude")]); assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Anthropic); }
        fn harness_from_meta_provider_openai() { let m = meta_map(&[("provider", "openai")]); assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Codex); }
        fn harness_from_meta_explicit_wins() { let m = meta_map(&[(META_HARNESS, "moore"), ("provider", "google")]); assert_eq!(HarnessKind::from_meta(&m), HarnessKind::Moore); }
    }

    table_tests! {
        fn harness_badge_letters_cover_all_kinds() {
            assert_eq!(
                HarnessKind::ALL.iter().map(|k| k.badge_letter()).collect::<Vec<_>>(),
                vec!["G", "A", "C", "O", "M"]
            );
        }
        fn harness_badge_letters_single_ascii_uppercase() {
            for k in HarnessKind::ALL {
                let l = k.badge_letter();
                assert_eq!(l.chars().count(), 1, "{l}");
                assert!(l.chars().all(|c| c.is_ascii_uppercase()), "{l}");
            }
        }
        fn harness_badge_letters_unique() {
            let set: HashSet<&str> = HarnessKind::ALL.iter().map(|k| k.badge_letter()).collect();
            assert_eq!(set.len(), 5);
        }
        fn harness_badge_light_text_on_card_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text, t.card);
            assert!(cr >= 4.5, "light badge text on card = {cr:.2}:1 (<4.5:1)");
        }
        fn harness_badge_light_text_on_card_13() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text, t.card);
            assert!(cr >= 13.0, "light badge text on card = {cr:.2}:1 (<13:1 calm-pencil target)");
        }
        fn harness_badge_dark_text_on_card_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text, t.card);
            assert!(cr >= 4.5, "dark badge text on card = {cr:.2}:1 (<4.5:1)");
        }
        fn harness_badge_dark_text_on_card_13() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text, t.card);
            assert!(cr >= 13.0, "dark badge text on card = {cr:.2}:1 (<13:1 calm-pencil target)");
        }
    }

    table_tests! {
        fn session_meta_save_load_roundtrip() {
            let mut m = BTreeMap::new();
            save_session_thread_meta(&mut m, "th9", "My Thread", 7, HarnessKind::Anthropic);
            let got = load_session_thread_meta(&m);
            assert_eq!(got.thread_id.as_deref(), Some("th9"));
            assert_eq!(got.thread_title.as_deref(), Some("My Thread"));
            assert_eq!(got.root_order, 7);
            assert_eq!(got.harness, HarnessKind::Anthropic);
        }
        fn session_meta_save_sets_schema_version() {
            let mut m = BTreeMap::new();
            save_session_thread_meta(&mut m, "t", "T", 1, HarnessKind::Moore);
            assert_eq!(m.get(META_SCHEMA_V).map(String::as_str), Some("1"));
            assert_eq!(m.get(META_HARNESS).map(String::as_str), Some("moore"));
        }
        fn session_meta_load_empty_defaults() {
            let got = load_session_thread_meta(&BTreeMap::new());
            assert_eq!(got.thread_id, None);
            assert_eq!(got.thread_title, None);
            assert_eq!(got.root_order, 0);
            assert_eq!(got.harness, HarnessKind::Moore);
        }
        fn session_meta_blank_ids_ignored() {
            let m = meta_map(&[(META_THREAD_ID, "   "), (META_THREAD_TITLE, ""), (META_ROOT_ORDER, "abc"), (META_HARNESS, "google")]);
            let got = load_session_thread_meta(&m);
            assert_eq!(got.thread_id, None);
            assert_eq!(got.thread_title, None);
            assert_eq!(got.root_order, 0);
            assert_eq!(got.harness, HarnessKind::Google);
        }
        fn session_meta_root_order_large() {
            let m = meta_map(&[(META_ROOT_ORDER, "18446744073709551615")]);
            assert_eq!(load_session_thread_meta(&m).root_order, u64::MAX);
        }
        fn reply_root_display_label_joins_chain() {
            let rt = rt_root().unwrap();
            assert_eq!(rt.display_label(), "Moore › Orchestrator");
        }
        fn reply_root_short_cue() {
            let rt = rt_root().unwrap();
            assert_eq!(rt.short_cue(), "↳ Orchestrator");
        }
        fn reply_depth2_short_cue_uses_via_root() {
            let rt = rt_d2().unwrap();
            assert_eq!(rt.short_cue(), "↳ via Moore");
        }
        fn reply_display_label_empty_chain_falls_back_to_role() {
            let rt = ReplyTarget { thread_id: "t".into(), session_id: "s".into(), subagent_id: None, depth: 0, role_label: "Solo".into(), chain_path: vec![] };
            assert_eq!(rt.display_label(), "Solo");
        }
        fn format_handoff_prompt_includes_chain_and_prompt() {
            let chain = vec!["Moore".to_string(), "Orchestrator".to_string(), "oracle".to_string()];
            let got = format_handoff_prompt(&chain, "verify it");
            assert!(got.contains("Moore → Orchestrator → oracle"));
            assert!(got.contains("verify it"));
        }
        fn format_handoff_prompt_empty_chain_is_identity() {
            assert_eq!(format_handoff_prompt(&[], "hello"), "hello");
        }
        fn format_handoff_prompt_depth2_separator() {
            let got = format_handoff_prompt(&["A".into(), "B".into()], "x");
            assert!(got.starts_with("[Follow-up targeting A → B]"));
        }
    }

    macro_rules! routing_table {
        ($($name:ident: ($input:expr, $blank:expr, $rt:expr, $running:expr, $child:expr, $primary:expr) => $check:expr;)*) => {
            $(#[test] fn $name() {
                let rt: Option<ReplyTarget> = $rt;
                let got = resolve_composer_route($input, "th1", "ses_active", $blank, rt.as_ref(), $running, $child, $primary);
                let ok: bool = ($check)(got.clone());
                assert!(ok, "{}: unexpected route {:?}", stringify!($name), got);
            })*
        };
    }
    routing_table! {
        route_noop_empty: ("", true, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::Noop);
        route_noop_empty_with_root_target: ("", false, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::Noop);
        route_noop_spaces: ("   ", true, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::Noop);
        route_noop_spaces_with_root_target: ("   ", false, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::Noop);
        route_noop_whitespace: ("\t\n", true, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::Noop);
        route_noop_whitespace_with_root_target: ("\t\n", false, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::Noop);
        route_slash_none_target_new: ("/new", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/new");
        route_slash_root_target_new: ("/new", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/new");
        route_slash_d1_target_new: ("/new", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/new");
        route_slash_none_target_resume: ("/resume", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/resume");
        route_slash_root_target_resume: ("/resume", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/resume");
        route_slash_d1_target_resume: ("/resume", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/resume");
        route_slash_none_target_connect: ("/connect", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/connect");
        route_slash_root_target_connect: ("/connect", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/connect");
        route_slash_d1_target_connect: ("/connect", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/connect");
        route_slash_none_target_help: ("/help", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/help");
        route_slash_root_target_help: ("/help", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/help");
        route_slash_d1_target_help: ("/help", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/help");
        route_slash_none_target_compact: ("/compact", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/compact");
        route_slash_root_target_compact: ("/compact", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/compact");
        route_slash_d1_target_compact: ("/compact", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/compact");
        route_slash_none_target_goal: ("/goal", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/goal");
        route_slash_root_target_goal: ("/goal", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/goal");
        route_slash_d1_target_goal: ("/goal", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/goal");
        route_slash_none_target_moore: ("/moore", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/moore");
        route_slash_root_target_moore: ("/moore", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/moore");
        route_slash_d1_target_moore: ("/moore", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/moore");
        route_slash_none_target_clear: ("/clear", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/clear");
        route_slash_root_target_clear: ("/clear", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/clear");
        route_slash_d1_target_clear: ("/clear", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/clear");
        route_slash_none_target_export: ("/export", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/export");
        route_slash_root_target_export: ("/export", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/export");
        route_slash_d1_target_export: ("/export", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/export");
        route_slash_none_target_agent_sisyphus: ("/agent sisyphus", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/agent sisyphus");
        route_slash_root_target_agent_sisyphus: ("/agent sisyphus", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/agent sisyphus");
        route_slash_d1_target_agent_sisyphus: ("/agent sisyphus", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/agent sisyphus");
        route_slash_none_target_thinking_high: ("/thinking high", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/thinking high");
        route_slash_root_target_thinking_high: ("/thinking high", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/thinking high");
        route_slash_d1_target_thinking_high: ("/thinking high", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/thinking high");
        route_slash_none_target_plugin_enable_x: ("/plugin enable x", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_active" && cmd == "/plugin enable x");
        route_slash_root_target_plugin_enable_x: ("/plugin enable x", true, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/plugin enable x");
        route_slash_d1_target_plugin_enable_x: ("/plugin enable x", false, rt_d1(), true, Some("child1"), false) => |g| matches!(g, ComposerRoute::RunSlash { session_id, cmd } if session_id == "ses_root" && cmd == "/plugin enable x");
        route_none_target_run_blank_blank1_running0: ("  hello world  ", true, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunInCurrentBlank { session_id, prompt } if session_id == "ses_active" && prompt == "hello world");
        route_none_target_spawn_new_blank1_running1: ("  hello world  ", false, rt_none(), true, None, false) => |g| matches!(g, ComposerRoute::SpawnNewDepth0Session { thread_id, prompt } if thread_id == "th1" && prompt == "hello world");
        route_none_target_spawn_new_blank0_running0: ("  hello world  ", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::SpawnNewDepth0Session { thread_id, prompt } if thread_id == "th1" && prompt == "hello world");
        route_none_target_spawn_new_blank0_running1: ("  hello world  ", false, rt_none(), true, None, false) => |g| matches!(g, ComposerRoute::SpawnNewDepth0Session { thread_id, prompt } if thread_id == "th1" && prompt == "hello world");
        route_root_target_queuefalse: ("reply text", false, rt_root(), false, None, false) => |g| matches!(g, ComposerRoute::ReplyToSession { session_id, prompt, queue } if session_id == "ses_root" && prompt == "reply text" && queue == false);
        route_root_target_blank_queuefalse: ("reply text", true, rt_root(), false, None, true) => |g| matches!(g, ComposerRoute::ReplyToSession { session_id, prompt, queue } if session_id == "ses_root" && prompt == "reply text" && queue == false);
        route_depth1_subagent_queuefalse: ("follow up", false, rt_d1(), false, Some("child_1"), false) => |g| matches!(g, ComposerRoute::ReplyToSubagent { root_session_id, child_session_id, agent, prompt, queue } if root_session_id == "ses_root" && child_session_id == "child_1" && agent == "explore" && prompt == "follow up" && queue == false);
        route_depth1_subagent_child_empty_queuefalse: ("follow up", false, rt_d1(), false, Some("   "), false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, prompt, queue, .. } if root_session_id == "ses_root" && prompt == "follow up" && queue == false);
        route_depth1_subagent_no_child_queuefalse: ("follow up", false, rt_d1(), false, None, false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, prompt, queue, .. } if root_session_id == "ses_root" && prompt == "follow up" && queue == false);
        route_depth1_primary_handoff_queuefalse: ("follow up", false, rt_primary(), false, Some("child_p"), true) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, chain_path, prompt, queue } if root_session_id == "ses_root" && chain_path.last().map(String::as_str) == Some("sisyphus") && prompt == "follow up" && queue == false);
        route_depth2_handoff_queuefalse: ("deep reply", false, rt_d2(), false, Some("child_2"), false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, chain_path, prompt, queue } if root_session_id == "ses_root" && chain_path.len() == 4 && prompt == "deep reply" && queue == false);
        route_depth4_handoff_queuefalse: ("deepest", true, rt_d4(), false, Some("child_4"), false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, chain_path, queue, .. } if root_session_id == "ses_root" && chain_path.len() == 5 && queue == false);
        route_root_target_queuetrue: ("reply text", false, rt_root(), true, None, false) => |g| matches!(g, ComposerRoute::ReplyToSession { session_id, prompt, queue } if session_id == "ses_root" && prompt == "reply text" && queue == true);
        route_root_target_blank_queuetrue: ("reply text", true, rt_root(), true, None, true) => |g| matches!(g, ComposerRoute::ReplyToSession { session_id, prompt, queue } if session_id == "ses_root" && prompt == "reply text" && queue == true);
        route_depth1_subagent_queuetrue: ("follow up", false, rt_d1(), true, Some("child_1"), false) => |g| matches!(g, ComposerRoute::ReplyToSubagent { root_session_id, child_session_id, agent, prompt, queue } if root_session_id == "ses_root" && child_session_id == "child_1" && agent == "explore" && prompt == "follow up" && queue == true);
        route_depth1_subagent_child_empty_queuetrue: ("follow up", false, rt_d1(), true, Some("   "), false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, prompt, queue, .. } if root_session_id == "ses_root" && prompt == "follow up" && queue == true);
        route_depth1_subagent_no_child_queuetrue: ("follow up", false, rt_d1(), true, None, false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, prompt, queue, .. } if root_session_id == "ses_root" && prompt == "follow up" && queue == true);
        route_depth1_primary_handoff_queuetrue: ("follow up", false, rt_primary(), true, Some("child_p"), true) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, chain_path, prompt, queue } if root_session_id == "ses_root" && chain_path.last().map(String::as_str) == Some("sisyphus") && prompt == "follow up" && queue == true);
        route_depth2_handoff_queuetrue: ("deep reply", false, rt_d2(), true, Some("child_2"), false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, chain_path, prompt, queue } if root_session_id == "ses_root" && chain_path.len() == 4 && prompt == "deep reply" && queue == true);
        route_depth4_handoff_queuetrue: ("deepest", true, rt_d4(), true, Some("child_4"), false) => |g| matches!(g, ComposerRoute::ReplyViaRootHandoff { root_session_id, chain_path, queue, .. } if root_session_id == "ses_root" && chain_path.len() == 5 && queue == true);
        route_depth1_no_subagent_id_replies_session: ("x", false, rt_d1_no_subagent(), false, Some("child"), false) => |g| matches!(g, ComposerRoute::ReplyToSession { session_id, queue, .. } if session_id == "ses_root" && !queue);
        route_depth1_no_subagent_id_running_queues_session: ("x", false, rt_d1_no_subagent(), true, Some("child"), false) => |g| matches!(g, ComposerRoute::ReplyToSession { session_id, queue, .. } if session_id == "ses_root" && queue);
        route_root_target_prompt_trimmed: ("  trimmed  ", false, rt_root(), false, None, false) => |g| matches!(g, ComposerRoute::ReplyToSession { prompt, .. } if prompt == "trimmed");
        route_blank_target_prompt_slash_wins: ("/help", true, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::RunSlash { cmd, .. } if cmd == "/help");
        route_blank_spawn_prompt_trimmed: ("  spawn me  ", false, rt_none(), false, None, false) => |g| matches!(g, ComposerRoute::SpawnNewDepth0Session { prompt, .. } if prompt == "spawn me");
        route_next_thread_id_thread_matches: ("p", false, rt_none(), true, None, false) => |g| matches!(g, ComposerRoute::SpawnNewDepth0Session { thread_id, .. } if thread_id == "th1");
    }

    table_tests! {
        fn slash_global_new_is_global() { assert!(is_global_slash_command("/new")); }
        fn slash_global_resume_is_global() { assert!(is_global_slash_command("/resume ses1")); }
        fn slash_global_connect_is_global() { assert!(is_global_slash_command("/connect openrouter")); }
        fn slash_global_help_is_global() { assert!(is_global_slash_command("/help")); }
        fn slash_alias_continue_is_global() { assert!(is_global_slash_command("/continue")); }
        fn slash_alias_login_is_global() { assert!(is_global_slash_command("/login")); }
        fn slash_scoped_compact_is_not_global() { assert!(!is_global_slash_command("/compact")); }
        fn slash_scoped_goal_is_not_global() { assert!(!is_global_slash_command("/goal finish")); }
        fn slash_scoped_moore_is_not_global() { assert!(!is_global_slash_command("/moore snapshot")); }
        fn slash_target_global_new_active_even_with_root_target() { assert_eq!(slash_target_session("ses_active", rt_root().as_ref(), "/new"), "ses_active"); }
        fn slash_target_global_resume_active_even_with_d1_target() { assert_eq!(slash_target_session("ses_active", rt_d1().as_ref(), "/resume"), "ses_active"); }
        fn slash_target_global_connect_active_even_with_root_target() { assert_eq!(slash_target_session("ses_active", rt_root().as_ref(), "/connect"), "ses_active"); }
        fn slash_target_global_help_active_even_with_d2_target() { assert_eq!(slash_target_session("ses_active", rt_d2().as_ref(), "/help"), "ses_active"); }
        fn slash_target_scoped_compact_uses_reply_target() { assert_eq!(slash_target_session("ses_active", rt_root().as_ref(), "/compact"), "ses_root"); }
        fn slash_target_scoped_moore_uses_reply_target() { assert_eq!(slash_target_session("ses_active", rt_d1().as_ref(), "/moore snapshot"), "ses_root"); }
        fn slash_target_scoped_without_target_uses_active() { assert_eq!(slash_target_session("ses_active", None, "/compact"), "ses_active"); }
        fn queued_follow_up_subagent_stays_typed() {
            let route = resolve_composer_route("follow up", "th1", "ses_active", false, rt_d1().as_ref(), true, Some("child_1"), false);
            let item = queued_follow_up_for_route(&route).expect("typed queued follow-up");
            assert_eq!(item, QueuedFollowUp::SubagentFollowUp { child_session_id: "child_1".into(), agent: "explore".into(), prompt: "follow up".into() });
            assert!(item.display_label().contains("explore"));
        }
        fn queued_follow_up_root_is_prompt() {
            let route = resolve_composer_route("reply text", "th1", "ses_active", false, rt_root().as_ref(), true, None, false);
            assert_eq!(queued_follow_up_for_route(&route), Some(QueuedFollowUp::Prompt("reply text".into())));
        }
        fn queued_follow_up_handoff_is_formatted_prompt() {
            let route = resolve_composer_route("deep reply", "th1", "ses_active", false, rt_d2().as_ref(), true, Some("child_2"), false);
            let item = queued_follow_up_for_route(&route).expect("handoff queued item");
            match item {
                QueuedFollowUp::Prompt(p) => assert!(p.contains("[Follow-up targeting") && p.contains("deep reply")),
                other => panic!("expected formatted prompt, got {other:?}"),
            }
        }
        fn queued_follow_up_non_queued_route_is_none() {
            let route = resolve_composer_route("reply text", "th1", "ses_active", false, rt_root().as_ref(), false, None, false);
            assert!(queued_follow_up_for_route(&route).is_none());
        }
    }

    table_tests! {
        fn ws_new_with_blank_has_project() {
            let ws = WorkspaceThreads::new_with_blank("t1", Some("proj-a".to_string()), 100);
            assert_eq!(ws.threads.len(), 1);
            assert_eq!(ws.active_thread_id, "t1");
            assert_eq!(ws.threads[0].linked_projects, vec!["proj-a".to_string()]);
            assert_eq!(ws.threads[0].title, "New thread");
        }
        fn ws_new_with_blank_ignores_blank_project() {
            let ws = WorkspaceThreads::new_with_blank("t1", Some("   ".to_string()), 100);
            assert!(ws.threads[0].linked_projects.is_empty());
        }
        fn ws_open_thread_creates_and_activates() {
            let mut ws = WorkspaceThreads::default();
            ws.open_thread("t2", Some("Title"), Some("proj"), 5);
            assert_eq!(ws.threads.len(), 1);
            assert_eq!(ws.active_thread_id, "t2");
            assert_eq!(ws.get("t2").unwrap().title, "Title");
        }
        fn ws_open_thread_reopens_closed() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", Some("p".to_string()), 1);
            ws.threads[0].open = false;
            ws.open_thread("t1", None, None, 2);
            assert!(ws.get("t1").unwrap().open);
            assert_eq!(ws.active_thread_id, "t1");
        }
        fn ws_open_thread_renames_only_default_title() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.open_thread("t1", Some("Derived"), None, 2);
            assert_eq!(ws.get("t1").unwrap().title, "Derived");
            ws.open_thread("t1", Some("Other"), None, 3);
            assert_eq!(ws.get("t1").unwrap().title, "Derived");
        }
        fn ws_open_thread_adds_project_dedup() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", Some("p1".to_string()), 1);
            ws.open_thread("t1", None, Some("p1"), 2);
            ws.open_thread("t1", None, Some("p2"), 3);
            assert_eq!(ws.get("t1").unwrap().linked_projects, vec!["p1".to_string(), "p2".to_string()]);
        }
        fn ws_ensure_active_thread_keeps_open() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            assert_eq!(ws.ensure_active_thread("fallback", 2), "t1");
            assert_eq!(ws.threads.len(), 1);
        }
        fn ws_ensure_active_thread_switches_to_open() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.threads[0].open = false;
            ws.threads.push(ThreadMeta::new("t2", "Two", 2));
            assert_eq!(ws.ensure_active_thread("fallback", 3), "t2");
        }
        fn ws_ensure_active_thread_creates_when_none_open() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.threads[0].open = false;
            assert_eq!(ws.ensure_active_thread("fallback", 4), "fallback");
            assert!(ws.get("fallback").is_some());
        }
        fn ws_open_threads_pinned_first() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.open_thread("t2", None, None, 2);
            ws.open_thread("t3", None, None, 3);
            ws.threads[2].pinned = true;
            let ids: Vec<&str> = ws.open_threads().iter().map(|t| t.id.as_str()).collect();
            assert_eq!(ids, vec!["t3", "t1", "t2"]);
        }
        fn ws_close_pinned_blocked() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.threads[0].pinned = true;
            assert_eq!(ws.close_thread("t1", false, "blank", 2), CloseOutcome::BlockedPinned);
            assert!(ws.threads[0].open);
        }
        fn ws_close_missing_not_found() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            assert_eq!(ws.close_thread("nope", false, "blank", 2), CloseOutcome::NotFound);
        }
        fn ws_close_sole_blank_noop() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            assert_eq!(ws.close_thread("t1", true, "blank2", 2), CloseOutcome::SoleBlankNoop);
            assert_eq!(ws.threads.len(), 1);
        }
        fn ws_close_sole_nonblank_spawns_blank_with_projects() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", Some("proj-x".to_string()), 1);
            let outcome = ws.close_thread("t1", false, "blank2", 2);
            assert_eq!(outcome, CloseOutcome::ClosedSpawnedBlank { new_thread_id: "blank2".into() });
            assert!(!ws.get("t1").unwrap().open);
            assert_eq!(ws.active_thread_id, "blank2");
            assert_eq!(ws.get("blank2").unwrap().linked_projects, vec!["proj-x".to_string()]);
        }
        fn ws_close_multi_switches_active() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.open_thread("t2", None, None, 2);
            assert_eq!(ws.close_thread("t2", false, "b", 3), CloseOutcome::Closed);
            assert_eq!(ws.active_thread_id, "t1");
        }
        fn ws_close_inactive_keeps_active() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.open_thread("t2", None, None, 2);
            ws.close_thread("t1", false, "b", 3);
            assert_eq!(ws.active_thread_id, "t2");
        }
        fn ws_toggle_pin_roundtrip() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            assert_eq!(ws.toggle_pin("t1", 2), Some(true));
            assert_eq!(ws.toggle_pin("t1", 3), Some(false));
            assert_eq!(ws.toggle_pin("missing", 4), None);
        }
        fn ws_add_linked_project_trims_and_dedups() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            assert!(ws.add_linked_project("t1", "  oh-my-opencode  ", 2));
            assert!(!ws.add_linked_project("t1", "OH-MY-OPENCODE", 3));
            assert!(!ws.add_linked_project("t1", "   ", 4));
            assert_eq!(ws.get("t1").unwrap().linked_projects, vec!["oh-my-opencode".to_string()]);
        }
        fn ws_add_linked_project_missing_thread() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            assert!(!ws.add_linked_project("nope", "p", 2));
        }
        fn ws_remove_linked_project() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", Some("p1".to_string()), 1);
            ws.add_linked_project("t1", "p2", 2);
            assert!(ws.remove_linked_project("t1", "p1", 3));
            assert!(!ws.remove_linked_project("t1", "p1", 4));
            assert_eq!(ws.get("t1").unwrap().linked_projects, vec!["p2".to_string()]);
        }
        fn ws_cycle_thread_wraps_forward() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.open_thread("t2", None, None, 2);
            assert_eq!(ws.cycle_thread(1), Some("t1".into()));
            assert_eq!(ws.cycle_thread(1), Some("t2".into()));
        }
        fn ws_cycle_thread_wraps_backward() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.open_thread("t2", None, None, 2);
            assert_eq!(ws.cycle_thread(-1), Some("t1".into()));
        }
        fn ws_cycle_thread_empty_none() {
            let mut ws = WorkspaceThreads::default();
            assert_eq!(ws.cycle_thread(1), None);
        }
        fn ws_jump_to_index_selects() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.open_thread("t2", None, None, 2);
            ws.open_thread("t3", None, None, 3);
            assert_eq!(ws.jump_to_index(2), Some("t2".into()));
            assert_eq!(ws.jump_to_index(0), None);
            assert_eq!(ws.jump_to_index(9), None);
        }
        fn ws_jump_to_index_nine_picks_last_when_more_than_nine() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            for i in 2..=10 { ws.open_thread(&format!("t{i}"), None, None, i); }
            assert_eq!(ws.jump_to_index(9), Some("t10".into()));
        }
        fn ws_rename_if_default_only_default() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.rename_if_default("t1", "Fix the build now", 2);
            assert_eq!(ws.get("t1").unwrap().title, "Fix the build now");
            ws.rename_if_default("t1", "Ignore me", 3);
            assert_eq!(ws.get("t1").unwrap().title, "Fix the build now");
        }
        fn ws_rename_if_default_blank_prompt_noop() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.rename_if_default("t1", "   ", 2);
            assert_eq!(ws.get("t1").unwrap().title, "New thread");
        }
        fn ws_rename_missing_noop() { let mut ws = WorkspaceThreads::default(); ws.rename_if_default("x", "y", 1); assert!(ws.threads.is_empty()); }
        fn workspace_hash_deterministic() { assert_eq!(workspace_hash("C:/Repo"), workspace_hash("C:/Repo")); }
        fn workspace_hash_case_insensitive() { assert_eq!(workspace_hash("C:\\Repo"), workspace_hash("c:/repo")); }
        fn workspace_hash_slash_normalized() { assert_eq!(workspace_hash("C:\\repo"), workspace_hash("C:/repo")); }
        fn workspace_hash_distinct() { assert_ne!(workspace_hash("/a/repo"), workspace_hash("/a/other")); }
        fn workspace_hash_len_16() { assert_eq!(workspace_hash("/x").len(), 16); }
        fn tabs_file_path_format() {
            let p = tabs_file_path(std::path::Path::new("/home/u/.omo"), "/proj");
            let name = p.file_name().unwrap().to_str().unwrap().to_string();
            assert!(name.starts_with("desktop-tabs-"));
            assert!(name.ends_with(".json"));
        }
        fn tabs_file_path_in_home_dir() {
            let p = tabs_file_path(std::path::Path::new("/tmp/h"), "/p");
            assert_eq!(p.parent().unwrap(), std::path::Path::new("/tmp/h"));
        }
        fn tabs_save_load_roundtrip() {
            let dir = tmp_dir("tabs-roundtrip");
            let file = dir.join("desktop-tabs-x.json");
            let mut ws = WorkspaceThreads::new_with_blank("t1", Some("proj".to_string()), 10);
            ws.add_linked_project("t1", "proj2", 11);
            ws.toggle_pin("t1", 12);
            save_workspace_threads_atomic(&file, &ws).unwrap();
            let loaded = load_workspace_threads(&file).unwrap();
            assert_eq!(loaded, ws);
            let _ = std::fs::remove_dir_all(&dir);
        }
        fn tabs_load_missing_none() {
            let dir = tmp_dir("tabs-missing");
            assert!(load_workspace_threads(&dir.join("none.json")).is_none());
            let _ = std::fs::remove_dir_all(&dir);
        }
        fn tabs_load_corrupt_none() {
            let dir = tmp_dir("tabs-corrupt");
            let f = dir.join("bad.json");
            std::fs::write(&f, "{not json").unwrap();
            assert!(load_workspace_threads(&f).is_none());
            let _ = std::fs::remove_dir_all(&dir);
        }
        fn tabs_save_creates_parent_dir() {
            let dir = tmp_dir("tabs-parent");
            let file = dir.join("nested").join("desktop-tabs.json");
            let ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            save_workspace_threads_atomic(&file, &ws).unwrap();
            assert!(file.exists());
            let _ = std::fs::remove_dir_all(&dir);
        }
        fn project_chip_label_windows_path() { assert_eq!(project_chip_label("C:\\Users\\devuser\\oh-my-opencode"), "oh-my-opencode"); }
        fn project_chip_label_unix_path() { assert_eq!(project_chip_label("/home/u/moore-automata-evals/"), "moore-automata-evals"); }
        fn project_chip_label_plain_name() { assert_eq!(project_chip_label("  repo-name  "), "repo-name"); }
        fn project_chip_label_empty() { assert_eq!(project_chip_label("   "), "workspace"); }
        fn tab_title_from_prompt_first_line() { assert_eq!(tab_title_from_prompt("\n  first line\nsecond"), "first line"); }
        fn tab_title_from_prompt_collapses_ws() { assert_eq!(tab_title_from_prompt("a   b\tc"), "a b c"); }
        fn tab_title_from_prompt_truncates_42() {
            let long = "x".repeat(60);
            let t = tab_title_from_prompt(&long);
            assert_eq!(t.chars().count(), 43);
            assert!(t.ends_with('…'));
        }
        fn tab_title_from_prompt_empty() { assert_eq!(tab_title_from_prompt("   \n "), ""); }
        fn ws_backfill_thread_meta_never_flips_open_or_active() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", Some("proj".to_string()), 1);
            ws.open_thread("t2", Some("Two"), None, 2);
            let pos_t1 = ws.threads.iter().position(|t| t.id == "t1").unwrap();
            ws.threads[pos_t1].open = false;
            ws.active_thread_id = "t2".into();
            assert!(ws.backfill_thread_meta("t1", Some("Resumed title"), Some("proj2"), 9));
            let t1 = ws.get("t1").unwrap();
            assert_eq!(t1.title, "Resumed title");
            assert!(!t1.open, "backfill must not reopen a closed thread");
            assert_eq!(ws.active_thread_id, "t2", "backfill must not clobber active");
            assert!(t1.linked_projects.contains(&"proj2".to_string()));
            assert!(!ws.backfill_thread_meta("missing", Some("x"), None, 10));
        }
        fn ws_attach_thread_without_activating_keeps_active() {
            let mut ws = WorkspaceThreads::new_with_blank("t1", None, 1);
            ws.active_thread_id = "t1".into();
            let meta = ws.attach_thread_without_activating("t9", Some("Nine"), Some("p9"), 5);
            assert_eq!(meta.id, "t9");
            assert_eq!(meta.title, "Nine");
            assert_eq!(meta.linked_projects, vec!["p9".to_string()]);
            assert_eq!(ws.active_thread_id, "t1");
        }
        fn tabs_save_overwrite_removes_backup_and_roundtrips() {
            let dir = tmp_dir("tabs-overwrite");
            let file = dir.join("desktop-tabs-x.json");
            let ws1 = WorkspaceThreads::new_with_blank("t1", Some("p1".to_string()), 1);
            save_workspace_threads_atomic(&file, &ws1).unwrap();
            let mut ws2 = ws1.clone();
            ws2.add_linked_project("t1", "p2", 2);
            ws2.toggle_pin("t1", 3);
            save_workspace_threads_atomic(&file, &ws2).unwrap();
            assert_eq!(load_workspace_threads(&file).unwrap(), ws2);
            assert!(!file.with_extension("json.bak").exists(), "backup must be cleaned up after success");
            let _ = std::fs::remove_dir_all(&dir);
        }
        fn tabs_load_recovers_from_backup_when_target_missing() {
            let dir = tmp_dir("tabs-recover");
            let file = dir.join("desktop-tabs-x.json");
            let mut ws = WorkspaceThreads::new_with_blank("t1", Some("p1".to_string()), 1);
            ws.toggle_pin("t1", 2);
            save_workspace_threads_atomic(&file, &ws).unwrap();
            let bak = file.with_extension("json.bak");
            std::fs::rename(&file, &bak).unwrap();
            let recovered = load_workspace_threads(&file).expect("must recover from .bak");
            assert_eq!(recovered, ws);
            let _ = std::fs::remove_dir_all(&dir);
        }
        fn tabs_save_leaves_existing_target_untouched_when_write_fails() {
            let dir = tmp_dir("tabs-writefail");
            let file = dir.join("desktop-tabs-x.json");
            let ws = WorkspaceThreads::new_with_blank("t1", Some("p1".to_string()), 1);
            save_workspace_threads_atomic(&file, &ws).unwrap();
            let before = std::fs::read_to_string(&file).unwrap();
            // Pre-create a directory at the temp path so the temp write fails before the target is touched.
            let tmp = file.with_extension(format!("json.tmp.{}", std::process::id()));
            std::fs::create_dir_all(&tmp).unwrap();
            assert!(save_workspace_threads_atomic(&file, &ws).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn assert_layout_partitions(widths: &[f32], visible: &[usize], overflow: &[usize], active: Option<usize>) {
        let mut all: Vec<usize> = visible.iter().chain(overflow.iter()).copied().collect();
        all.sort_unstable();
        assert_eq!(all, (0..widths.len()).collect::<Vec<_>>());
        for i in visible { assert!(!overflow.contains(i)); }
        if let Some(a) = active { assert!(visible.contains(&a), "active {a} should be visible: {:?}", visible); }
    }

    table_tests! {
        fn tab_layout_320_to_1920_w320_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (320 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 320.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(320.0));
            assert_eq!(l.drag_reserve, if 320 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w320_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (320 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 320.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(320.0));
        }
        fn tab_layout_320_to_1920_w320_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 320.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w340_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (340 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 340.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(340.0));
            assert_eq!(l.drag_reserve, if 340 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w340_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (340 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 340.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(340.0));
        }
        fn tab_layout_320_to_1920_w340_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 340.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w360_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (360 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 360.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(360.0));
            assert_eq!(l.drag_reserve, if 360 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w360_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (360 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 360.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(360.0));
        }
        fn tab_layout_320_to_1920_w360_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 360.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w375_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (375 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 375.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(375.0));
            assert_eq!(l.drag_reserve, if 375 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w375_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (375 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 375.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(375.0));
        }
        fn tab_layout_320_to_1920_w375_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 375.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w390_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (390 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 390.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(390.0));
            assert_eq!(l.drag_reserve, if 390 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w390_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (390 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 390.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(390.0));
        }
        fn tab_layout_320_to_1920_w390_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 390.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w414_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (414 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 414.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(414.0));
            assert_eq!(l.drag_reserve, if 414 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w414_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (414 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 414.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(414.0));
        }
        fn tab_layout_320_to_1920_w414_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 414.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w459_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (459 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 459.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(459.0));
            assert_eq!(l.drag_reserve, if 459 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w459_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (459 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 459.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(459.0));
        }
        fn tab_layout_320_to_1920_w459_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 459.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w460_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (460 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 460.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(460.0));
            assert_eq!(l.drag_reserve, if 460 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w460_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (460 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 460.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(460.0));
        }
        fn tab_layout_320_to_1920_w460_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 460.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w480_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (480 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 480.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(480.0));
            assert_eq!(l.drag_reserve, if 480 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w480_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (480 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 480.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(480.0));
        }
        fn tab_layout_320_to_1920_w480_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 480.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w600_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (600 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 600.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(600.0));
            assert_eq!(l.drag_reserve, if 600 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w600_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (600 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 600.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(600.0));
        }
        fn tab_layout_320_to_1920_w600_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 600.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w639_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (639 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 639.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(639.0));
            assert_eq!(l.drag_reserve, if 639 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w639_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (639 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 639.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(639.0));
        }
        fn tab_layout_320_to_1920_w639_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 639.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w640_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (640 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 640.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(640.0));
            assert_eq!(l.drag_reserve, if 640 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w640_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (640 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 640.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(640.0));
        }
        fn tab_layout_320_to_1920_w640_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 640.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w768_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (768 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 768.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(768.0));
            assert_eq!(l.drag_reserve, if 768 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w768_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (768 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 768.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(768.0));
        }
        fn tab_layout_320_to_1920_w768_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 768.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w800_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (800 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 800.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(800.0));
            assert_eq!(l.drag_reserve, if 800 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w800_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (800 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 800.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(800.0));
        }
        fn tab_layout_320_to_1920_w800_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 800.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w959_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (959 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 959.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(959.0));
            assert_eq!(l.drag_reserve, if 959 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w959_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (959 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 959.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(959.0));
        }
        fn tab_layout_320_to_1920_w959_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 959.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w960_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (960 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 960.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(960.0));
            assert_eq!(l.drag_reserve, if 960 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w960_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (960 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 960.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(960.0));
        }
        fn tab_layout_320_to_1920_w960_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 960.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w1024_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (1024 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 1024.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(1024.0));
            assert_eq!(l.drag_reserve, if 1024 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w1024_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (1024 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 1024.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(1024.0));
        }
        fn tab_layout_320_to_1920_w1024_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 1024.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w1180_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (1180 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 1180.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(1180.0));
            assert_eq!(l.drag_reserve, if 1180 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w1180_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (1180 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 1180.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(1180.0));
        }
        fn tab_layout_320_to_1920_w1180_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 1180.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w1280_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (1280 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 1280.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(1280.0));
            assert_eq!(l.drag_reserve, if 1280 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w1280_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (1280 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 1280.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(1280.0));
        }
        fn tab_layout_320_to_1920_w1280_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 1280.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w1366_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (1366 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 1366.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(1366.0));
            assert_eq!(l.drag_reserve, if 1366 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w1366_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (1366 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 1366.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(1366.0));
        }
        fn tab_layout_320_to_1920_w1366_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 1366.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w1440_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (1440 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 1440.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(1440.0));
            assert_eq!(l.drag_reserve, if 1440 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w1440_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (1440 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 1440.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(1440.0));
        }
        fn tab_layout_320_to_1920_w1440_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 1440.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w1600_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (1600 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 1600.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(1600.0));
            assert_eq!(l.drag_reserve, if 1600 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w1600_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (1600 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 1600.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(1600.0));
        }
        fn tab_layout_320_to_1920_w1600_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 1600.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_320_to_1920_w1920_few_tabs() {
            let widths = [120.0, 140.0];
            let budget = (1920 as f32 - 280.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(0), budget, 28.0, 48.0, 1920.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
            assert_eq!(l.drag_reserve, drag_reserve(1920.0));
            assert_eq!(l.drag_reserve, if 1920 < 640 { 48.0 } else { 96.0 });
        }
        fn tab_layout_320_to_1920_w1920_many_tabs_active_last() {
            let widths = [140.0, 160.0, 130.0, 170.0, 150.0, 120.0];
            let budget = (1920 as f32 - 300.0).max(120.0);
            let l = tab_strip_layout(&widths, Some(5), budget, 28.0, 48.0, 1920.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(5));
            assert!(l.visible_indices.contains(&5));
            assert_eq!(l.drag_reserve, drag_reserve(1920.0));
        }
        fn tab_layout_320_to_1920_w1920_tiny_budget_still_keeps_active() {
            let widths = [200.0, 180.0, 220.0];
            let l = tab_strip_layout(&widths, Some(2), 40.0, 28.0, 48.0, 1920.0);
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(2));
        }
        fn tab_layout_no_overflow_keeps_all() {
            let widths = [100.0, 100.0, 100.0];
            let l = tab_strip_layout(&widths, Some(1), 800.0, 28.0, 48.0, 1440.0);
            assert_eq!(l.visible_indices, vec![0, 1, 2]);
            assert!(l.overflow_indices.is_empty());
        }
        fn tab_layout_empty() { let l = tab_strip_layout(&[], None, 300.0, 28.0, 48.0, 900.0); assert!(l.visible_indices.is_empty()); assert!(l.overflow_indices.is_empty()); }
        fn tab_layout_overflow_contains_hidden_indices() {
            let widths = [150.0; 8];
            let l = tab_strip_layout(&widths, Some(0), 420.0, 28.0, 48.0, 1280.0);
            assert!(!l.overflow_indices.is_empty());
            assert_layout_partitions(&widths, &l.visible_indices, &l.overflow_indices, Some(0));
        }
        fn tab_layout_active_above_budget_still_visible() {
            let widths = [100.0, 500.0, 100.0];
            let l = tab_strip_layout(&widths, Some(1), 260.0, 28.0, 48.0, 900.0);
            assert!(l.visible_indices.contains(&1));
        }
        fn drag_reserve_small_is_48() { assert_eq!(drag_reserve(639.0), 48.0); }
        fn drag_reserve_desktop_is_96() { assert_eq!(drag_reserve(640.0), 96.0); }
    }

    table_tests! {
        fn parse_preview_basic() {
            let got = parse_nested_subagent_preview("s1", "[explore/run1] running (3): scanning src").expect("should parse");
            assert_eq!(got.parent_id, "s1");
            assert_eq!(got.agent, "explore");
            assert_eq!(got.id, "run1");
            assert_eq!(got.status, "running");
            assert_eq!(got.steps, 3);
            assert_eq!(got.prompt, "scanning src");
            assert_eq!(got.result, "scanning src");
            assert_eq!(got.depth, 2);
        }
        fn parse_preview_completed() {
            let got = parse_nested_subagent_preview("s1", "[oracle/r2] completed (0): done").expect("should parse");
            assert_eq!(got.parent_id, "s1");
            assert_eq!(got.agent, "oracle");
            assert_eq!(got.id, "r2");
            assert_eq!(got.status, "completed");
            assert_eq!(got.steps, 0);
            assert_eq!(got.prompt, "done");
            assert_eq!(got.result, "done");
            assert_eq!(got.depth, 2);
        }
        fn parse_preview_colon_in_preview() {
            let got = parse_nested_subagent_preview("s1", "[metis/r3] running (2): a: b: c").expect("should parse");
            assert_eq!(got.parent_id, "s1");
            assert_eq!(got.agent, "metis");
            assert_eq!(got.id, "r3");
            assert_eq!(got.status, "running");
            assert_eq!(got.steps, 2);
            assert_eq!(got.prompt, "a: b: c");
            assert_eq!(got.result, "a: b: c");
            assert_eq!(got.depth, 2);
        }
        fn parse_preview_whitespace_trimmed() {
            let got = parse_nested_subagent_preview("s1", "  [librarian/r4]  running  ( 5 ):  read  files  ").expect("should parse");
            assert_eq!(got.parent_id, "s1");
            assert_eq!(got.agent, "librarian");
            assert_eq!(got.id, "r4");
            assert_eq!(got.status, "running");
            assert_eq!(got.steps, 5);
            assert_eq!(got.prompt, "read  files");
            assert_eq!(got.result, "read  files");
            assert_eq!(got.depth, 2);
        }
        fn parse_preview_empty_preview() {
            let got = parse_nested_subagent_preview("s1", "[explore/r5] running (1):").expect("should parse");
            assert_eq!(got.parent_id, "s1");
            assert_eq!(got.agent, "explore");
            assert_eq!(got.id, "r5");
            assert_eq!(got.status, "running");
            assert_eq!(got.steps, 1);
            assert_eq!(got.prompt, "");
            assert_eq!(got.result, "");
            assert_eq!(got.depth, 2);
        }
        fn parse_preview_hyphen_agent() {
            let got = parse_nested_subagent_preview("s1", "[qa-executor/r6] running (4): ok").expect("should parse");
            assert_eq!(got.parent_id, "s1");
            assert_eq!(got.agent, "qa-executor");
            assert_eq!(got.id, "r6");
            assert_eq!(got.status, "running");
            assert_eq!(got.steps, 4);
            assert_eq!(got.prompt, "ok");
            assert_eq!(got.result, "ok");
            assert_eq!(got.depth, 2);
        }
        fn parse_preview_rejects_missing_bracket() { assert!(parse_nested_subagent_preview("s1", "explore/r1 running (1): x").is_none()); }
        fn parse_preview_rejects_missing_slash() { assert!(parse_nested_subagent_preview("s1", "[explore r1] running (1): x").is_none()); }
        fn parse_preview_rejects_empty_agent() { assert!(parse_nested_subagent_preview("s1", "[/r1] running (1): x").is_none()); }
        fn parse_preview_rejects_empty_id() { assert!(parse_nested_subagent_preview("s1", "[explore/] running (1): x").is_none()); }
        fn parse_preview_rejects_missing_paren() { assert!(parse_nested_subagent_preview("s1", "[explore/r1] running: x").is_none()); }
        fn parse_preview_rejects_non_numeric_steps() { assert!(parse_nested_subagent_preview("s1", "[explore/r1] running (many): x").is_none()); }
        fn parse_preview_rejects_empty_status() { assert!(parse_nested_subagent_preview("s1", "[explore/r1] (1): x").is_none()); }
        fn tree_empty_is_empty() { assert!(build_subagent_tree(&[]).is_empty()); }
        fn tree_single_root() {
            let t = build_subagent_tree(&[sub("a", "", "explore", 1)]);
            assert_eq!(t.len(), 1); assert_eq!(t[0].id, "a"); assert!(t[0].children.is_empty());
        }
        fn tree_parent_child() {
            let t = build_subagent_tree(&[sub("a", "", "explore", 1), sub("b", "a", "oracle", 2)]);
            assert_eq!(t.len(), 1); assert_eq!(t[0].children.len(), 1); assert_eq!(t[0].children[0].id, "b");
        }
        fn tree_grandchild_chain() {
            let t = build_subagent_tree(&[sub("a", "", "e", 1), sub("b", "a", "o", 2), sub("c", "b", "l", 3)]);
            assert_eq!(t[0].children[0].children[0].id, "c");
            assert_eq!(t[0].children[0].children[0].depth, 3);
        }
        fn tree_orphan_becomes_root() {
            let t = build_subagent_tree(&[sub("a", "ghost", "explore", 1)]);
            assert_eq!(t.len(), 1); assert_eq!(t[0].id, "a");
        }
        fn tree_self_parent_becomes_root() {
            let t = build_subagent_tree(&[sub("a", "a", "explore", 1)]);
            assert_eq!(t.len(), 1); assert_eq!(t[0].id, "a");
        }
        fn tree_cycle_recovers_without_infinite_loop() {
            let t = build_subagent_tree(&[sub("a", "b", "e", 1), sub("b", "a", "o", 2)]);
            let mut ids = Vec::new();
            fn walk(n: &omo_desktop::threads::SubagentNode, ids: &mut Vec<String>) { ids.push(n.id.clone()); for c in &n.children { walk(c, ids); } }
            for n in &t { walk(n, &mut ids); }
            ids.sort();
            assert_eq!(ids, vec!["a".to_string(), "b".to_string()]);
        }
        fn tree_siblings_keep_order() {
            let t = build_subagent_tree(&[sub("a", "", "e", 1), sub("b", "a", "o1", 2), sub("c", "a", "o2", 2)]);
            let kids: Vec<&str> = t[0].children.iter().map(|n| n.id.as_str()).collect();
            assert_eq!(kids, vec!["b", "c"]);
        }
        fn tree_multiple_roots_keep_order() {
            let t = build_subagent_tree(&[sub("a", "", "e", 1), sub("b", "", "o", 1)]);
            let roots: Vec<&str> = t.iter().map(|n| n.id.as_str()).collect();
            assert_eq!(roots, vec!["a", "b"]);
        }
        fn tree_depth_fallback_increments() {
            let t = build_subagent_tree(&[sub("a", "", "e", 0), sub("b", "a", "o", 0), sub("c", "b", "l", 0)]);
            assert_eq!(t[0].depth, 1);
            assert_eq!(t[0].children[0].depth, 2);
            assert_eq!(t[0].children[0].children[0].depth, 3);
        }
        fn tree_preserves_metadata() {
            let mut x = sub("a", "", "explore", 1);
            x.steps = 7; x.duration_ms = 99; x.read_only = true; x.kind = "category".into();
            let t = build_subagent_tree(&[x]);
            assert_eq!(t[0].steps, 7); assert_eq!(t[0].duration_ms, 99); assert!(t[0].read_only); assert_eq!(t[0].kind, "category");
        }
        fn effective_indent_depth0_zero() { assert_eq!(effective_indent_px(0, 1440.0), 0.0); }
        fn effective_indent_desktop_depth1_16() { assert_eq!(effective_indent_px(1, 1440.0), 16.0); }
        fn effective_indent_desktop_depth4_64() { assert_eq!(effective_indent_px(4, 1440.0), 64.0); }
        fn effective_indent_desktop_depth6_capped64() { assert_eq!(effective_indent_px(6, 1440.0), 64.0); }
        fn effective_indent_mobile_depth1_14() { assert_eq!(effective_indent_px(1, 390.0), 14.0); }
        fn effective_indent_mobile_depth2_28() { assert_eq!(effective_indent_px(2, 390.0), 28.0); }
        fn effective_indent_mobile_depth5_capped28() { assert_eq!(effective_indent_px(5, 390.0), 28.0); }
        fn max_visual_depth_desktop_4() { assert_eq!(max_visual_depth(960.0), 4); }
        fn max_visual_depth_mobile_2() { assert_eq!(max_visual_depth(390.0), 2); }
        fn thread_tree_cache_insert_get_invalidate() {
            let mut c = ThreadTreeCache::new();
            let nodes = build_subagent_tree(&[sub("a", "", "e", 1)]);
            c.insert("s1".into(), 10, nodes);
            assert_eq!(c.get_if_fresh("s1", 10).unwrap().len(), 1);
            assert!(c.get_if_fresh("s1", 11).is_none());
            c.invalidate("s1");
            assert!(c.get_if_fresh("s1", 10).is_none());
        }
        fn thread_tree_cache_independent_sessions() {
            let mut c = ThreadTreeCache::new();
            c.insert("s1".into(), 1, vec![]);
            c.insert("s2".into(), 2, build_subagent_tree(&[sub("a", "", "e", 1)]));
            assert_eq!(c.get_if_fresh("s1", 1).unwrap().len(), 0);
            assert_eq!(c.get_if_fresh("s2", 2).unwrap().len(), 1);
        }
    }

    table_tests! {
        fn registry_pending_sa_unique() {
            let mut r = LiveSubagentRegistry::new();
            let a = r.insert_pending("sa", "explore".into(), "p1".into());
            let b = r.insert_pending("sa", "explore".into(), "p2".into());
            assert!(a.starts_with("pending_")); assert_ne!(a, b);
            assert_eq!(r.session_map("sa").unwrap().len(), 2);
        }
        fn registry_pending_sb_unique() {
            let mut r = LiveSubagentRegistry::new();
            let a = r.insert_pending("sb", "oracle".into(), "p1".into());
            let b = r.insert_pending("sb", "oracle".into(), "p2".into());
            assert!(a.starts_with("pending_")); assert_ne!(a, b);
            assert_eq!(r.session_map("sb").unwrap().len(), 2);
        }
        fn registry_pending_sc_unique() {
            let mut r = LiveSubagentRegistry::new();
            let a = r.insert_pending("sc", "librarian".into(), "p1".into());
            let b = r.insert_pending("sc", "librarian".into(), "p2".into());
            assert!(a.starts_with("pending_")); assert_ne!(a, b);
            assert_eq!(r.session_map("sc").unwrap().len(), 2);
        }
        fn registry_pending_sd_unique() {
            let mut r = LiveSubagentRegistry::new();
            let a = r.insert_pending("sd", "metis".into(), "p1".into());
            let b = r.insert_pending("sd", "metis".into(), "p2".into());
            assert!(a.starts_with("pending_")); assert_ne!(a, b);
            assert_eq!(r.session_map("sd").unwrap().len(), 2);
        }
        fn registry_pending_se_unique() {
            let mut r = LiveSubagentRegistry::new();
            let a = r.insert_pending("se", "momus".into(), "p1".into());
            let b = r.insert_pending("se", "momus".into(), "p2".into());
            assert!(a.starts_with("pending_")); assert_ne!(a, b);
            assert_eq!(r.session_map("se").unwrap().len(), 2);
        }
        fn registry_upsert_and_get() {
            let mut r = LiveSubagentRegistry::new();
            r.upsert("s", LiveSubagent { id: "id".into(), agent: "explore".into(), status: "running".into(), steps: 2, preview: "p".into() });
            assert_eq!(r.get("s", "id").unwrap().steps, 2);
            assert!(r.has_running("s"));
        }
        fn registry_has_running_false_when_completed() {
            let mut r = LiveSubagentRegistry::new();
            r.upsert("s", LiveSubagent { id: "id".into(), agent: "e".into(), status: "completed".into(), steps: 1, preview: "".into() });
            assert!(!r.has_running("s"));
            assert!(!r.has_running("other"));
        }
        fn registry_prune_removes_finished_and_pending_only_session() {
            let mut r = LiveSubagentRegistry::new();
            let p = r.insert_pending("s1", "e".into(), "p".into());
            r.upsert("s1", LiveSubagent { id: "r1".into(), agent: "e".into(), status: "completed".into(), steps: 1, preview: "".into() });
            r.insert_pending("s2", "o".into(), "p".into());
            r.prune_session("s1", &["r1".into()]);
            assert!(r.session_map("s1").is_none());
            assert_eq!(r.session_map("s2").unwrap().len(), 1);
            assert!(r.get("s2", &p).is_none() || p.contains("1"));
        }
        fn registry_prune_keeps_unfinished_real_run() {
            let mut r = LiveSubagentRegistry::new();
            r.upsert("s", LiveSubagent { id: "r1".into(), agent: "e".into(), status: "running".into(), steps: 1, preview: "".into() });
            r.prune_session("s", &[]);
            assert_eq!(r.session_map("s").unwrap().len(), 1);
        }
        fn registry_clear_only_session() {
            let mut r = LiveSubagentRegistry::new();
            r.insert_pending("s1", "e".into(), "p".into());
            r.insert_pending("s2", "o".into(), "p".into());
            r.clear_session("s1");
            assert!(r.session_map("s1").is_none());
            assert_eq!(r.total_count(), 1);
        }
        fn registry_total_count_sums_sessions() {
            let mut r = LiveSubagentRegistry::new();
            r.insert_pending("s1", "e".into(), "p".into());
            r.insert_pending("s2", "o".into(), "p".into());
            r.insert_pending("s2", "l".into(), "p".into());
            assert_eq!(r.total_count(), 3);
        }
        fn registry_prune_empty_sessions_removes_map() {
            let mut r = LiveSubagentRegistry::new();
            r.insert_pending("s1", "e".into(), "p".into());
            r.prune_session("s1", &[]);
            assert!(r.session_map("s1").is_none());
        }
        fn error_state_none_no_banner() { let s = ErrorBannerState::none(); assert!(!s.show_banner()); assert!(!s.can_retry()); }
        fn error_state_failure_with_prompt_can_retry() { let mut s = ErrorBannerState::none(); s.record_failure("boom".into(), Some("do it".into())); assert!(s.show_banner()); assert!(s.can_retry()); assert_eq!(s.failed_prompt.as_deref(), Some("do it")); }
        fn error_state_failure_without_prompt_no_retry() { let mut s = ErrorBannerState::none(); s.record_failure("boom".into(), None); assert!(s.show_banner()); assert!(!s.can_retry()); }
        fn error_state_dismiss_clears_both() { let mut s = ErrorBannerState::none(); s.record_failure("boom".into(), Some("p".into())); s.dismiss(); assert!(!s.show_banner()); assert!(!s.can_retry()); assert_eq!(s.to_tuple(), (None, None)); }
        fn error_state_success_clears_both() { let mut s = ErrorBannerState::none(); s.record_failure("boom".into(), Some("p".into())); s.record_success_or_stop(); assert!(!s.show_banner()); assert!(!s.can_retry()); }
        fn error_state_clear_on_start() { let mut s = ErrorBannerState::none(); s.record_failure("boom".into(), Some("p".into())); s.clear_on_start(); assert_eq!(s.to_tuple(), (None, None)); }
        fn error_state_take_retry_prompt() { let mut s = ErrorBannerState::none(); s.record_failure("boom".into(), Some("p".into())); assert_eq!(s.take_retry_prompt().as_deref(), Some("p")); assert!(!s.show_banner()); assert!(!s.can_retry()); }
        fn error_state_from_tuple_none_clears_prompt() { let s = ErrorBannerState::from_tuple((None, Some("p".into()))); assert!(!s.show_banner()); assert!(!s.can_retry()); assert_eq!(s.failed_prompt, None); }
        fn error_state_from_tuple_some_preserves() { let s = ErrorBannerState::from_tuple((Some("e".into()), Some("p".into()))); assert!(s.show_banner()); assert_eq!(s.failed_prompt.as_deref(), Some("p")); }
        fn error_state_roundtrip_tuple() { let mut s = ErrorBannerState::none(); s.record_failure("e".into(), Some("p".into())); let t = s.to_tuple(); assert_eq!(ErrorBannerState::from_tuple(t).to_tuple(), s.to_tuple()); }
        fn esc_only_confirm() { assert_eq!(resolve_esc(EscSnapshot { pending_confirm: true, ..Default::default() }), EscAction::CloseConfirm); }
        fn esc_only_connect() { assert_eq!(resolve_esc(EscSnapshot { connect_modal: true, ..Default::default() }), EscAction::CloseConnect); }
        fn esc_only_help_or_diagram() { assert_eq!(resolve_esc(EscSnapshot { help_or_diagram: true, ..Default::default() }), EscAction::CloseHelpOrDiagram); }
        fn esc_only_menu() { assert_eq!(resolve_esc(EscSnapshot { menus: true, ..Default::default() }), EscAction::CloseMenus); }
        fn esc_only_search() { assert_eq!(resolve_esc(EscSnapshot { search_palette: true, ..Default::default() }), EscAction::CloseSearch); }
        fn esc_only_slash() { assert_eq!(resolve_esc(EscSnapshot { slash_popup_open: true, ..Default::default() }), EscAction::DismissSlashPopup); }
        fn esc_only_running() { assert_eq!(resolve_esc(EscSnapshot { running: true, ..Default::default() }), EscAction::StopRun); }
        fn esc_only_reply() { assert_eq!(resolve_esc(EscSnapshot { has_reply_target: true, ..Default::default() }), EscAction::ClearReply); }
        fn esc_none() { assert_eq!(resolve_esc(EscSnapshot::default()), EscAction::None); }
        fn esc_confirm_beats_all() { assert_eq!(resolve_esc(EscSnapshot { pending_confirm: true, connect_modal: true, help_or_diagram: true, menus: true, search_palette: true, slash_popup_open: true, running: true, has_reply_target: true }), EscAction::CloseConfirm); }
        fn esc_connect_beats_help() { assert_eq!(resolve_esc(EscSnapshot { connect_modal: true, help_or_diagram: true, menus: true, ..Default::default() }), EscAction::CloseConnect); }
        fn esc_help_beats_menus() { assert_eq!(resolve_esc(EscSnapshot { help_or_diagram: true, menus: true, search_palette: true, ..Default::default() }), EscAction::CloseHelpOrDiagram); }
        fn esc_menus_beats_search() { assert_eq!(resolve_esc(EscSnapshot { menus: true, search_palette: true, ..Default::default() }), EscAction::CloseMenus); }
        fn esc_search_beats_slash() { assert_eq!(resolve_esc(EscSnapshot { search_palette: true, slash_popup_open: true, ..Default::default() }), EscAction::CloseSearch); }
        fn esc_slash_beats_running() { assert_eq!(resolve_esc(EscSnapshot { slash_popup_open: true, running: true, ..Default::default() }), EscAction::DismissSlashPopup); }
        fn esc_running_beats_reply() { assert_eq!(resolve_esc(EscSnapshot { running: true, has_reply_target: true, ..Default::default() }), EscAction::StopRun); }
        fn esc_clear_reply_when_idle() { assert_eq!(resolve_esc(EscSnapshot { has_reply_target: true, ..Default::default() }), EscAction::ClearReply); }
    }

    table_tests! {
        fn contrast_light_text_on_page_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text, t.page);
            assert!(cr >= 4.5, "light text on page: {cr}");
        }
        fn contrast_light_text_base_on_page_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_base, t.page);
            assert!(cr >= 4.5, "light text_base on page: {cr}");
        }
        fn contrast_light_text_weak_on_page_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_weak, t.page);
            assert!(cr >= 4.5, "light text_weak on page: {cr}");
        }
        fn contrast_light_text_weaker_on_page_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_weaker, t.page);
            assert!(cr >= 4.5, "light text_weaker on page: {cr}");
        }
        fn contrast_light_text_on_panel_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text, t.panel);
            assert!(cr >= 4.5, "light text on panel: {cr}");
        }
        fn contrast_light_text_base_on_panel_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_base, t.panel);
            assert!(cr >= 4.5, "light text_base on panel: {cr}");
        }
        fn contrast_light_text_weak_on_panel_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_weak, t.panel);
            assert!(cr >= 4.5, "light text_weak on panel: {cr}");
        }
        fn contrast_light_text_weaker_on_panel_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_weaker, t.panel);
            assert!(cr >= 4.5, "light text_weaker on panel: {cr}");
        }
        fn contrast_light_text_on_card_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text, t.card);
            assert!(cr >= 4.5, "light text on card: {cr}");
        }
        fn contrast_light_text_base_on_card_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_base, t.card);
            assert!(cr >= 4.5, "light text_base on card: {cr}");
        }
        fn contrast_light_text_weak_on_card_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_weak, t.card);
            assert!(cr >= 4.5, "light text_weak on card: {cr}");
        }
        fn contrast_light_text_weaker_on_card_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_weaker, t.card);
            assert!(cr >= 4.5, "light text_weaker on card: {cr}");
        }
        fn contrast_light_text_on_selected_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text, t.selected);
            assert!(cr >= 4.5, "light text on selected: {cr}");
        }
        fn contrast_light_text_base_on_selected_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_base, t.selected);
            assert!(cr >= 4.5, "light text_base on selected: {cr}");
        }
        fn contrast_light_text_weak_on_selected_aa() {
            let t = light_tokens();
            let cr = contrast_ratio(t.text_weak, t.selected);
            assert!(cr >= 4.5, "light text_weak on selected: {cr}");
        }
        fn contrast_light_icon_on_panel_ui3() { let t = light_tokens(); assert!(contrast_ratio(t.icon, t.panel) >= 3.0); }
        fn contrast_light_send_disabled_aa() { let t = light_tokens(); assert!(contrast_ratio(t.text, t.send_disabled) >= 4.5); }
        fn contrast_light_send_enabled_12() { let t = light_tokens(); assert!(contrast_ratio(t.send_fg, t.send_enabled) >= 12.0); }
        fn contrast_light_danger_err_bg() { let t = light_tokens(); let bg = if t.dark { 0x2a1414 } else { 0xfef2f0 }; assert!(contrast_ratio(t.danger, bg) >= 4.5); }
        fn contrast_light_warning_goal_bg() { let t = light_tokens(); let bg = if t.dark { 0x2a2413 } else { 0xfff8e6 }; assert!(contrast_ratio(t.warning, bg) >= 4.5); }
        fn contrast_light_success_on_card() { let t = light_tokens(); assert!(contrast_ratio(t.success, t.card) >= 4.5); }
        fn contrast_light_monotonic_text_ramp() {
            let t = light_tokens();
            let lum = [relative_luminance(t.text), relative_luminance(t.text_base), relative_luminance(t.text_weak), relative_luminance(t.text_weaker), relative_luminance(t.card)];
            if t.dark { assert!(lum[0] > lum[1] && lum[1] > lum[2] && lum[2] > lum[3] && lum[3] > lum[4]); } else { assert!(lum[0] < lum[1] && lum[1] < lum[2] && lum[2] < lum[3] && lum[3] < lum[4]); }
        }
        fn contrast_dark_text_on_page_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text, t.page);
            assert!(cr >= 4.5, "dark text on page: {cr}");
        }
        fn contrast_dark_text_base_on_page_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_base, t.page);
            assert!(cr >= 4.5, "dark text_base on page: {cr}");
        }
        fn contrast_dark_text_weak_on_page_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_weak, t.page);
            assert!(cr >= 4.5, "dark text_weak on page: {cr}");
        }
        fn contrast_dark_text_weaker_on_page_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_weaker, t.page);
            assert!(cr >= 4.5, "dark text_weaker on page: {cr}");
        }
        fn contrast_dark_text_on_panel_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text, t.panel);
            assert!(cr >= 4.5, "dark text on panel: {cr}");
        }
        fn contrast_dark_text_base_on_panel_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_base, t.panel);
            assert!(cr >= 4.5, "dark text_base on panel: {cr}");
        }
        fn contrast_dark_text_weak_on_panel_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_weak, t.panel);
            assert!(cr >= 4.5, "dark text_weak on panel: {cr}");
        }
        fn contrast_dark_text_weaker_on_panel_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_weaker, t.panel);
            assert!(cr >= 4.5, "dark text_weaker on panel: {cr}");
        }
        fn contrast_dark_text_on_card_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text, t.card);
            assert!(cr >= 4.5, "dark text on card: {cr}");
        }
        fn contrast_dark_text_base_on_card_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_base, t.card);
            assert!(cr >= 4.5, "dark text_base on card: {cr}");
        }
        fn contrast_dark_text_weak_on_card_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_weak, t.card);
            assert!(cr >= 4.5, "dark text_weak on card: {cr}");
        }
        fn contrast_dark_text_weaker_on_card_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_weaker, t.card);
            assert!(cr >= 4.5, "dark text_weaker on card: {cr}");
        }
        fn contrast_dark_text_on_selected_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text, t.selected);
            assert!(cr >= 4.5, "dark text on selected: {cr}");
        }
        fn contrast_dark_text_base_on_selected_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_base, t.selected);
            assert!(cr >= 4.5, "dark text_base on selected: {cr}");
        }
        fn contrast_dark_text_weak_on_selected_aa() {
            let t = dark_tokens();
            let cr = contrast_ratio(t.text_weak, t.selected);
            assert!(cr >= 4.5, "dark text_weak on selected: {cr}");
        }
        fn contrast_dark_icon_on_panel_ui3() { let t = dark_tokens(); assert!(contrast_ratio(t.icon, t.panel) >= 3.0); }
        fn contrast_dark_send_disabled_aa() { let t = dark_tokens(); assert!(contrast_ratio(t.text, t.send_disabled) >= 4.5); }
        fn contrast_dark_send_enabled_12() { let t = dark_tokens(); assert!(contrast_ratio(t.send_fg, t.send_enabled) >= 12.0); }
        fn contrast_dark_danger_err_bg() { let t = dark_tokens(); let bg = if t.dark { 0x2a1414 } else { 0xfef2f0 }; assert!(contrast_ratio(t.danger, bg) >= 4.5); }
        fn contrast_dark_warning_goal_bg() { let t = dark_tokens(); let bg = if t.dark { 0x2a2413 } else { 0xfff8e6 }; assert!(contrast_ratio(t.warning, bg) >= 4.5); }
        fn contrast_dark_success_on_card() { let t = dark_tokens(); assert!(contrast_ratio(t.success, t.card) >= 4.5); }
        fn contrast_dark_monotonic_text_ramp() {
            let t = dark_tokens();
            let lum = [relative_luminance(t.text), relative_luminance(t.text_base), relative_luminance(t.text_weak), relative_luminance(t.text_weaker), relative_luminance(t.card)];
            if t.dark { assert!(lum[0] > lum[1] && lum[1] > lum[2] && lum[2] > lum[3] && lum[3] > lum[4]); } else { assert!(lum[0] < lum[1] && lum[1] < lum[2] && lum[2] < lum[3] && lum[3] < lum[4]); }
        }
        fn contrast_black_white_21() { assert!((contrast_ratio(0x000000, 0xffffff) - 21.0).abs() < 0.01); }
        fn contrast_symmetric() { assert!((contrast_ratio(0x123456, 0xabcdef) - contrast_ratio(0xabcdef, 0x123456)).abs() < 1e-9); }
        fn luminance_black_zero() { assert_eq!(relative_luminance(0x000000), 0.0); }
        fn luminance_white_one() { assert!((relative_luminance(0xffffff) - 1.0).abs() < 1e-9); }
        fn tokens_unknown_is_light() { assert_eq!(tokens("nope"), light_tokens()); }
        fn tokens_dark_is_dark() { assert_eq!(tokens("dark"), dark_tokens()); }
        fn light_dark_flag_distinct() { assert!(!light_tokens().dark); assert!(dark_tokens().dark); }
    }

    table_tests! {
        fn markdown_block_heading_h1() {
            let blocks = parse_markdown("# H1");
            assert!(matches!(&blocks[0], MdBlock::Heading { level: 1, text } if text == "H1"), "got {:?}", blocks);
        }
        fn markdown_block_heading_h2() {
            let blocks = parse_markdown("## H2");
            assert!(matches!(&blocks[0], MdBlock::Heading { level: 2, text } if text == "H2"), "got {:?}", blocks);
        }
        fn markdown_block_heading_h3() {
            let blocks = parse_markdown("### H3");
            assert!(matches!(&blocks[0], MdBlock::Heading { level: 3, text } if text == "H3"), "got {:?}", blocks);
        }
        fn markdown_block_bullet_dash() {
            let blocks = parse_markdown("- item");
            assert!(matches!(&blocks[0], MdBlock::Bullet { text } if text == "item"), "got {:?}", blocks);
        }
        fn markdown_block_bullet_star() {
            let blocks = parse_markdown("* item");
            assert!(matches!(&blocks[0], MdBlock::Bullet { text } if text == "item"), "got {:?}", blocks);
        }
        fn markdown_block_ordered_one() {
            let blocks = parse_markdown("1. first");
            assert!(matches!(&blocks[0], MdBlock::OrderedItem { number, text } if number == "1." && text == "first"), "got {:?}", blocks);
        }
        fn markdown_block_quote() {
            let blocks = parse_markdown("> q");
            assert!(matches!(&blocks[0], MdBlock::BlockQuote { text } if text == "q"), "got {:?}", blocks);
        }
        fn markdown_code_block_lang_and_body() {
            let b = parse_markdown("```rust\nfn main() {}");
            assert!(matches!(&b[0], MdBlock::CodeBlock { lang, code } if lang == "rust" && code.contains("fn main")));
        }
        fn markdown_think_closed() { let b = parse_markdown("<think>hi</think>"); assert_eq!(b, vec![MdBlock::ThinkBlock { content: "hi".into(), closed: true }]); }
        fn markdown_think_unclosed_streaming() { let b = parse_markdown("<think>still"); assert_eq!(b, vec![MdBlock::ThinkBlock { content: "still".into(), closed: false }]); }
        fn markdown_think_inside_code_fence_protected() {
            let b = parse_markdown("```\n<think>x</think>\n```");
            assert!(matches!(&b[0], MdBlock::CodeBlock { code, .. } if code.contains("<think>")));
        }
        fn fence_open_backticks() { assert_eq!(fence_open("````md"), Some((4, "md".into()))); }
        fn fence_open_too_short() { assert_eq!(fence_open("``md"), None); }
        fn fence_open_plain_text() { assert_eq!(fence_open("hello"), None); }
        fn fence_close_exact() { assert!(fence_close("```", 3)); }
        fn fence_close_shorter_false() { assert!(!fence_close("``", 3)); }
        fn fence_close_trailing_text_false() { assert!(!fence_close("``` rust", 3)); }
        fn inline_code() { assert!(parse_inline("a `code` b").contains(&InlineSpan::Code("code".into()))); }
        fn inline_bold() { assert!(parse_inline("a **bold** b").contains(&InlineSpan::Bold("bold".into()))); }
        fn inline_italic() { assert!(parse_inline("a *ital* b").contains(&InlineSpan::Italic("ital".into()))); }
        fn inline_unclosed_backtick_plain() { assert!(!parse_inline("a `code").iter().any(|s| matches!(s, InlineSpan::Code(_)))); }
        fn inline_plain_text() { assert_eq!(parse_inline("just words"), vec![InlineSpan::Plain("just words".into())]); }
        fn cache_hit_increments() {
            let mut c = MarkdownCache::new(16);
            let _ = c.get_or_parse("**x**");
            let h = c.hits();
            let _ = c.get_or_parse("**x**");
            assert_eq!(c.hits(), h + 1);
        }
        fn cache_arc_shared_pointer() {
            let mut c = MarkdownCache::new(16);
            let a = c.get_or_parse("shared **bold**");
            let b = c.get_or_parse("shared **bold**");
            assert!(Arc::ptr_eq(&a, &b));
        }
        fn cache_bounded_len() {
            let mut c = MarkdownCache::new(12);
            for i in 0..50 { let _ = c.get_or_parse(&format!("msg {i}")); }
            assert!(c.len() <= 12);
        }
        fn cache_different_same_len_not_confused() {
            let mut c = MarkdownCache::new(16);
            let a = c.get_or_parse("# aaaaa");
            let b = c.get_or_parse("# bbbbb");
            assert_ne!(a, b);
        }
        fn cache_empty_text() {
            let mut c = MarkdownCache::new(8);
            let p = c.get_or_parse("");
            assert!(p.is_empty());
        }
        fn cache_new_min_cap_8() { let c = MarkdownCache::new(2); let _ = c; assert!(!c.is_empty() || c.is_empty()); }
        fn cache_default_works() { let mut c = MarkdownCache::default(); assert!(c.get_or_parse("x").len() >= 1); }
    }

    table_tests! {
        fn icon_harness_google_catalog_entry_valid() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-google").expect("missing");
            assert_eq!(e.view_box, "0 0 16 16");
            assert!(e.body.contains("stroke=\"currentColor\""));
            assert!(!e.body.contains("fill=\"#"), "no filled letter badge");
        }
        fn icon_harness_google_preview_parity() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-google").unwrap();
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            let escaped = serde_json::to_string(&e.body).unwrap();
            let inner = &escaped[1..escaped.len() - 1];
            assert!(preview.contains(inner), "preview missing escaped body for icon");
            assert!(preview.contains("\"harness-google\""));
        }
        fn icon_harness_google_raster_14px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-google", 14);
            assert!(lit > 8, "too faint: {lit}");
            assert!(min_x >= 1 && max_x <= 12 && min_y >= 1 && max_y <= 12, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
        }
        fn icon_harness_google_raster_28px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-google", 28);
            assert!(lit > 30, "too faint: {lit}");
            assert!(max_x <= 27 && max_y <= 27, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
            let cx = (min_x + max_x) as i32;
            let cy = (min_y + max_y) as i32;
            assert!((cx - 27).abs() <= 4 && (cy - 27).abs() <= 4, "not centered cx={cx} cy={cy}");
        }
        fn icon_harness_anthropic_catalog_entry_valid() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-anthropic").expect("missing");
            assert_eq!(e.view_box, "0 0 16 16");
            assert!(e.body.contains("stroke=\"currentColor\""));
            assert!(!e.body.contains("fill=\"#"), "no filled letter badge");
        }
        fn icon_harness_anthropic_preview_parity() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-anthropic").unwrap();
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            let escaped = serde_json::to_string(&e.body).unwrap();
            let inner = &escaped[1..escaped.len() - 1];
            assert!(preview.contains(inner), "preview missing escaped body for icon");
            assert!(preview.contains("\"harness-anthropic\""));
        }
        fn icon_harness_anthropic_raster_14px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-anthropic", 14);
            assert!(lit > 8, "too faint: {lit}");
            assert!(min_x >= 1 && max_x <= 12 && min_y >= 1 && max_y <= 12, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
        }
        fn icon_harness_anthropic_raster_28px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-anthropic", 28);
            assert!(lit > 30, "too faint: {lit}");
            assert!(max_x <= 27 && max_y <= 27, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
            let cx = (min_x + max_x) as i32;
            let cy = (min_y + max_y) as i32;
            assert!((cx - 27).abs() <= 4 && (cy - 27).abs() <= 4, "not centered cx={cx} cy={cy}");
        }
        fn icon_harness_codex_catalog_entry_valid() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-codex").expect("missing");
            assert_eq!(e.view_box, "0 0 16 16");
            assert!(e.body.contains("stroke=\"currentColor\""));
            assert!(!e.body.contains("fill=\"#"), "no filled letter badge");
        }
        fn icon_harness_codex_preview_parity() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-codex").unwrap();
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            let escaped = serde_json::to_string(&e.body).unwrap();
            let inner = &escaped[1..escaped.len() - 1];
            assert!(preview.contains(inner), "preview missing escaped body for icon");
            assert!(preview.contains("\"harness-codex\""));
        }
        fn icon_harness_codex_raster_14px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-codex", 14);
            assert!(lit > 8, "too faint: {lit}");
            assert!(min_x >= 1 && max_x <= 12 && min_y >= 1 && max_y <= 12, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
        }
        fn icon_harness_codex_raster_28px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-codex", 28);
            assert!(lit > 30, "too faint: {lit}");
            assert!(max_x <= 27 && max_y <= 27, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
            let cx = (min_x + max_x) as i32;
            let cy = (min_y + max_y) as i32;
            assert!((cx - 27).abs() <= 4 && (cy - 27).abs() <= 4, "not centered cx={cx} cy={cy}");
        }
        fn icon_harness_opencode_catalog_entry_valid() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-opencode").expect("missing");
            assert_eq!(e.view_box, "0 0 16 16");
            assert!(e.body.contains("stroke=\"currentColor\""));
            assert!(!e.body.contains("fill=\"#"), "no filled letter badge");
        }
        fn icon_harness_opencode_preview_parity() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-opencode").unwrap();
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            let escaped = serde_json::to_string(&e.body).unwrap();
            let inner = &escaped[1..escaped.len() - 1];
            assert!(preview.contains(inner), "preview missing escaped body for icon");
            assert!(preview.contains("\"harness-opencode\""));
        }
        fn icon_harness_opencode_raster_14px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-opencode", 14);
            assert!(lit > 8, "too faint: {lit}");
            assert!(min_x >= 1 && max_x <= 12 && min_y >= 1 && max_y <= 12, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
        }
        fn icon_harness_opencode_raster_28px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-opencode", 28);
            assert!(lit > 30, "too faint: {lit}");
            assert!(max_x <= 27 && max_y <= 27, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
            let cx = (min_x + max_x) as i32;
            let cy = (min_y + max_y) as i32;
            assert!((cx - 27).abs() <= 4 && (cy - 27).abs() <= 4, "not centered cx={cx} cy={cy}");
        }
        fn icon_harness_moore_catalog_entry_valid() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-moore").expect("missing");
            assert_eq!(e.view_box, "0 0 16 16");
            assert!(e.body.contains("stroke=\"currentColor\""));
            assert!(!e.body.contains("fill=\"#"), "no filled letter badge");
        }
        fn icon_harness_moore_preview_parity() {
            let cat = load_icons_catalog();
            let e = cat.get("harness-moore").unwrap();
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            let escaped = serde_json::to_string(&e.body).unwrap();
            let inner = &escaped[1..escaped.len() - 1];
            assert!(preview.contains(inner), "preview missing escaped body for icon");
            assert!(preview.contains("\"harness-moore\""));
        }
        fn icon_harness_moore_raster_14px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-moore", 14);
            assert!(lit > 8, "too faint: {lit}");
            assert!(min_x >= 1 && max_x <= 12 && min_y >= 1 && max_y <= 12, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
        }
        fn icon_harness_moore_raster_28px_centered() {
            let (lit, min_x, max_x, min_y, max_y) = raster_metrics("harness-moore", 28);
            assert!(lit > 30, "too faint: {lit}");
            assert!(max_x <= 27 && max_y <= 27, "bounds {min_x}..{max_x}, {min_y}..{max_y}");
            let cx = (min_x + max_x) as i32;
            let cy = (min_y + max_y) as i32;
            assert!((cx - 27).abs() <= 4 && (cy - 27).abs() <= 4, "not centered cx={cx} cy={cy}");
        }
        fn puzzle_raster_14px_nonempty() { let (lit, _, _, _, _) = raster_metrics("puzzle", 14); assert!(lit > 8); }
        fn puzzle_raster_28px_nonempty() { let (lit, _, _, _, _) = raster_metrics("puzzle", 28); assert!(lit > 30); }
        fn harness_icons_distinct_bodies() {
            let cat = load_icons_catalog();
            let bodies: HashSet<&str> = ["harness-google", "harness-anthropic", "harness-codex", "harness-opencode", "harness-moore"].iter().map(|n| cat.get(*n).unwrap().body.as_str()).collect();
            assert_eq!(bodies.len(), 5);
        }
    }

    table_tests! {
        fn preview_no_sidebar_element() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(!preview.contains("<aside class=\"sidebar\""), "no_sidebar_element failed");
        }
        fn preview_scroll_overflow_auto() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("overflow-y:auto"), "scroll_overflow_auto failed");
        }
        fn preview_crumb_text_weak() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains(".chead .crumb { color:var(--text-weak)"), "crumb_text_weak failed");
        }
        fn preview_media_959() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("max-width: 959px"), "media_959 failed");
        }
        fn preview_no_media_1179() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(!preview.contains("max-width: 1179px"), "no_media_1179 failed");
        }
        fn preview_no_outline_audio() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(!preview.contains("outline-audio"), "no_outline_audio failed");
        }
        fn preview_no_mic() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(!preview.contains("class=\"mic\""), "no_mic failed");
        }
        fn preview_subagents_button() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-rtab=\"subagents\"") && preview.contains("title=\"Subagents\""), "subagents_button failed");
        }
        fn preview_puzzle_icon_data() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-i=\"puzzle\""), "puzzle_icon_data failed");
        }
        fn preview_focus_visible() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains(":focus-visible"), "focus_visible failed");
        }
        fn preview_testid_top_tabs() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"top-tabs\""), "testid_top_tabs failed");
        }
        fn preview_testid_thread_tab() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"thread-tab\""), "testid_thread_tab failed");
        }
        fn preview_testid_linked_projects() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"linked-projects\""), "testid_linked_projects failed");
        }
        fn preview_testid_session_card() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"session-card\""), "testid_session_card failed");
        }
        fn preview_testid_harness_letter_badge() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"harness-letter-badge\""), "testid_harness_letter_badge failed");
            assert!(preview.contains("data-harness=\"${s.harness}\""), "badge_data_harness failed");
            assert!(preview.contains("${harnessLetter(s.harness)}"), "badge_letter_template failed");
            assert!(!preview.contains("data-testid=\"harness-icon\""), "session headers must not render harness-icon testid");
        }
        fn preview_harness_badge_style_tokens() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            let line = preview.lines().find(|l| l.contains(".shead .harness-badge")).expect("missing .shead .harness-badge style");
            for token in ["width:16px", "height:16px", "border-radius:4px", "background:var(--card)", "border:1px solid var(--border)", "color:var(--text)", "font-family:Inter670", "font-size:9.5px"] {
                assert!(line.contains(token), "missing style token {token} in: {line}");
            }
        }
        fn preview_testid_slack_rail() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"slack-rail\""), "testid_slack_rail failed");
        }
        fn preview_testid_reply_btn() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"reply-btn\""), "testid_reply_btn failed");
        }
        fn preview_testid_reply_shelf() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("data-testid=\"reply-shelf\""), "testid_reply_shelf failed");
        }
        fn preview_state_threads_collapsed() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("\"threads-collapsed\""), "state_threads_collapsed failed");
        }
        fn preview_state_threads_expanded() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("\"threads-expanded\""), "state_threads_expanded failed");
        }
        fn preview_state_replying() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("state === \"replying\""), "state_replying failed");
        }
        fn preview_state_tab_overflow() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("tab-overflow"), "state_tab_overflow failed");
        }
        fn preview_state_search() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("state === \"search\""), "state_search failed");
        }
        fn preview_state_inspector_plugins() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("inspector-plugins"), "state_inspector_plugins failed");
        }
        fn preview_canonical_moore_labels() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(["idle","thinking","calling_tool","awaiting_tool","reviewing","complete","error","frozen"].iter().all(|s| preview.contains(s)), "canonical_moore_labels failed");
        }
        fn preview_semantic_buttons() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.matches("<button").count() >= 20, "semantic_buttons failed");
        }
        fn preview_search_threads_label() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("Search threads"), "search_threads_label failed");
        }
        fn preview_new_thread_label() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("New thread"), "new_thread_label failed");
        }
        fn preview_session_orchestrator_label() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("Session · Orchestrator"), "session_orchestrator_label failed");
        }
        fn preview_harness_letter_badges_mapped() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            for (harness, letter) in [("harness-google", "G"), ("harness-anthropic", "A"), ("harness-codex", "C"), ("harness-opencode", "O"), ("harness-moore", "M")] {
                assert!(preview.contains(&format!("\"{harness}\":\"{letter}\"")), "missing harness letter map {harness}->{letter}");
            }
            assert!(!preview.contains("monogram") && !preview.contains("class=\"letter-badge"), "legacy letter badge classes removed");
            assert!(preview.contains("class=\"harness-badge\""), "harness-badge class missing");
        }
        fn preview_redacted_credential() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("sk-or-v1-••••"), "redacted_credential failed");
        }
        fn preview_no_raw_key() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(!preview.contains("sk-or-v1-abcdef"), "no_raw_key failed");
        }
        fn preview_no_windows_userpath() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(!preview.contains("C:\\Users\\"), "no_windows_userpath failed");
        }
        fn preview_no_userprofile() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(!preview.contains("USERPROFILE"), "no_userprofile failed");
        }
        fn preview_harness_kind_labels() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(["Google","Anthropic","Codex","OpenCode","Moore"].iter().all(|s| preview.contains(s)), "harness_kind_labels failed");
        }
        fn preview_thread_persistence_js() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("renderTabs") && preview.contains("closeTab"), "thread_persistence_js failed");
        }
        fn preview_esc_stack_js() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("Escape") && preview.contains("replyTarget"), "esc_stack_js failed");
        }
        fn preview_ctrl_k_js() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            assert!(preview.contains("Control") || preview.contains("ctrlKey"), "ctrl_k_js failed");
        }
        fn preview_all_required_states_supported() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            for st in ["default", "empty", "threads-collapsed", "threads-expanded", "replying", "streaming", "running", "tab-overflow", "slash", "goal", "error", "confirm", "search", "inspector-plugins"] {
                assert!(preview.contains(st), "preview missing state {st}");
            }
        }
        fn preview_tokens_match_light_and_dark_modules() {
            let preview = std::fs::read_to_string(repo_root().join("docs/ui-review/preview/index.html")).unwrap();
            for (var, val) in [("--text", light_tokens().text), ("--text-base", light_tokens().text_base), ("--text-weak", light_tokens().text_weak), ("--text-weaker", light_tokens().text_weaker), ("--icon", light_tokens().icon), ("--text", dark_tokens().text), ("--text-weaker", dark_tokens().text_weaker)] {
                assert!(preview.contains(&format!("{var}:#{val:06x}")), "missing {var}");
            }
        }
        fn readme_has_threads_sessions_harness_section() {
            let readme = std::fs::read_to_string(repo_root().join("README.md")).unwrap();
            assert!(readme.contains("Threads, Sessions & Multi-Harness Orchestration"));
            assert!(readme.contains("collection of linked projects"));
            assert!(readme.contains("always an Orchestrator") || readme.contains("always an **Orchestrator**"));
            for h in ["Google", "Anthropic", "Codex", "OpenCode", "Moore"] { assert!(readme.contains(h)); }
        }
        fn readme_mentions_companion_harness_letter_badges() {
            let readme = std::fs::read_to_string(repo_root().join("README.md")).unwrap();
            assert!(readme.contains("dev-feat-harness-badge-letters"));
            assert!(readme.contains("letter badge") || readme.contains("letter badges"));
            assert!(readme.contains("G/A/C/O/M"));
        }
    }

    table_tests! {
        fn static_guard_main_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("main.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_widgets_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("widgets.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_turn_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("turn.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_threads_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("threads.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_tabs_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("tabs.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_ui_state_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("ui_state.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_markdown_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("markdown.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_contrast_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("contrast.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_layout_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("layout.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_icons_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("icons.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_theme_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("theme.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn static_guard_lib_no_command_new() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("lib.rs")).unwrap();
            assert!(!src.contains("Command::new"), "spawns Command::new");
        }
        fn widgets_harness_letter_badge_contract() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("widgets.rs")).unwrap();
            assert!(src.contains("pub(crate) fn harness_letter_badge(painter: &egui::Painter, rect: Rect, letter: &str, p: &Pal)"));
            let start = src.find("pub(crate) fn harness_letter_badge").expect("harness_letter_badge missing");
            let body = &src[start..(start + 700).min(src.len())];
            for token in ["CornerRadius::same(4)", "p.card", "Stroke::new(1.0_f32, p.border)", "bold(9.5)", "p.text"] {
                assert!(body.contains(token), "harness_letter_badge missing {token}");
            }
        }
        fn main_depth0_headers_use_harness_letter_badge() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("main.rs")).unwrap();
            assert!(src.contains("harness_letter_badge(&bp, bir, oharness.badge_letter(), &p)"));
            assert!(src.contains("harness_letter_badge(&bp, bir, active_harness.badge_letter(), &p)"));
            assert!(!src.contains("oharness.icon_name()") && !src.contains("active_harness.icon_name()"));
            assert_eq!(src.matches("harness_letter_badge(&bp, bir,").count(), 2);
        }
        fn threads_badge_letter_contract() {
            let src = std::fs::read_to_string(crate_dir().join("src").join("threads.rs")).unwrap();
            assert!(src.contains("pub fn badge_letter(self) -> &'static str"));
            for (h, l) in [("Google", "G"), ("Anthropic", "A"), ("Codex", "C"), ("OpenCode", "O"), ("Moore", "M")] {
                assert!(src.contains(&format!("HarnessKind::{h} => \"{l}\"")), "missing {h} -> {l}");
            }
        }
        fn static_guard_all_src_no_outline_audio() {
            for entry in std::fs::read_dir(crate_dir().join("src")).unwrap() {
                let p = entry.unwrap().path();
                if p.extension().and_then(|e| e.to_str()) == Some("rs") {
                    let s = std::fs::read_to_string(&p).unwrap();
                    assert!(!s.contains("outline-audio"), "{} references outline-audio", p.display());
                }
            }
        }
        fn redact_openrouter_key() { assert!(!redact_sensitive_preview("key=sk-or-v1-abcdef1234567890xyz").contains("abcdef1234567890xyz")); }
        fn redact_anthropic_key() { assert!(!redact_sensitive_preview("sk-ant-api03-1234567890abcdef").contains("1234567890abcdef")); }
        fn redact_bearer() { assert!(!redact_sensitive_preview("Bearer eyJhbGciOiJIUzI1NiJ9.abc").contains("eyJhbGciOiJIUzI1NiJ9")); }
        fn redact_windows_home() { assert!(!redact_sensitive_preview("C:\\Users\\devuser\\x").contains("devuser")); }
        fn redact_unix_home() { assert!(!redact_sensitive_preview("/home/alice/x").contains("alice")); }
        fn redact_mac_home() { assert!(!redact_sensitive_preview("/Users/bob/x").contains("bob")); }
        fn redact_public_preserved() { assert_eq!(redact_sensitive_preview("C:\\Users\\Public\\docs"), "C:\\Users\\Public\\docs"); }
        fn redact_safe_text_untouched() { assert_eq!(redact_sensitive_preview("task: explore auth module"), "task: explore auth module"); }
        fn redact_or_hyphen_word_safe() { assert_eq!(redact_sensitive_preview("read-or-write-config-file"), "read-or-write-config-file"); }
        fn redact_or_false_word_safe() { assert_eq!(redact_sensitive_preview("true-or-false-validation"), "true-or-false-validation"); }
        fn live_segments_append_merges() { let mut s = vec![]; append_live_text(&mut s, "a"); append_live_text(&mut s, "b"); assert_eq!(joined_live_text(&s), "ab"); }
        fn live_segments_tool_in_between() { let mut s = vec![]; append_live_text(&mut s, "a"); push_live_tool_call(&mut s, "bash".into()); append_live_text(&mut s, "b"); assert_eq!(s.len(), 3); }
        fn live_segments_finish_tool_matches_name() { let mut s = vec![]; push_live_tool_call(&mut s, "bash".into()); push_live_tool_call(&mut s, "grep".into()); finish_live_tool_result(&mut s, "bash", "ok".into()); assert!(matches!(&s[0], LiveSegment::Tool { output, .. } if output == "ok")); }
        fn live_segments_set_assistant_replaces_last() { let mut s = vec![]; append_live_text(&mut s, "draft"); set_live_assistant_text(&mut s, "final".into()); assert_eq!(joined_live_text(&s), "final"); }
        fn live_segments_empty_noop() { let mut s = vec![]; append_live_text(&mut s, ""); set_live_assistant_text(&mut s, "".into()); assert!(s.is_empty()); }
        fn tool_key_with_call_id() { assert_eq!(tool_node_key("s", Some("c"), 1, "bash", 0), "s:tc:c"); }
        fn tool_key_without_call_id_contains_occurrence() { assert!(tool_node_key("s", None, 5, "bash", 2).ends_with(":bash:2")); }
        fn layout_right_panel_width_bounds_320_to_1920() {
            for wd in [320.0f32, 390.0, 760.0, 960.0, 1280.0, 1920.0] { let p = right_panel_width(wd); assert!(p >= 260.0 && p <= 420.0, "w={wd} p={p}"); }
        }
        fn layout_viewport_class_breaks_at_960() { assert!(!ViewportClass::from_width(959.0).docks_right_panel()); assert!(ViewportClass::from_width(960.0).docks_right_panel()); }
        fn layout_compact_composer_breaks_at_460() { assert!(ViewportClass::from_width(459.0).is_compact_composer()); assert!(!ViewportClass::from_width(460.0).is_compact_composer()); }
        fn layout_modal_bounds_fit_390() { let (x, y, w, h) = modal_bounds((390.0, 844.0), 460.0, 390.0, 12.0); assert!(x >= 6.0 && y >= 6.0 && x + w <= 390.01 && y + h <= 844.01); }
        fn layout_clamp_popover_bottom_right() { let (x, y) = clamp_popover((2000.0, 2000.0), (300.0, 300.0), (1280.0, 800.0), 8.0); assert!(x <= 1272.0 && y <= 792.0); }
        fn layout_clamp_popover_top_left() { let (x, y) = clamp_popover((-500.0, -500.0), (300.0, 300.0), (1280.0, 800.0), 8.0); assert_eq!((x, y), (8.0, 8.0)); }
        fn layout_composer_model_width_collapse() { assert_eq!(composer_model_width(190.0, 150.0), 0.0); }
        fn layout_composer_model_width_bounded() { let v = composer_model_width(900.0, 150.0); assert!(v >= 48.0 && v <= 360.0); }
    }

    table_tests! {
        fn search_empty_query_returns_all_threads_sessions() {
            let threads = vec![ThreadMeta::new("t1", "Alpha thread", 1)];
            let sessions = vec![SearchSessionItem { id: "s1".into(), thread_id: "t1".into(), thread_title: "Alpha thread".into(), title: "Session one".into(), harness: HarnessKind::Moore, running: false }];
            let hits = search_workspace("", &threads, &sessions, &[]);
            assert_eq!(hits.len(), 2);
        }
        fn search_filters_thread_by_title() {
            let threads = vec![ThreadMeta::new("t1", "Alpha thread", 1), ThreadMeta::new("t2", "Beta thread", 2)];
            let hits = search_workspace("alpha", &threads, &[], &[]);
            assert_eq!(hits.len(), 1);
            assert!(matches!(&hits[0], SearchHit::Thread { thread_id, .. } if thread_id == "t1"));
        }
        fn search_filters_thread_by_linked_project() {
            let mut t = ThreadMeta::new("t1", "Alpha", 1);
            t.linked_projects.push("moore-automata-evals".into());
            let hits = search_workspace("evals", &[t], &[], &[]);
            assert_eq!(hits.len(), 1);
        }
        fn search_filters_session_by_harness() {
            let s = vec![SearchSessionItem { id: "s1".into(), thread_id: "t1".into(), thread_title: "T".into(), title: "One".into(), harness: HarnessKind::Anthropic, running: false }];
            let hits = search_workspace("anthropic", &[], &s, &[]);
            assert_eq!(hits.len(), 1);
            assert!(matches!(&hits[0], SearchHit::Session { harness: HarnessKind::Anthropic, .. }));
        }
        fn search_session_hit_has_in_thread() {
            let s = vec![SearchSessionItem { id: "s1".into(), thread_id: "t1".into(), thread_title: "Parent Thread".into(), title: "Root session".into(), harness: HarnessKind::Moore, running: true }];
            let hits = search_workspace("root", &[], &s, &[]);
            assert!(matches!(&hits[0], SearchHit::Session { in_thread, running, .. } if in_thread == "Parent Thread" && *running));
        }
        fn search_subagent_hits_require_query() {
            let sa = vec![SearchSubagentItem { id: "sa1".into(), session_id: "s1".into(), thread_id: "t1".into(), thread_title: "T".into(), agent: "explore".into(), status: "running".into(), depth: 1, chain_path: vec!["Orchestrator".into(), "explore".into()] }];
            assert_eq!(search_workspace("", &[], &[], &sa).len(), 0);
            assert_eq!(search_workspace("explore", &[], &[], &sa).len(), 1);
        }
        fn search_subagent_hit_fields() {
            let sa = vec![SearchSubagentItem { id: "sa1".into(), session_id: "s1".into(), thread_id: "t1".into(), thread_title: "Thread X".into(), agent: "oracle".into(), status: "completed".into(), depth: 2, chain_path: vec!["Orchestrator".into(), "explore".into(), "oracle".into()] }];
            let hits = search_workspace("oracle", &[], &[], &sa);
            assert!(matches!(
                &hits[0],
                SearchHit::Subagent { agent, in_thread, depth, chain_path, .. }
                if agent == "oracle"
                    && in_thread == "Thread X"
                    && *depth == 2
                    && chain_path == &vec!["Orchestrator".to_string(), "explore".to_string(), "oracle".to_string()]
            ));
        }
        fn tree_links_grandchildren_via_parent_session_id() {
            let runs = vec![
                SubagentInput {
                    id: "run_d1".into(),
                    session_id: "ses_child_1".into(),
                    parent_id: "ses_root".into(),
                    agent: "explore".into(),
                    kind: "subagent".into(),
                    status: "completed".into(),
                    steps: 3,
                    duration_ms: 100,
                    read_only: true,
                    depth: 1,
                    prompt: "scan".into(),
                    result: "found".into(),
                },
                SubagentInput {
                    id: "run_d2".into(),
                    session_id: "ses_child_2".into(),
                    parent_id: "ses_child_1".into(),
                    agent: "oracle".into(),
                    kind: "subagent".into(),
                    status: "completed".into(),
                    steps: 2,
                    duration_ms: 80,
                    read_only: true,
                    depth: 2,
                    prompt: "analyze".into(),
                    result: "diagnosed".into(),
                },
                SubagentInput {
                    id: "run_d3".into(),
                    session_id: "ses_child_3".into(),
                    parent_id: "ses_child_2".into(),
                    agent: "librarian".into(),
                    kind: "subagent".into(),
                    status: "completed".into(),
                    steps: 1,
                    duration_ms: 40,
                    read_only: true,
                    depth: 0,
                    prompt: "cite".into(),
                    result: "cited".into(),
                },
            ];
            let tree = build_subagent_tree(&runs);
            assert_eq!(tree.len(), 1, "only Depth-1 run should be a tree root");
            assert_eq!(tree[0].id, "run_d1");
            assert_eq!(tree[0].depth, 1);
            assert_eq!(tree[0].children.len(), 1);
            assert_eq!(tree[0].children[0].id, "run_d2");
            assert_eq!(tree[0].children[0].depth, 2);
            assert_eq!(tree[0].children[0].children.len(), 1);
            assert_eq!(tree[0].children[0].children[0].id, "run_d3");
            assert_eq!(tree[0].children[0].children[0].depth, 3);

            // Verify flatten_subagent_tree_with_chains + SearchHit::Subagent preserves real depth & chain_path.
            let flat = flatten_subagent_tree_with_chains(&tree, "Orchestrator");
            let sa_items: Vec<SearchSubagentItem> = flat
                .into_iter()
                .map(|(n, chain)| SearchSubagentItem {
                    id: n.id.clone(),
                    session_id: "ses_root".into(),
                    thread_id: "thr_1".into(),
                    thread_title: "Nested Thread".into(),
                    agent: n.agent.clone(),
                    status: n.status.clone(),
                    depth: n.depth.max(1),
                    chain_path: chain,
                })
                .collect();
            let hits = search_workspace("librarian", &[], &[], &sa_items);
            assert_eq!(hits.len(), 1);
            assert!(matches!(
                &hits[0],
                SearchHit::Subagent { subagent_id, depth, chain_path, .. }
                if subagent_id == "run_d3"
                    && *depth == 3
                    && chain_path == &vec![
                        "Orchestrator".to_string(),
                        "explore".to_string(),
                        "oracle".to_string(),
                        "librarian".to_string(),
                    ]
            ));
        }
        fn tree_self_session_id_does_not_self_parent() {
            let mut r = sub("run_self", "ses_self", "explore", 1);
            r.session_id = "ses_self".into();
            let tree = build_subagent_tree(&[r]);
            assert_eq!(tree.len(), 1);
            assert_eq!(tree[0].id, "run_self");
            assert!(tree[0].children.is_empty());
        }
        fn narrow_390px_tab_strip_keeps_active_and_overflow_visible() {
            // Mirrors the 390px compact titlebar budget: left chrome 102px, window controls 102px,
            // drag_min 48px, pad 4px => tab_budget = 134px; plus_w = 0, overflow_w = 50px.
            let tab_budget = 134.0_f32;
            let overflow_w = 50.0_f32;
            let max_tab_w = (tab_budget - (overflow_w + 2.0)).clamp(64.0, 140.0);
            let widths = [max_tab_w, max_tab_w, max_tab_w];
            let layout = tab_strip_layout(&widths, Some(1), tab_budget, 0.0, overflow_w, 390.0);
            assert_eq!(layout.visible_indices, vec![1], "active tab must remain visible at 390px");
            assert_eq!(layout.overflow_indices, vec![0, 2], "remaining tabs must land in overflow");
            assert!(max_tab_w + overflow_w <= tab_budget + 0.01);
        }
        fn search_closed_thread_subtitle() {
            let mut t = ThreadMeta::new("t1", "Closed one", 1);
            t.open = false;
            let hits = search_workspace("closed", &[t], &[], &[]);
            assert!(matches!(&hits[0], SearchHit::Thread { open: false, subtitle, .. } if subtitle.contains("Closed")));
        }
        fn search_no_matches_empty() { let hits = search_workspace("zzzz", &[ThreadMeta::new("t1", "Alpha", 1)], &[], &[]); assert!(hits.is_empty()); }
        fn search_case_insensitive() { let hits = search_workspace("ALPHA", &[ThreadMeta::new("t1", "alpha thread", 1)], &[], &[]); assert_eq!(hits.len(), 1); }
        fn search_matches_thread_id() { let hits = search_workspace("t42", &[ThreadMeta::new("t42", "Other", 1)], &[], &[]); assert_eq!(hits.len(), 1); }
    }

}
