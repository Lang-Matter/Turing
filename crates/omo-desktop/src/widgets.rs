use crate::icons::IconSet;
use crate::theme::Pal;
use crate::{bold, med, monob, mono, prop};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, Vec2,
};

pub(crate) fn panel_frame(p: &Pal) -> Frame {
    Frame::default().fill(p.panel).stroke(Stroke::new(1.0_f32, p.border)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10))
}

pub(crate) fn card_frame(p: &Pal) -> Frame {
    Frame::default().fill(p.card).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(12))
}

pub(crate) fn modal_scrim(p: &Pal) -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, if p.dark { 150 } else { 80 })
}

pub(crate) fn weak_separator(ui: &mut egui::Ui, p: &Pal) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    let color = if p.dark { p.border_weak } else { p.sep };
    ui.painter().line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, color));
}

pub(crate) fn focus_ring(painter: &egui::Painter, rect: Rect, radius: f32, p: &Pal) {
    painter.rect_stroke(rect.expand(2.0), CornerRadius::same((radius + 2.0) as u8), Stroke::new(2.0_f32, p.accent), StrokeKind::Outside);
}

/// Calm paper-pencil `16×16` single-letter harness badge (`G/A/C/O/M`) rendered on
/// Depth-0 Session Orchestrator headers on companion branch `dev-feat-harness-badge-letters`.
pub(crate) fn harness_letter_badge(painter: &egui::Painter, rect: Rect, letter: &str, p: &Pal) {
    painter.rect(rect, CornerRadius::same(4), p.card, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
    let galley = painter.layout_no_wrap(letter.to_string(), bold(9.5), p.text);
    painter.galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        p.text,
    );
}

/// Mini 3-state Moore automaton indicator (`~16×16`) for subagent rows:
/// 3 state circles forming an equilateral triangle connected by transition edges.
/// One vertex at a time passes at a 90-degree perpendicular angle straight through
/// the opposite edge to the other side, then the second vertex, then the third,
/// seamlessly looping while the highlighted circle slowly shifts colors.
pub(crate) fn paint_mini_automaton_indicator(
    ctx: &egui::Context,
    painter: &egui::Painter,
    center: Pos2,
    status: &str,
    phase_offset: f32,
    p: &Pal,
) {
    let is_running = status == "running";
    let is_error = status == "error";

    // Smoothly blend across calm Moore highlight colors as the automaton cycles.
    let t = ctx.input(|i| i.time) as f32;
    let color_cycle = [
        p.accent,
        p.success,
        if p.dark { Color32::from_rgb(0x7c, 0xa8, 0xe8) } else { Color32::from_rgb(0x3a, 0x6b, 0xb5) },
        if p.dark { Color32::from_rgb(0xb8, 0x8c, 0xe6) } else { Color32::from_rgb(0x7b, 0x4f, 0xb2) },
    ];
    let lerp_c = |a: Color32, b: Color32, f: f32| -> Color32 {
        let f = f.clamp(0.0, 1.0);
        Color32::from_rgb(
            (a.r() as f32 + (b.r() as f32 - a.r() as f32) * f).round() as u8,
            (a.g() as f32 + (b.g() as f32 - a.g() as f32) * f).round() as u8,
            (a.b() as f32 + (b.b() as f32 - a.b() as f32) * f).round() as u8,
        )
    };
    let active_col = if is_error {
        p.danger
    } else {
        let color_speed = if is_running { 0.42_f32 } else { 0.18_f32 };
        let cp = (t * color_speed + phase_offset * 0.5).rem_euclid(color_cycle.len() as f32);
        let ci = (cp.floor() as usize) % color_cycle.len();
        let cn = (ci + 1) % color_cycle.len();
        lerp_c(color_cycle[ci], color_cycle[cn], cp - cp.floor())
    };

    // 6-step seamless cycle: steps 0..6 flip vertex 0, 1, 2, 0, 1, 2 at 90 degrees
    // perpendicularly through the midpoint of the opposite edge, recentering the
    // centroid on `center` so the automaton folds in-and-out cleanly in place.
    let r = 5.2_f32;
    let upright: [Vec2; 3] = [
        Vec2::new(0.0, -r),
        Vec2::new(r * 0.8660254, r * 0.5),
        Vec2::new(-r * 0.8660254, r * 0.5),
    ];

    let step_rate = if is_running { 1.45_f32 } else { 0.65_f32 };
    let total_phase = if is_error {
        0.0_f32
    } else {
        (t * step_rate + phase_offset).rem_euclid(6.0)
    };
    let step = (total_phase.floor() as usize) % 6;
    let raw_u = total_phase - total_phase.floor();
    // Smoothstep easing so each perpendicular pass accelerates through the line and settles cleanly.
    let u = raw_u * raw_u * (3.0 - 2.0 * raw_u);

    // Odd steps start from the inverted triangle (-upright); even steps start from upright.
    let sign = if step % 2 == 0 { 1.0_f32 } else { -1.0_f32 };
    let mut offsets: [Vec2; 3] = [
        upright[0] * sign,
        upright[1] * sign,
        upright[2] * sign,
    ];
    let moving_idx = step % 3;
    if !is_error {
        // Move `moving_idx` perpendicularly (90°) through the midpoint (-v/2) of the opposite edge to -2*v.
        offsets[moving_idx] = offsets[moving_idx] * (1.0 - 3.0 * u);
        // Re-center centroid to (0, 0) so the triangle stays centered inside the indicator slot.
        let centroid = (offsets[0] + offsets[1] + offsets[2]) / 3.0;
        for v in &mut offsets {
            *v -= centroid;
        }
    }

    let nodes: [Pos2; 3] = [
        center + offsets[0],
        center + offsets[1],
        center + offsets[2],
    ];

    // Draw the 3 triangle edges (highlighting the opposite line being crossed).
    let opp_a = (moving_idx + 1) % 3;
    let opp_b = (moving_idx + 2) % 3;
    let dim_edge = Color32::from_rgba_unmultiplied(
        active_col.r(),
        active_col.g(),
        active_col.b(),
        if is_running { 120 } else { 90 },
    );
    let cross_edge = Color32::from_rgba_unmultiplied(
        active_col.r(),
        active_col.g(),
        active_col.b(),
        if is_running { 215 } else { 165 },
    );
    for (i, j) in [(0, 1), (1, 2), (2, 0)] {
        let is_opp = (i == opp_a && j == opp_b) || (i == opp_b && j == opp_a);
        let col = if !is_error && is_opp { cross_edge } else { dim_edge };
        let w = if !is_error && is_opp { 1.2_f32 } else { 0.95_f32 };
        painter.line_segment([nodes[i], nodes[j]], Stroke::new(w, col));
    }

    // Draw the 3 state circles; the moving/active vertex lights up with a breathing halo.
    let breath = (raw_u * std::f32::consts::PI).sin();
    let base_node_r = 1.9_f32;
    for (idx, pos) in nodes.iter().enumerate() {
        if idx == moving_idx {
            let halo_col = Color32::from_rgba_unmultiplied(
                active_col.r(),
                active_col.g(),
                active_col.b(),
                (70.0 + breath * 95.0) as u8,
            );
            painter.circle_stroke(*pos, base_node_r + 1.05 + breath * 0.9, Stroke::new(1.0_f32, halo_col));
            painter.circle_filled(*pos, base_node_r + 0.2 + breath * 0.35, active_col);
        } else {
            let idle_stroke = Color32::from_rgba_unmultiplied(
                active_col.r(),
                active_col.g(),
                active_col.b(),
                185,
            );
            painter.circle(*pos, base_node_r, p.page, Stroke::new(1.1_f32, idle_stroke));
        }
    }

    if !is_error {
        ctx.request_repaint_after(std::time::Duration::from_millis(if is_running { 33 } else { 50 }));
    }
}

fn single_line(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.chars().any(|c| matches!(c, '\n' | '\r' | '\t')) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut pending_cr = false;
    for ch in text.chars() {
        match ch {
            '\r' => {
                if !pending_cr {
                    out.push(' ');
                }
                pending_cr = true;
            }
            '\n' => {
                if !pending_cr {
                    out.push(' ');
                }
                pending_cr = false;
            }
            '\t' => {
                out.push(' ');
                pending_cr = false;
            }
            _ => {
                out.push(ch);
                pending_cr = false;
            }
        }
    }
    std::borrow::Cow::Owned(out)
}

fn char_prefix_byte(s: &str, chars: usize) -> usize {
    if chars == 0 {
        return 0;
    }
    if s.is_ascii() {
        return chars.min(s.len());
    }
    s.char_indices()
        .nth(chars)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// Lay out a single-line, ellipsized galley. Never pops one character per relayout:
/// short labels take a single-layout fast path and long content is bounded by an
/// exponential probe of prefixes followed by binary search over char boundaries.
pub(crate) fn ellipsize(painter: &egui::Painter, text: &str, font: FontId, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let max_w = max_w.max(8.0);
    let flat = single_line(text);
    let text = flat.as_ref();
    if text.is_empty() {
        return painter.layout_no_wrap(String::new(), font, color);
    }
    if text.len() <= 512 {
        let full = painter.layout_no_wrap(text.to_string(), font.clone(), color);
        if full.size().x <= max_w {
            return full;
        }
    }
    let char_count = text.chars().count();
    let mut best = painter.layout_no_wrap("…".to_string(), font.clone(), color);
    if best.size().x > max_w {
        return best;
    }
    let mut lo = 0usize;
    let mut probe = 1usize;
    let mut hi = loop {
        if probe >= char_count {
            if text.len() > 512 {
                let full = painter.layout_no_wrap(text.to_string(), font.clone(), color);
                if full.size().x <= max_w {
                    return full;
                }
            }
            break char_count;
        }
        let prefix = &text[..char_prefix_byte(text, probe)];
        let g = painter.layout_no_wrap(format!("{}…", prefix.trim_end()), font.clone(), color);
        if g.size().x <= max_w {
            best = g;
            lo = probe;
            probe = probe.saturating_mul(2);
        } else {
            break probe;
        }
    };
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        let prefix = &text[..char_prefix_byte(text, mid)];
        let g = painter.layout_no_wrap(format!("{}…", prefix.trim_end()), font.clone(), color);
        if g.size().x <= max_w {
            best = g;
            lo = mid;
        } else {
            hi = mid;
        }
    }
    best
}

pub(crate) fn toolbar_text_button(ui: &mut egui::Ui, p: &Pal, label: &str, color: Color32, enabled: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), med(13.0), color);
    let size = Vec2::new(galley.size().x + 18.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let painter = ui.painter().clone();
    if resp.hovered() && enabled {
        painter.rect_filled(rect, CornerRadius::same(6), p.panel_hover);
    }
    if resp.has_focus() && enabled {
        focus_ring(&painter, rect, 6.0, p);
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, label, med(13.0), color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

pub(crate) fn icon_button(ui: &mut egui::Ui, icons: &mut IconSet, p: &Pal, name: &str, size: f32, color: Color32, button: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(button), Sense::click());
    let painter = ui.painter().clone();
    if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(6), p.panel_hover);
    }
    if resp.has_focus() {
        focus_ring(&painter, rect, 6.0, p);
    }
    let target = Rect::from_center_size(rect.center(), Vec2::splat(size));
    icons.paint(ui.ctx(), &painter, name, target, if resp.hovered() { p.text } else { color });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub(crate) fn nav_button(ui: &mut egui::Ui, icons: &mut IconSet, p: &Pal, name: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(36.0, 28.0), Sense::click());
    let painter = ui.painter().clone();
    if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(6), p.panel_hover);
    }
    if resp.has_focus() {
        focus_ring(&painter, rect, 6.0, p);
    }
    let target = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    icons.paint(ui.ctx(), &painter, name, target, if resp.hovered() { p.text } else { p.icon });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub(crate) fn status_dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 16.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

pub(crate) fn custom_button(ui: &mut egui::Ui, p: &Pal, label: &str, primary: bool, enabled: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), med(13.0), p.text);
    let size = Vec2::new(galley.size().x + 22.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let painter = ui.painter().clone();
    let (fill, stroke, text_color) = if !enabled {
        (p.panel, Stroke::new(1.0_f32, p.border_weak), p.text_weaker)
    } else if primary {
        let fill = p.send_enabled;
        let fg = p.send_fg;
        (fill, Stroke::new(1.0_f32, fill), fg)
    } else if resp.hovered() {
        (p.panel_hover, Stroke::new(1.0_f32, p.border), p.text)
    } else {
        (p.panel, Stroke::new(1.0_f32, p.border_weak), p.text)
    };
    painter.rect(rect, CornerRadius::same(6), fill, stroke, StrokeKind::Inside);
    if resp.has_focus() && enabled {
        focus_ring(&painter, rect, 6.0, p);
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, label, med(13.0), text_color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

pub(crate) fn checkbox_enabled(ui: &mut egui::Ui, p: &Pal, checked: bool, enabled: bool) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), sense);
    let painter = ui.painter().clone();
    let b = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    let bg = if checked {
        if enabled { p.accent } else { p.selected }
    } else {
        p.panel
    };
    let idle_border = p.checkbox_border;
    let border = if !enabled {
        p.border_weak
    } else if checked {
        p.accent
    } else if resp.hovered() {
        p.text_weak
    } else {
        idle_border
    };
    painter.rect(b, CornerRadius::same(4), bg, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    if checked {
        let c = b.center();
        let tick = if !enabled {
            p.text_weak
        } else if p.dark {
            p.send_fg
        } else {
            Color32::WHITE
        };
        let pts = [Pos2::new(c.x - 4.0, c.y + 0.2), Pos2::new(c.x - 1.2, c.y + 3.0), Pos2::new(c.x + 4.2, c.y - 2.8)];
        painter.line_segment([pts[0], pts[1]], Stroke::new(1.7_f32, tick));
        painter.line_segment([pts[1], pts[2]], Stroke::new(1.7_f32, tick));
    }
    if resp.has_focus() && enabled {
        focus_ring(&painter, b, 4.0, p);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Checkbox, enabled, if checked { "Checked" } else { "Unchecked" }));
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

#[derive(Clone, Copy)]
pub(crate) enum WinBtn { Minimize, Maximize, Restore, Close }

pub(crate) fn window_button_sized(ui: &mut egui::Ui, p: &Pal, kind: WinBtn, width: f32, height: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let painter = ui.painter().clone();
    let hovered = resp.hovered();
    if hovered {
        let fill = match kind { WinBtn::Close => p.danger, _ => p.panel_hover };
        painter.rect_filled(rect, CornerRadius::same(0), fill);
    }
    let c = rect.center();
    let stroke_color = match kind { WinBtn::Close if hovered => Color32::WHITE, _ => p.text_base };
    let stroke = Stroke::new(1.25_f32, stroke_color);
    match kind {
        WinBtn::Minimize => { painter.line_segment([Pos2::new(c.x - 5.5, c.y), Pos2::new(c.x + 5.5, c.y)], stroke); }
        WinBtn::Maximize => {
            let r = Rect::from_center_size(c, Vec2::splat(10.0));
            painter.rect_stroke(r, CornerRadius::same(1), stroke, StrokeKind::Inside);
        }
        WinBtn::Restore => {
            let back = Rect::from_center_size(c + Vec2::new(2.0, 2.0), Vec2::splat(8.0));
            let front = Rect::from_center_size(c - Vec2::new(2.0, 2.0), Vec2::splat(8.0));
            painter.rect_stroke(back, CornerRadius::same(1), stroke, StrokeKind::Inside);
            painter.rect_stroke(front, CornerRadius::same(1), stroke, StrokeKind::Inside);
        }
        WinBtn::Close => {
            painter.line_segment([Pos2::new(c.x - 5.0, c.y - 5.0), Pos2::new(c.x + 5.0, c.y + 5.0)], stroke);
            painter.line_segment([Pos2::new(c.x + 5.0, c.y - 5.0), Pos2::new(c.x - 5.0, c.y + 5.0)], stroke);
        }
    }
    resp
}

#[allow(dead_code)]
pub(crate) fn window_button(ui: &mut egui::Ui, p: &Pal, kind: WinBtn, height: f32) -> egui::Response {
    window_button_sized(ui, p, kind, 46.0, height)
}

pub(crate) fn paint_spinner(painter: &egui::Painter, center: Pos2, radius: f32, time_s: f32, color: Color32) {
    let head = (time_s * 4.0) % std::f32::consts::TAU;
    let mut prev: Option<Pos2> = None;
    for i in 0..14 {
        let a = head + i as f32 * std::f32::consts::TAU / 14.0;
        let pt = Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin());
        if let Some(pp) = prev {
            let alpha = ((i as f32 + 1.0) / 14.0 * 255.0) as u8;
            painter.line_segment(
                [pp, pt],
                Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)),
            );
        }
        prev = Some(pt);
    }
}

pub(crate) fn ring_spinner(ui: &mut egui::Ui, p: &Pal) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 16.0), Sense::hover());
    paint_spinner(&ui.painter().clone(), rect.center(), 5.5, ui.input(|i| i.time) as f32, p.text_base);
}

pub(crate) fn thread_tab_chrome_width(pinned: bool) -> (f32, f32, f32, f32, f32) {
    let left_pad = 8.0;
    let state_w = 14.0;
    let gap = 6.0;
    let close_slot_w = if pinned { 0.0 } else { 20.0 };
    let right_pad = if pinned { 10.0 } else { 6.0 };
    (left_pad, state_w, gap, close_slot_w, right_pad)
}

/// Measure the exact rendered width of `thread_tab_pill` for both pinned and unpinned tabs.
pub(crate) fn measure_thread_tab_width(
    painter: &egui::Painter,
    title: &str,
    active: bool,
    pinned: bool,
    max_w: f32,
) -> f32 {
    let font = if active { med(13.0) } else { prop(13.0) };
    let (left_pad, state_w, gap, close_slot_w, right_pad) = thread_tab_chrome_width(pinned);
    let chrome = left_pad + state_w + gap + close_slot_w + right_pad;
    let text_max = (max_w - chrome).max(16.0);
    let galley = ellipsize(painter, title, font, Color32::WHITE, text_max);
    (chrome + galley.size().x).min(max_w)
}

/// Top-bar Thread tab pill:
/// - Active: elevated paper-sheet (`p.panel` fill + `1px` `p.border`, `Inter 530`).
/// - Inactive: transparent (hover `p.panel_hover`).
/// - Quiet `14×14` state slot (spinner / accent unread dot / pin glyph / muted idle dot).
/// - Anti-jitter non-overlapping `[select_rect][close_rect]` hit boxes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn thread_tab_pill(
    ui: &mut egui::Ui,
    icons: &mut IconSet,
    p: &Pal,
    title: &str,
    active: bool,
    pinned: bool,
    running: bool,
    unread: bool,
    max_w: f32,
) -> (egui::Response, bool, bool) {
    let font = if active { med(13.0) } else { prop(13.0) };
    let text_fg = if active { p.text } else { p.text_base };
    let (left_pad, state_w, gap, close_slot_w, right_pad) = thread_tab_chrome_width(pinned);
    let chrome = left_pad + state_w + gap + close_slot_w + right_pad;
    let text_max = (max_w - chrome).max(16.0);
    let galley = ellipsize(ui.painter(), title, font.clone(), text_fg, text_max);
    let total_w = (chrome + galley.size().x).min(max_w);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, 28.0), Sense::hover());

    let close_rect = if pinned {
        Rect::NOTHING
    } else {
        Rect::from_min_size(
            Pos2::new(rect.right() - right_pad - 16.0, rect.center().y - 8.0),
            Vec2::splat(16.0),
        )
    };
    let select_rect = if pinned {
        rect
    } else {
        Rect::from_min_max(rect.min, Pos2::new((close_rect.left() - 2.0).max(rect.left() + 8.0), rect.max.y))
    };

    let sel_id = ui.make_persistent_id(("tab_sel", title, rect.left() as i32));
    let sel_resp = ui.interact(select_rect, sel_id, Sense::click());
    let close_resp = if !pinned {
        let cid = ui.make_persistent_id(("tab_cls", title, rect.left() as i32));
        Some(ui.interact(close_rect, cid, Sense::click()))
    } else {
        None
    };

    let hovered = sel_resp.hovered() || close_resp.as_ref().map(|r| r.hovered()).unwrap_or(false);
    let painter = ui.painter().clone();
    if active {
        painter.rect(rect, CornerRadius::same(7), p.panel, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
    } else if hovered {
        painter.rect_filled(rect, CornerRadius::same(7), p.panel_hover);
    }
    if sel_resp.has_focus() {
        focus_ring(&painter, rect, 7.0, p);
    }

    let state_rect = Rect::from_min_size(
        Pos2::new(rect.left() + left_pad, rect.center().y - 7.0),
        Vec2::splat(14.0),
    );
    if running {
        paint_spinner(&painter, state_rect.center(), 5.0, ui.input(|i| i.time) as f32, p.accent);
    } else if unread {
        painter.circle_filled(state_rect.center(), 3.0, p.accent);
    } else if pinned {
        icons.paint(ui.ctx(), &painter, "pin", Rect::from_center_size(state_rect.center(), Vec2::splat(12.0)), p.text_weak);
    } else {
        painter.circle_filled(state_rect.center(), 2.25, p.text_weaker);
    }

    let tx = state_rect.right() + gap;
    painter.galley(Pos2::new(tx, rect.center().y - galley.size().y * 0.5), galley, text_fg);

    let mut close_clicked = false;
    let show_close = !pinned && (active || hovered);
    if let Some(cr) = close_resp {
        if show_close {
            if cr.hovered() {
                painter.rect_filled(close_rect, CornerRadius::same(4), p.selected);
            }
            let x_col = if cr.hovered() { p.text } else { p.text_weak };
            icons.paint(ui.ctx(), &painter, "close", Rect::from_center_size(close_rect.center(), Vec2::splat(11.0)), x_col);
        }
        if cr.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Close thread (Ctrl+W)").clicked() {
            close_clicked = true;
        }
    }
    let middle_clicked = !pinned && sel_resp.middle_clicked();
    sel_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    (sel_resp.on_hover_cursor(CursorIcon::PointingHand), close_clicked, middle_clicked)
}

/// Attached `30px` paper shelf above the composer showing the active sticky Reply target.
pub(crate) fn reply_target_shelf(
    ui: &mut egui::Ui,
    icons: &mut IconSet,
    p: &Pal,
    label: &str,
    via_handoff: bool,
) -> bool {
    let mut cleared = false;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, CornerRadius::same(8), p.card, Stroke::new(1.0_f32, p.border_weak), StrokeKind::Inside);
    painter.line_segment(
        [Pos2::new(rect.left() + 1.0, rect.top() + 5.0), Pos2::new(rect.left() + 1.0, rect.bottom() - 5.0)],
        Stroke::new(2.5_f32, p.accent),
    );
    let ir = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.center().y - 6.5), Vec2::splat(13.0));
    icons.paint(ui.ctx(), &painter, "branch", ir, p.accent);
    let prefix = if via_handoff { "Replying via " } else { "Replying to " };
    let text = format!("{prefix}{label}");
    let avail = (rect.width() - 62.0).max(40.0);
    let g = ellipsize(&painter, &text, med(12.0), p.text, avail);
    painter.galley(Pos2::new(ir.right() + 6.0, rect.center().y - g.size().y * 0.5), g, p.text);
    let close_rect = Rect::from_min_size(Pos2::new(rect.right() - 26.0, rect.center().y - 10.0), Vec2::splat(20.0));
    let cid = ui.make_persistent_id("reply_shelf_clear");
    let cr = ui.interact(close_rect, cid, Sense::click());
    if cr.hovered() {
        painter.rect_filled(close_rect, CornerRadius::same(5), p.selected);
    }
    icons.paint(ui.ctx(), &painter, "close", Rect::from_center_size(close_rect.center(), Vec2::splat(12.0)), if cr.hovered() { p.text } else { p.text_weak });
    if cr.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Clear reply target (Esc when idle)").clicked() {
        cleared = true;
    }
    cleared
}

/// Interactive calm linked-project chip in the Thread header.
pub(crate) fn linked_project_chip(
    ui: &mut egui::Ui,
    icons: &mut IconSet,
    p: &Pal,
    label: &str,
    removable: bool,
) -> bool {
    let mut remove = false;
    let galley = ui.painter().layout_no_wrap(label.to_string(), mono(11.0), p.text_weak);
    let w = 8.0 + galley.size().x + if removable { 18.0 } else { 8.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, CornerRadius::same(6), p.card, Stroke::new(1.0_f32, p.border_weak), StrokeKind::Inside);
    painter.galley(Pos2::new(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5), galley, p.text_weak);
    if removable {
        let cr = Rect::from_min_size(Pos2::new(rect.right() - 16.0, rect.center().y - 6.0), Vec2::splat(12.0));
        let cresp = ui.interact(cr, ui.make_persistent_id(("proj_rm", label)), Sense::click());
        let show = resp.hovered() || cresp.hovered();
        if show {
            icons.paint(ui.ctx(), &painter, "close", Rect::from_center_size(cr.center(), Vec2::splat(10.0)), if cresp.hovered() { p.text } else { p.text_weak });
        }
        if cresp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Unlink project from thread").clicked() {
            remove = true;
        }
    }
    remove
}

pub(crate) fn tab_pill(ui: &mut egui::Ui, icons: &mut IconSet, p: &Pal, icon: &str, label: &str, active: bool) -> egui::Response {
    let font = if active { med(13.0) } else { prop(13.0) };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.text);
    let has_label = !label.is_empty();
    let width = 8.0 + 15.0 + if has_label { 6.0 + galley.size().x + 10.0 } else { 8.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let painter = ui.painter().clone();
    if active {
        painter.rect_filled(rect, CornerRadius::same(6), p.card);
    } else if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(6), p.card);
    }
    if resp.has_focus() {
        focus_ring(&painter, rect, 6.0, p);
    }
    let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.5), Vec2::splat(15.0));
    let fg = if active { p.text } else { p.text_base };
    icons.paint(ui.ctx(), &painter, icon, ir, if active { p.text } else { p.icon });
    if has_label {
        painter.text(Pos2::new(rect.left() + 8.0 + 15.0 + 6.0, rect.center().y), Align2::LEFT_CENTER, label, font, fg);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub(crate) fn inline_job(text: &str, p: &Pal, size: f32, max_width: f32, base: fn(f32) -> FontId) -> egui::text::LayoutJob {
    use omo_desktop::markdown::{parse_inline, InlineSpan};
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_width;
    let plain = egui::TextFormat {
        font_id: base(size),
        color: p.text,
        line_height: Some(size * 1.6),
        ..Default::default()
    };
    let bold_fmt = egui::TextFormat {
        font_id: bold(size),
        color: p.text,
        line_height: Some(size * 1.6),
        ..Default::default()
    };
    let italic_fmt = egui::TextFormat {
        font_id: base(size),
        color: p.text,
        italics: true,
        line_height: Some(size * 1.6),
        ..Default::default()
    };
    let code = egui::TextFormat {
        font_id: mono(size - 1.0),
        color: p.text,
        background: p.inline_code_bg,
        line_height: Some(size * 1.6),
        ..Default::default()
    };
    for span in parse_inline(text) {
        match span {
            InlineSpan::Plain(s) => job.append(&s, 0.0, plain.clone()),
            InlineSpan::Code(s) => job.append(&s, 0.0, code.clone()),
            InlineSpan::Bold(s) => job.append(&s, 0.0, bold_fmt.clone()),
            InlineSpan::Italic(s) => job.append(&s, 0.0, italic_fmt.clone()),
        }
    }
    if job.text.is_empty() {
        job.append(" ", 0.0, egui::TextFormat::default());
    }
    job
}

pub(crate) fn code_block(ui: &mut egui::Ui, p: &Pal, icons: &mut IconSet, code: &str, lang: &str) {
    let mut copy_clicked = false;
    Frame::default()
        .fill(p.code_bg)
        .stroke(Stroke::new(1.0_f32, p.border_weak))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin { left: 16, right: 12, top: 8, bottom: 12 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if !lang.is_empty() {
                    ui.label(RichText::new(lang).font(monob(12.0)).color(p.text_weak));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, icons, p, "copy", 14.0, p.icon, 26.0).on_hover_text("Copy code").clicked() {
                        copy_clicked = true;
                    }
                });
            });
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = ui.available_width();
            job.append(
                code.trim_end(),
                0.0,
                egui::TextFormat {
                    font_id: mono(13.0),
                    color: p.text,
                    line_height: Some(20.0),
                    ..Default::default()
                },
            );
            ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
        });
    if copy_clicked {
        ui.ctx().copy_text(code.to_string());
    }
    ui.add_space(12.0);
}

fn render_markdown_table(
    ui: &mut egui::Ui,
    p: &Pal,
    table: &omo_desktop::markdown::MdTable,
    max_w: f32,
) {
    let col_count = table.headers.len().max(1);
    let col_w = (max_w / col_count as f32).max(48.0);
    egui::Grid::new(ui.id().with(("md_table", table.headers.len(), table.rows.len())))
        .num_columns(col_count)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for header in &table.headers {
                let job = inline_job(header, p, 13.0, col_w, bold);
                ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
            }
            ui.end_row();
            for row in &table.rows {
                for col in 0..col_count {
                    let cell = row.get(col).map(String::as_str).unwrap_or("");
                    let job = inline_job(cell, p, 13.0, col_w, prop);
                    ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
                }
                ui.end_row();
            }
        });
}

pub(crate) fn render_markdown_cached(
    ui: &mut egui::Ui,
    p: &Pal,
    icons: &mut IconSet,
    cache: &mut omo_desktop::markdown::MarkdownCache,
    text: &str,
    msg_key: &str,
    expanded_thinks: &mut std::collections::HashSet<String>,
) {
    use omo_desktop::markdown::{MdBlock, MdElement};
    let max_w = ui.available_width();
    let elements = cache.get_or_parse_elements(text);
    for (bi, element) in elements.iter().enumerate() {
        match element {
            MdElement::Table(table) => {
                render_markdown_table(ui, p, table, max_w);
                ui.add_space(9.0);
            }
            MdElement::HorizontalRule => {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 9.0), Sense::hover());
                ui.painter().line_segment(
                    [Pos2::new(rect.left(), rect.center().y), Pos2::new(rect.right(), rect.center().y)],
                    Stroke::new(1.0, p.border),
                );
                ui.add_space(6.0);
            }
            MdElement::Block(block) => match block {
            MdBlock::Heading { level, text } => {
                let sz = match level {
                    1 => 17.0,
                    2 => 15.0,
                    _ => 14.0,
                };
                let job = inline_job(text, p, sz, max_w, bold);
                ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
                ui.add_space(6.0);
            }
            MdBlock::Paragraph { text } => {
                let job = inline_job(text, p, 14.0, ui.available_width(), prop);
                ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
                ui.add_space(9.0);
            }
            MdBlock::CodeBlock { lang, code } => {
                code_block(ui, p, icons, code, lang);
            }
            MdBlock::Bullet { text } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(4.0);
                    let line_h = 14.0 * 1.6;
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(10.0, line_h), Sense::hover());
                    ui.painter().circle_filled(Pos2::new(dot_rect.center().x, dot_rect.top() + line_h * 0.5), 2.5, p.text_weak);
                    let avail = ui.available_width().max(40.0);
                    let job = inline_job(text, p, 14.0, avail, prop);
                    ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
                });
                ui.add_space(4.0);
            }
            MdBlock::OrderedItem { number, text } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(2.0);
                    let num_w = (number.len() as f32 * 7.5 + 8.0).max(20.0);
                    let (nr, _) = ui.allocate_exact_size(Vec2::new(num_w, 14.0 * 1.6), Sense::hover());
                    ui.painter().text(Pos2::new(nr.left(), nr.top() + 14.0 * 0.8), Align2::LEFT_CENTER, number, mono(12.5), p.text_weak);
                    let avail = ui.available_width().max(40.0);
                    let job = inline_job(text, p, 14.0, avail, prop);
                    ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
                });
                ui.add_space(4.0);
            }
            MdBlock::BlockQuote { text } => {
                let inner = ui.horizontal_top(|ui| {
                    ui.add_space(12.0);
                    let avail = (ui.available_width() - 4.0).max(40.0);
                    let mut job = inline_job(text, p, 13.5, avail, prop);
                    for s in &mut job.sections {
                        s.format.color = p.text_base;
                    }
                    ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
                });
                let quote_rect = inner.response.rect;
                if quote_rect.height() > 2.0 {
                    ui.painter().line_segment(
                        [Pos2::new(quote_rect.left() + 3.0, quote_rect.top() + 2.0), Pos2::new(quote_rect.left() + 3.0, quote_rect.bottom() - 2.0)],
                        Stroke::new(2.0_f32, p.border),
                    );
                }
                ui.add_space(8.0);
            }
            MdBlock::ThinkBlock { content, closed } => {
                let key = format!("{msg_key}:think:{bi}");
                let expanded = expanded_thinks.contains(&key) || !closed;
                let label = if !closed { "Thinking…" } else { "Thought" };
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
                let painter = ui.painter().clone();
                if resp.hovered() {
                    painter.rect_filled(rect, CornerRadius::same(6), p.card);
                }
                let chev = if expanded { "chevron-down" } else { "chevron-right" };
                icons.paint(ui.ctx(), &painter, chev, Rect::from_min_size(Pos2::new(rect.left() + 4.0, rect.center().y - 6.0), Vec2::splat(12.0)), p.text_weak);
                painter.text(Pos2::new(rect.left() + 20.0, rect.center().y), Align2::LEFT_CENTER, label, med(12.0), p.text_weak);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && *closed {
                    if !expanded_thinks.remove(&key) {
                        expanded_thinks.insert(key);
                    }
                }
                if expanded && !content.trim().is_empty() {
                    let body = ui.horizontal_top(|ui| {
                        ui.add_space(16.0);
                        let avail = (ui.available_width() - 8.0).max(40.0);
                        let mut job = egui::text::LayoutJob::default();
                        job.wrap.max_width = avail;
                        job.append(
                            content.trim(),
                            0.0,
                            egui::TextFormat {
                                font_id: prop(12.5),
                                color: p.text_base,
                                line_height: Some(19.0),
                                ..Default::default()
                            },
                        );
                        ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).wrap().selectable(true));
                    });
                    let r = body.response.rect;
                    ui.painter().line_segment(
                        [Pos2::new(r.left() + 6.0, r.top() + 2.0), Pos2::new(r.left() + 6.0, r.bottom() - 2.0)],
                        Stroke::new(1.5_f32, p.border),
                    );
                }
                ui.add_space(6.0);
            }
            },
        }
    }
}

#[allow(dead_code)]
pub(crate) fn render_markdown(ui: &mut egui::Ui, p: &Pal, icons: &mut IconSet, text: &str) {
    let mut cache = omo_desktop::markdown::MarkdownCache::new(8);
    let mut expanded = std::collections::HashSet::new();
    render_markdown_cached(ui, p, icons, &mut cache, text, "tmp", &mut expanded);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop;
    use crate::theme::pal;
    use omo_desktop::markdown::{fence_close, fence_open};

    #[test]
    fn inline_backticks_require_a_closing_run() {
        let p = pal("light");
        let unclosed = inline_job("stream `unfinished", &p, 14.0, 400.0, prop);
        assert_eq!(unclosed.text, "stream `unfinished");
        assert!(unclosed
            .sections
            .iter()
            .all(|s| s.format.font_id.family != egui::FontFamily::Monospace));
        let closed = inline_job("run `cmd` now", &p, 14.0, 400.0, prop);
        assert_eq!(closed.text, "run cmd now");
        assert_eq!(
            closed
                .sections
                .iter()
                .filter(|s| s.format.font_id.family == egui::FontFamily::Monospace)
                .count(),
            1
        );
    }

    #[test]
    fn fences_require_matching_length_and_unindented_close() {
        assert_eq!(fence_open("````md"), Some((4, "md".to_string())));
        assert!(!fence_close("```", 4));
        assert!(fence_close("````", 4));
        assert!(!fence_close("```rust", 3));
        assert!(!fence_close("    ```", 3));
        assert_eq!(fence_open("    ```"), None);
        assert!(fence_close("   ```", 3));
    }

    #[test]
    fn ellipsize_helpers_flatten_newlines_and_keep_utf8_boundaries() {
        assert_eq!(single_line("a\nb\r\nc\td"), "a b c d");
        assert_eq!(char_prefix_byte("aé中", 2), 3);
        assert_eq!(char_prefix_byte("abc", 2), 2);
    }

    #[test]
    fn mini_automaton_indicator_renders_running_completed_and_error_states() {
        let ctx = egui::Context::default();
        let p = pal("light");
        for status in ["running", "completed", "error", "idle"] {
            let mut raw = egui::RawInput::default();
            raw.time = Some(1.25);
            ctx.begin_pass(raw);
            egui::CentralPanel::default().show(&ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                paint_mini_automaton_indicator(&ctx, ui.painter(), rect.center(), status, 0.25, &p);
            });
            let out = ctx.end_pass();
            assert!(
                out.shapes.len() >= 6,
                "mini automaton indicator must paint nodes and edges for status={status}"
            );
        }
    }
}
