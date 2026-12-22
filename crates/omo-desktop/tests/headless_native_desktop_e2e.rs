//! Headless native desktop E2E harness (issue #63).
//!
//! `OmoDesktopApp` lives in the binary crate (`src/main.rs`) and is not exported by the
//! `omo_desktop` library, so integration tests cannot instantiate it without editing source
//! owned by other workers. This harness covers every surface reachable from outside the binary:
//! - headless `egui::Context::run` frames at 390/800/960/1280/1440/1920, DPI 1.0/1.25/1.5/2.0,
//!   driving the exported palette/layout/markdown/tab calculators through real tessellation,
//! - dynamic resize across the 459/460 and 959/960 layout boundaries,
//! - IME composition/CJK commit and keyboard input through egui 0.31's `TextEdit` and the
//!   production `resolve_esc` / `WorkspaceThreads::cycle_thread` state machines,
//! - dark and light contrast on `selected`/`panel_hover`/`user_bubble` surfaces,
//! - compiled `omo-desktop` binary launch + clean exit smoke (`--version`, `--help`).

use egui::epaint::Primitive;
use egui::{
    Align2, Color32, CornerRadius, Event, FontId, Frame, ImeEvent, Key, Margin, Modifiers, Pos2,
    RawInput, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use omo_desktop::contrast::{contrast_ratio, dark_tokens, light_tokens, tokens, PalTokens};
use omo_desktop::layout::{
    clamp_popover, composer_model_width, modal_bounds, right_panel_width, ViewportClass,
};
use omo_desktop::markdown::{parse_markdown, MdBlock};
use omo_desktop::tabs::{tab_strip_layout, TabStripLayout, WorkspaceThreads};
use omo_desktop::ui_state::{resolve_esc, EscAction, EscSnapshot};
use std::process::Command;

const VIEWPORTS: [(&str, f32, f32); 6] = [
    ("390x844", 390.0, 844.0),
    ("800x600", 800.0, 600.0),
    ("960x720", 960.0, 720.0),
    ("1280x800", 1280.0, 800.0),
    ("1440x900", 1440.0, 900.0),
    ("1920x1080", 1920.0, 1080.0),
];
const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];

fn color(hex: u32) -> Color32 {
    Color32::from_rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

fn tab_width(title: &str) -> f32 {
    (title.chars().count() as f32 * 7.2 + 40.0).clamp(96.0, 168.0)
}

fn sample_threads(active: &str) -> WorkspaceThreads {
    let mut ws = WorkspaceThreads::new_with_blank("thr_a", Some("omo".to_string()), 1);
    ws.open_thread("thr_b", Some("Desktop E2E"), None, 2);
    ws.toggle_pin("thr_b", 3);
    ws.open_thread("thr_c", Some("Long thread title"), None, 4);
    ws.open_thread("thr_d", Some("Notes"), None, 5);
    ws.open_thread("thr_e", Some("Review"), None, 6);
    ws.active_thread_id = active.to_string();
    ws
}

fn raw_input(viewport: Vec2, scale: f32, events: Vec<Event>) -> RawInput {
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, viewport));
    raw.viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .native_pixels_per_point = Some(scale);
    raw.focused = true;
    raw.events = events;
    raw
}

fn key_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

struct FrameProbe {
    tab_layout: Option<TabStripLayout>,
    tab_widths: Vec<f32>,
    tab_budget: f32,
    tab_rects: Vec<Rect>,
    right_panel: Option<Rect>,
    modal_rect: Rect,
    popover_rect: Rect,
    composer_model_w: f32,
    model_label_rect: Option<Rect>,
    used_rect: Rect,
}

impl Default for FrameProbe {
    fn default() -> Self {
        Self {
            tab_layout: None,
            tab_widths: Vec::new(),
            tab_budget: 0.0,
            tab_rects: Vec::new(),
            right_panel: None,
            modal_rect: Rect::NOTHING,
            popover_rect: Rect::NOTHING,
            composer_model_w: 0.0,
            model_label_rect: None,
            used_rect: Rect::NOTHING,
        }
    }
}

fn render_probe_frame(
    ctx: &egui::Context,
    theme_name: &str,
    viewport: Vec2,
    scale: f32,
    threads: &WorkspaceThreads,
) -> (egui::FullOutput, FrameProbe) {
    let t: PalTokens = tokens(theme_name);
    let mut probe = FrameProbe::default();
    let mut composer_text = String::new();
    let open = threads.open_threads();
    let titles: Vec<String> = open.iter().map(|th| th.title.clone()).collect();
    let active = open
        .iter()
        .position(|th| th.id == threads.active_thread_id);
    let mut raw = raw_input(viewport, scale, Vec::new());

    let out = ctx.run(raw.take(), |ctx| {
        let screen = ctx.screen_rect();
        let vw = screen.width();
        let vh = screen.height();

        let controls_w = 44.0 * 3.0 + 28.0;
        let budget = (vw - controls_w - 24.0).max(0.0);
        let widths: Vec<f32> = titles.iter().map(|title| tab_width(title)).collect();
        let layout = tab_strip_layout(&widths, active, budget, 28.0, 46.0, vw);
        probe.tab_layout = Some(layout.clone());
        probe.tab_widths = widths.clone();
        probe.tab_budget = budget;

        let mut tab_rects = Vec::new();
        egui::TopBottomPanel::top("probe_titlebar")
            .exact_height(44.0)
            .frame(
                Frame::default()
                    .fill(color(t.panel))
                    .inner_margin(Margin::same(0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ui.add_space(8.0);
                    for &idx in &layout.visible_indices {
                        let w = widths[idx];
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
                        let is_active = active == Some(idx);
                        let fill = if is_active {
                            color(t.selected)
                        } else {
                            color(t.panel_hover)
                        };
                        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
                        let label = titles.get(idx).map(String::as_str).unwrap_or("");
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            label,
                            FontId::proportional(12.0),
                            color(t.text),
                        );
                        tab_rects.push(rect);
                    }
                    if !layout.overflow_indices.is_empty() {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(46.0, 30.0), Sense::click());
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(6), color(t.card));
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            format!("+{}", layout.overflow_indices.len()),
                            FontId::proportional(12.0),
                            color(t.text),
                        );
                    }
                });
            });
        probe.tab_rects = tab_rects;

        let rpw = right_panel_width(vw);
        if ViewportClass::from_width(vw).docks_right_panel() {
            let resp = egui::SidePanel::right("probe_right_panel")
                .exact_width(rpw)
                .resizable(false)
                .frame(
                    Frame::default()
                        .fill(color(t.panel))
                        .inner_margin(Margin::same(10)),
                )
                .show(ctx, |ui| {
                    ui.label(RichText::new("Moore Automaton").color(color(t.text)));
                });
            probe.right_panel = Some(resp.response.rect);
        }

        egui::CentralPanel::default()
            .frame(
                Frame::default()
                    .fill(color(t.page))
                    .inner_margin(Margin::same(12)),
            )
            .show(ctx, |ui| {
                let md = parse_markdown(
                    "## Thread summary\n\n日本語の **太字** と `code`\n\n- item one\n- item two",
                );
                egui::ScrollArea::vertical()
                    .max_height((vh * 0.35).max(40.0))
                    .show(ui, |ui| {
                        for block in &md {
                            let (text, mono) = match block {
                                MdBlock::Heading { text, .. } => (text.clone(), false),
                                MdBlock::Paragraph { text } => (text.clone(), false),
                                MdBlock::CodeBlock { code, .. } => (code.clone(), true),
                                MdBlock::Bullet { text } => (format!("- {text}"), false),
                                MdBlock::OrderedItem { number, text } => {
                                    (format!("{number} {text}"), false)
                                }
                                MdBlock::BlockQuote { text } => (format!("> {text}"), false),
                                MdBlock::ThinkBlock { content, .. } => {
                                    (format!("<think> {content}"), false)
                                }
                            };
                            let font = if mono {
                                FontId::monospace(12.0)
                            } else {
                                FontId::proportional(13.0)
                            };
                            ui.label(RichText::new(text).font(font).color(color(t.text_base)));
                        }
                    });

                let composer_w = (vw - 32.0).min(720.0).max(0.0);
                Frame::default()
                    .fill(color(t.card))
                    .stroke(Stroke::new(1.0_f32, color(t.border)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(composer_w);
                        ui.add(
                            egui::TextEdit::multiline(&mut composer_text)
                                .id(egui::Id::new("probe_composer"))
                                .frame(false)
                                .font(FontId::proportional(14.0))
                                .text_color(color(t.text))
                                .hint_text(
                                    RichText::new("Ask anything…").color(color(t.text_weak)),
                                )
                                .desired_rows(1)
                                .desired_width(f32::INFINITY),
                        );
                        ui.horizontal(|ui| {
                            let reserved = 180.0_f32;
                            let avail = ui.available_width();
                            let cmw = composer_model_width(avail, reserved);
                            probe.composer_model_w = cmw;
                            let controls_w = (avail - cmw).max(reserved);
                            ui.allocate_exact_size(Vec2::new(controls_w, 24.0), Sense::hover());
                            if cmw > 0.0 {
                                let (lr, _) =
                                    ui.allocate_exact_size(Vec2::new(cmw, 24.0), Sense::hover());
                                probe.model_label_rect = Some(lr);
                            }
                        });
                    });
            });

        let (mx, my, mw, mh) = modal_bounds((vw, vh), 380.0, 150.0, 12.0);
        let modal = egui::Area::new(egui::Id::new("probe_modal"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(screen.left() + mx, screen.top() + my))
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(mw, mh), Sense::hover());
                ui.painter().rect(
                    rect,
                    CornerRadius::same(12),
                    color(t.panel),
                    Stroke::new(1.0_f32, color(t.border)),
                    StrokeKind::Inside,
                );
                ui.label(RichText::new("Confirm").color(color(t.text)));
                rect
            });
        probe.modal_rect = modal.inner;

        let (px, py) = clamp_popover((vw - 10.0, vh - 10.0), (240.0, 200.0), (vw, vh), 8.0);
        let pop_rect = Rect::from_min_size(
            Pos2::new(screen.left() + px, screen.top() + py),
            Vec2::new(240.0, 200.0),
        );
        let layer = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("probe_popover"),
        ));
        layer.rect_filled(pop_rect, CornerRadius::same(8), color(t.panel_hover));
        layer.text(
            pop_rect.min + Vec2::new(8.0, 8.0),
            Align2::LEFT_TOP,
            "+2",
            FontId::proportional(12.0),
            color(t.text),
        );
        probe.popover_rect = pop_rect;
        probe.used_rect = ctx.used_rect();
    });
    (out, probe)
}

fn assert_finite_rect(label: &str, rect: Rect) {
    assert!(
        rect.min.x.is_finite()
            && rect.min.y.is_finite()
            && rect.max.x.is_finite()
            && rect.max.y.is_finite(),
        "{label} has non-finite rect: {rect:?}"
    );
}

fn assert_frame_tessellates_cleanly(
    ctx: &egui::Context,
    out: egui::FullOutput,
) -> Vec<egui::epaint::ClippedPrimitive> {
    assert!(!out.shapes.is_empty(), "frame produced no paint shapes");
    let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
    assert!(!primitives.is_empty(), "frame produced no tessellated primitives");
    for prim in &primitives {
        if let Primitive::Mesh(mesh) = &prim.primitive {
            assert!(!mesh.vertices.is_empty(), "mesh primitive without vertices");
            for vertex in &mesh.vertices {
                assert!(
                    vertex.pos.x.is_finite() && vertex.pos.y.is_finite(),
                    "non-finite tessellated vertex: {:?}",
                    vertex.pos
                );
            }
        }
    }
    primitives
}

#[test]
fn headless_egui_frames_render_all_viewports_and_dpi_scales_without_overflow() {
    let threads = sample_threads("thr_a");
    for theme in ["light", "dark"] {
        for (vp_name, vw, vh) in VIEWPORTS {
            for scale in SCALES {
                let ctx = egui::Context::default();
                let (out, probe) =
                    render_probe_frame(&ctx, theme, Vec2::new(vw, vh), scale, &threads);

                assert!(
                    (out.pixels_per_point - scale).abs() < 0.01,
                    "{theme}/{vp_name}@{scale}: pixels_per_point={}",
                    out.pixels_per_point
                );

                let layout = probe.tab_layout.as_ref().expect("tab layout captured");
                let mut all: Vec<usize> = layout
                    .visible_indices
                    .iter()
                    .chain(layout.overflow_indices.iter())
                    .copied()
                    .collect();
                all.sort_unstable();
                assert_eq!(
                    all,
                    (0..probe.tab_widths.len()).collect::<Vec<_>>(),
                    "{theme}/{vp_name}@{scale}: tab indices must partition"
                );
                assert!(
                    layout.visible_indices.contains(&1),
                    "{theme}/{vp_name}@{scale}: active tab must be visible"
                );
                let visible_sum: f32 = layout
                    .visible_indices
                    .iter()
                    .map(|&i| probe.tab_widths[i])
                    .sum();
                let overflow_w = if layout.overflow_indices.is_empty() {
                    0.0
                } else {
                    46.0
                };
                assert!(
                    visible_sum + 28.0 + overflow_w <= probe.tab_budget + 0.5,
                    "{theme}/{vp_name}@{scale}: tabs overflow budget visible_sum={visible_sum} budget={} overflow={}",
                    probe.tab_budget,
                    !layout.overflow_indices.is_empty()
                );
                for (i, rect) in probe.tab_rects.iter().enumerate() {
                    assert_finite_rect("tab", *rect);
                    assert!(
                        rect.left() >= -0.5
                            && rect.right() <= vw + 0.5
                            && rect.top() >= -0.5
                            && rect.bottom() <= 44.5,
                        "{theme}/{vp_name}@{scale}: tab {i} outside titlebar: {rect:?}"
                    );
                    for other in &probe.tab_rects[i + 1..] {
                        let overlap_x = rect.right().min(other.right()) - rect.left().max(other.left());
                        let overlap_y = rect.bottom().min(other.bottom()) - rect.top().max(other.top());
                        assert!(
                            overlap_x <= 0.5 || overlap_y <= 0.5,
                            "{theme}/{vp_name}@{scale}: tab overlap {rect:?} vs {other:?}"
                        );
                    }
                }

                let rpw = right_panel_width(vw);
                assert!(rpw.is_finite() && rpw <= vw, "rpw={rpw} vw={vw}");
                if ViewportClass::from_width(vw).docks_right_panel() {
                    let rect = probe.right_panel.expect("desktop right panel must render");
                    assert_finite_rect("right_panel", rect);
                    assert!(
                        (rect.width() - rpw).abs() <= 1.0,
                        "{theme}/{vp_name}@{scale}: right panel width {} != {rpw}",
                        rect.width()
                    );
                    assert!(
                        rect.right() <= vw + 0.5 && rect.bottom() <= vh + 0.5,
                        "{theme}/{vp_name}@{scale}: right panel overflows: {rect:?}"
                    );
                } else {
                    assert!(
                        probe.right_panel.is_none(),
                        "{theme}/{vp_name}@{scale}: narrow/mobile must not dock right panel"
                    );
                }

                let modal = probe.modal_rect;
                assert_finite_rect("modal", modal);
                assert!(
                    modal.left() >= 0.0
                        && modal.top() >= 0.0
                        && modal.right() <= vw + 0.5
                        && modal.bottom() <= vh + 0.5,
                    "{theme}/{vp_name}@{scale}: modal outside viewport: {modal:?}"
                );
                let pop = probe.popover_rect;
                assert_finite_rect("popover", pop);
                assert!(
                    pop.left() >= 7.5
                        && pop.top() >= 7.5
                        && pop.right() <= vw - 7.5
                        && pop.bottom() <= vh - 7.5,
                    "{theme}/{vp_name}@{scale}: popover outside margin: {pop:?}"
                );

                assert!(probe.composer_model_w.is_finite());
                if let Some(lr) = probe.model_label_rect {
                    assert!(
                        (lr.width() - probe.composer_model_w).abs() < 0.5,
                        "{theme}/{vp_name}@{scale}: model label width {} != {}",
                        lr.width(),
                        probe.composer_model_w
                    );
                }
                assert_finite_rect("used_rect", probe.used_rect);
                assert_frame_tessellates_cleanly(&ctx, out);
            }
        }
    }
}

#[test]
fn headless_egui_frames_recompute_layout_across_resize_boundaries() {
    let threads = sample_threads("thr_a");
    let ctx = egui::Context::default();
    let widths = [390.0_f32, 459.0, 460.0, 959.0, 960.0, 1440.0];
    let expected_classes = [
        ViewportClass::Mobile,
        ViewportClass::Mobile,
        ViewportClass::Narrow,
        ViewportClass::Narrow,
        ViewportClass::Desktop,
        ViewportClass::Desktop,
    ];
    let mut observed_classes = Vec::new();

    for (i, (w, expected)) in widths.iter().zip(expected_classes).enumerate() {
        let (out, probe) =
            render_probe_frame(&ctx, "light", Vec2::new(*w, 720.0), 1.25, &threads);
        let class = ViewportClass::from_width(*w);
        assert_eq!(class, expected, "resize step {i} width {w}");
        observed_classes.push(class);
        assert_eq!(probe.right_panel.is_some(), class.docks_right_panel());
        if let Some(rect) = probe.right_panel {
            assert!(
                (rect.width() - right_panel_width(*w)).abs() <= 1.0,
                "step {i}: right panel width drifted"
            );
            assert!(
                rect.left() >= 0.0 && rect.right() <= *w + 0.5,
                "step {i}: right panel inside viewport"
            );
        }
        let layout = probe.tab_layout.expect("layout");
        assert!(
            layout.visible_indices.contains(&1),
            "step {i}: active tab remains visible after resize"
        );
        assert!(
            probe.modal_rect.right() <= *w + 0.5 && probe.modal_rect.bottom() <= 720.5,
            "step {i}: modal reflows inside resized viewport"
        );
        assert_frame_tessellates_cleanly(&ctx, out);
    }

    assert_eq!(
        observed_classes,
        [
            ViewportClass::Mobile,
            ViewportClass::Mobile,
            ViewportClass::Narrow,
            ViewportClass::Narrow,
            ViewportClass::Desktop,
            ViewportClass::Desktop
        ]
    );
}

fn run_composer_input_frame(
    ctx: &egui::Context,
    buf: &mut String,
    events: Vec<Event>,
    focus: bool,
) -> (egui::FullOutput, bool) {
    let raw = raw_input(Vec2::new(960.0, 720.0), 1.0, events);
    let mut enter_consumed = false;
    let out = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let resp = ui.add(
                egui::TextEdit::multiline(buf)
                    .id(egui::Id::new("headless_composer_ime"))
                    .frame(false)
                    .desired_rows(1)
                    .desired_width(f32::INFINITY),
            );
            if focus {
                resp.request_focus();
            }
            enter_consumed = ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
            });
        });
    });
    (out, enter_consumed)
}

#[test]
fn headless_egui_ime_preedit_and_cjk_commit_update_composer_buffer() {
    let ctx = egui::Context::default();
    let mut buf = String::new();

    let _ = run_composer_input_frame(&ctx, &mut buf, Vec::new(), true);
    let (out0, _) = run_composer_input_frame(&ctx, &mut buf, Vec::new(), true);
    assert!(
        out0.platform_output.ime.is_some(),
        "focused composer TextEdit must advertise an IME cursor rect"
    );
    let (out1, _) = run_composer_input_frame(
        &ctx,
        &mut buf,
        vec![Event::Ime(ImeEvent::Enabled)],
        true,
    );
    assert!(out1.platform_output.ime.is_some());

    run_composer_input_frame(
        &ctx,
        &mut buf,
        vec![Event::Ime(ImeEvent::Preedit("にほんご".to_string()))],
        true,
    );
    assert_eq!(buf, "にほんご", "preedit text must be shown inline");

    run_composer_input_frame(
        &ctx,
        &mut buf,
        vec![Event::Ime(ImeEvent::Commit("日本語".to_string()))],
        true,
    );
    assert_eq!(buf, "日本語", "CJK IME commit must replace preedit text");

    run_composer_input_frame(
        &ctx,
        &mut buf,
        vec![Event::Ime(ImeEvent::Disabled)],
        true,
    );
    assert_eq!(buf, "日本語");

    run_composer_input_frame(
        &ctx,
        &mut buf,
        vec![Event::Ime(ImeEvent::Commit("\n".to_string()))],
        true,
    );
    assert_eq!(
        buf, "日本語",
        "bare newline IME commit must not submit or insert a newline"
    );
}

#[test]
fn headless_egui_composer_enter_shortcuts_are_consumed_once() {
    let ctx = egui::Context::default();
    let mut buf = String::new();
    let (_, plain_enter) =
        run_composer_input_frame(&ctx, &mut buf, vec![key_event(Key::Enter, Modifiers::NONE)], true);
    assert!(plain_enter, "plain Enter must match the composer submit shortcut");

    let mut buf_cmd = String::new();
    let (_, cmd_enter) = run_composer_input_frame(
        &ctx,
        &mut buf_cmd,
        vec![key_event(Key::Enter, Modifiers::COMMAND)],
        true,
    );
    assert!(cmd_enter, "Ctrl/Cmd+Enter must match the composer submit shortcut");
}

#[test]
fn headless_egui_escape_key_steps_through_eight_precedence_layers() {
    let ctx = egui::Context::default();
    let mut snapshot = EscSnapshot {
        pending_confirm: true,
        connect_modal: true,
        help_or_diagram: true,
        menus: true,
        search_palette: true,
        slash_popup_open: true,
        running: true,
        has_reply_target: true,
    };
    let expected = [
        EscAction::CloseConfirm,
        EscAction::CloseConnect,
        EscAction::CloseHelpOrDiagram,
        EscAction::CloseMenus,
        EscAction::CloseSearch,
        EscAction::DismissSlashPopup,
        EscAction::StopRun,
        EscAction::ClearReply,
        EscAction::None,
    ];

    for action in expected {
        let mut consumed = false;
        let mut observed = EscAction::None;
        let out = ctx.run(
            raw_input(
                Vec2::new(960.0, 720.0),
                1.0,
                vec![key_event(Key::Escape, Modifiers::NONE)],
            ),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.label("escape precedence");
                });
                consumed = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                observed = resolve_esc(snapshot);
                match observed {
                    EscAction::CloseConfirm => snapshot.pending_confirm = false,
                    EscAction::CloseConnect => snapshot.connect_modal = false,
                    EscAction::CloseHelpOrDiagram => snapshot.help_or_diagram = false,
                    EscAction::CloseMenus => snapshot.menus = false,
                    EscAction::CloseSearch => snapshot.search_palette = false,
                    EscAction::DismissSlashPopup => snapshot.slash_popup_open = false,
                    EscAction::StopRun => snapshot.running = false,
                    EscAction::ClearReply => snapshot.has_reply_target = false,
                    EscAction::None => {}
                }
            },
        );
        assert!(consumed, "Escape event must be consumed by the frame");
        assert_eq!(observed, action);
        assert_frame_tessellates_cleanly(&ctx, out);
    }
    assert_eq!(
        snapshot,
        EscSnapshot::default(),
        "all eight layers must clear in precedence order"
    );
}

fn cycle_tab_frame(
    ctx: &egui::Context,
    ws: &mut WorkspaceThreads,
    modifiers: Modifiers,
) -> bool {
    let mut consumed = false;
    let _ = ctx.run(
        raw_input(
            Vec2::new(960.0, 720.0),
            1.0,
            vec![key_event(Key::Tab, modifiers)],
        ),
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label("ctrl tab");
            });
            let mut delta = 0isize;
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab)) {
                delta = -1;
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Tab)) {
                delta = 1;
            }
            consumed = delta != 0;
            if delta != 0 {
                ws.cycle_thread(delta);
            }
        },
    );
    consumed
}

#[test]
fn headless_egui_ctrl_tab_events_cycle_threads_forward_and_backward() {
    let ctx = egui::Context::default();
    let mut ws = sample_threads("thr_b");
    assert_eq!(ws.open_threads().first().map(|t| t.id.as_str()), Some("thr_b"));

    assert!(
        cycle_tab_frame(&ctx, &mut ws, Modifiers::COMMAND),
        "Ctrl+Tab must be consumed"
    );
    assert_eq!(ws.active_thread_id, "thr_a");
    assert!(
        cycle_tab_frame(&ctx, &mut ws, Modifiers::COMMAND),
        "Ctrl+Tab must be consumed"
    );
    assert_eq!(ws.active_thread_id, "thr_c");
    assert!(
        cycle_tab_frame(&ctx, &mut ws, Modifiers::COMMAND | Modifiers::SHIFT),
        "Ctrl+Shift+Tab must be consumed"
    );
    assert_eq!(ws.active_thread_id, "thr_a");
    assert!(
        !cycle_tab_frame(&ctx, &mut ws, Modifiers::NONE),
        "plain Tab must not be consumed as a thread cycle"
    );
    assert_eq!(ws.active_thread_id, "thr_a");
}

#[test]
fn wcag_text_tokens_pass_aa_on_selected_panel_hover_and_user_bubble() {
    for (theme, t) in [("light", light_tokens()), ("dark", dark_tokens())] {
        for (surface, bg) in [
            ("selected", t.selected),
            ("panel_hover", t.panel_hover),
            ("user_bubble", t.user_bubble),
        ] {
            for (fg_name, fg) in [
                ("text", t.text),
                ("text_base", t.text_base),
                ("text_weak", t.text_weak),
            ] {
                let cr = contrast_ratio(fg, bg);
                assert!(
                    cr >= 4.5,
                    "{theme}: {fg_name} on {surface} = {cr:.2}:1 (<4.5:1)"
                );
            }
        }
        let bubble_weaker = contrast_ratio(t.text_weaker, t.user_bubble);
        assert!(
            bubble_weaker >= 4.5,
            "{theme}: text_weaker on user_bubble = {bubble_weaker:.2}:1 (<4.5:1)"
        );
    }
    assert_ne!(light_tokens().selected, dark_tokens().selected);
}

fn run_binary_smoke(args: &[&str]) -> std::process::Output {
    let bin = env!("CARGO_BIN_EXE_omo-desktop");
    let tmp = std::env::temp_dir().join(format!(
        "omo-desktop-bin-smoke-{}-{}",
        std::process::id(),
        args.join("-").replace('-', "_")
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let output = Command::new(bin)
        .args(args)
        .env("OMO_HOME", tmp.join("omo-home"))
        .env("OMO_CODE_HOME", tmp.join("code-home"))
        .env("OMO_PLUGINS_DIR", tmp.join("plugins"))
        .output()
        .expect("compiled omo-desktop binary must be runnable");
    let _ = std::fs::remove_dir_all(&tmp);
    output
}

#[test]
fn compiled_binary_version_flag_exits_cleanly_without_panic() {
    let output = run_binary_smoke(&["--version"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "--version must exit 0, got {:?}; stderr={stderr:?}",
        output.status
    );
    assert!(
        stdout.contains("omo-desktop") && stdout.contains(env!("CARGO_PKG_VERSION")),
        "unexpected --version stdout: {stdout:?}"
    );
    assert!(
        !stdout.to_lowercase().contains("panic") && !stderr.to_lowercase().contains("panic"),
        "binary panicked: stdout={stdout:?} stderr={stderr:?}"
    );
    assert!(
        stderr.trim().is_empty(),
        "--version must not write to stderr: {stderr:?}"
    );
}

#[test]
fn compiled_binary_help_flag_exits_cleanly_without_panic() {
    let output = run_binary_smoke(&["--help"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "--help must exit 0, got {:?}; stderr={stderr:?}",
        output.status
    );
    assert!(
        stdout.contains("Oh My OpenCode Desktop")
            && stdout.contains("Usage: omo-desktop [--cwd <workspace>]"),
        "unexpected --help stdout: {stdout:?}"
    );
    assert!(
        !stdout.to_lowercase().contains("panic") && !stderr.to_lowercase().contains("panic"),
        "binary panicked: stdout={stdout:?} stderr={stderr:?}"
    );
    assert!(
        stderr.trim().is_empty(),
        "--help must not write to stderr: {stderr:?}"
    );
}
