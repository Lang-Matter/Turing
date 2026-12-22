use eframe::egui::{self, Color32, ColorImage, Context, Rect, TextureHandle, TextureId, TextureOptions};
use std::collections::HashMap;

const ICON_CACHE_CAP: usize = 512;

#[derive(serde::Deserialize, Clone)]
struct IconDef {
    #[serde(rename = "viewBox")]
    view_box: String,
    body: String,
}

pub struct IconSet {
    catalog: HashMap<String, IconDef>,
    order: HashMap<String, u16>,
    textures: HashMap<(u16, u16), (u64, TextureHandle)>,
    frame: u64,
}

impl IconSet {
    pub fn new() -> Self {
        let catalog: HashMap<String, IconDef> =
            serde_json::from_str(include_str!("../assets/icons.json")).unwrap_or_default();
        let order = catalog.keys().enumerate().map(|(i, k)| (k.clone(), i as u16)).collect();
        Self {
            catalog,
            order,
            textures: HashMap::new(),
            frame: 0,
        }
    }

    /// Advance the logical frame counter and perform deferred LRU eviction
    /// strictly between frames (never dropping textures mid-frame).
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if self.textures.len() <= ICON_CACHE_CAP {
            return;
        }
        let target_evict = self.textures.len().saturating_sub(ICON_CACHE_CAP).max(64);
        let cur_frame = self.frame;
        let mut ages: Vec<((u16, u16), u64)> = self
            .textures
            .iter()
            .filter(|(_, (last_used, _))| *last_used + 1 < cur_frame)
            .map(|(k, (last_used, _))| (*k, *last_used))
            .collect();
        ages.sort_by_key(|(_, used)| *used);
        for (k, _) in ages.into_iter().take(target_evict) {
            self.textures.remove(&k);
        }
    }

    fn render_white_texture(&self, ctx: &Context, name: &str, logical_px: f32) -> Option<ColorImage> {
        let def = self.catalog.get(name)?;
        let px = ((logical_px * ctx.pixels_per_point().max(1.0)).round() as u32).clamp(8, 256);
        let vb: Vec<f32> = def
            .view_box
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|s| s.parse().ok())
            .collect();
        let (vx, vy, vw, vh) = if vb.len() == 4 {
            (vb[0], vb[1], vb[2], vb[3])
        } else {
            (0.0, 0.0, px as f32, px as f32)
        };
        let body = def.body.replace("currentColor", "#ffffff");
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vx} {vy} {vw} {vh}" width="{vw}" height="{vh}" fill="none">{body}</svg>"#
        );
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
        let s = px as f32 / vw.max(vh);
        let tx = (px as f32 - vw * s) * 0.5;
        let ty = (px as f32 - vh * s) * 0.5;
        let transform = resvg::tiny_skia::Transform::from_row(s, 0.0, 0.0, s, tx, ty);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        let data = pixmap.data();
        let mut rgba = Vec::with_capacity((px * px * 4) as usize);
        for chunk in data.chunks_exact(4) {
            let alpha = chunk[3];
            rgba.extend_from_slice(&[255, 255, 255, alpha]);
        }
        Some(ColorImage::from_rgba_unmultiplied(
            [px as usize, px as usize],
            &rgba,
        ))
    }

    pub fn texture(&mut self, ctx: &Context, name: &str, logical_px: f32) -> Option<TextureId> {
        let px = ((logical_px * ctx.pixels_per_point().max(1.0)).round() as u32).clamp(8, 256);
        let icon_id = *self.order.get(name)?;
        let key = (icon_id, px as u16);
        if let Some((last_used, handle)) = self.textures.get_mut(&key) {
            *last_used = self.frame;
            return Some(handle.id());
        }
        let image = self.render_white_texture(ctx, name, logical_px)?;
        let label = format!("icon-{icon_id}-{px}");
        let handle = ctx.load_texture(label, image, TextureOptions::LINEAR);
        let id = handle.id();
        self.textures.insert(key, (self.frame, handle));
        Some(id)
    }

    pub fn paint(&mut self, ctx: &Context, painter: &egui::Painter, name: &str, rect: Rect, color: Color32) -> bool {
        if let Some(id) = self.texture(ctx, name, rect.width()) {
            painter.image(
                id,
                rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                color,
            );
            true
        } else {
            false
        }
    }
}
