//! Pure viewport, popover, modal, and composer layout calculators.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewportClass {
    Mobile,
    Narrow,
    Desktop,
}

impl ViewportClass {
    pub fn from_width(width: f32) -> Self {
        if width < 460.0 {
            ViewportClass::Mobile
        } else if width < 960.0 {
            ViewportClass::Narrow
        } else {
            ViewportClass::Desktop
        }
    }

    pub fn docks_right_panel(self) -> bool {
        matches!(self, ViewportClass::Desktop)
    }

    pub fn is_compact_composer(self) -> bool {
        matches!(self, ViewportClass::Mobile)
    }
}

/// Clamp a floating popover's top-left origin so it stays strictly inside
/// `[margin, viewport - size - margin]` on both axes.
pub fn clamp_popover(anchor: (f32, f32), pop_size: (f32, f32), viewport: (f32, f32), margin: f32) -> (f32, f32) {
    let vw = viewport.0.max(1.0);
    let vh = viewport.1.max(1.0);
    let pw = pop_size.0.clamp(0.0, (vw - margin * 2.0).max(0.0));
    let ph = pop_size.1.clamp(0.0, (vh - margin * 2.0).max(0.0));
    let max_x = (vw - pw - margin).max(margin);
    let max_y = (vh - ph - margin).max(margin);
    (anchor.0.clamp(margin, max_x), anchor.1.clamp(margin, max_y))
}

/// Compute a center-anchored responsive modal width and top-left origin `(x, y, w, h)`
/// that never overflows horizontally or vertically on small viewports (including `390px`).
pub fn modal_bounds(viewport: (f32, f32), desired_w: f32, desired_h: f32, pad: f32) -> (f32, f32, f32, f32) {
    let vw = viewport.0.max(120.0);
    let vh = viewport.1.max(120.0);
    let max_w = (vw - pad * 2.0).max(100.0);
    let max_h = (vh - pad * 2.0).max(100.0);
    let w = desired_w.min(max_w);
    let h = desired_h.min(max_h);
    let x = ((vw - w) * 0.5).max(pad * 0.5);
    let y = ((vh - h) * 0.5).max(pad * 0.5);
    (x, y, w, h)
}

/// Available width for the composer model label, collapsing cleanly to `0.0`
/// on narrow widths so toolbar controls never clip or overflow past the card edge.
pub fn composer_model_width(available_width: f32, reserved_controls_w: f32) -> f32 {
    let remaining = available_width - reserved_controls_w;
    if remaining < 48.0 {
        0.0
    } else {
        remaining.min(360.0)
    }
}

/// Compute the docked or overlay right-panel width for a given viewport width.
pub fn right_panel_width(viewport_w: f32) -> f32 {
    if viewport_w < 460.0 {
        (viewport_w - 16.0).clamp(260.0, 420.0)
    } else {
        (viewport_w * 0.29).clamp(300.0, 420.0)
    }
}
