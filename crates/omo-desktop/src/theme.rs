use eframe::egui::Color32;
use omo_desktop::contrast::{self, PalTokens};

#[derive(Clone, Copy)]
pub(crate) struct Pal {
    pub(crate) dark: bool,
    pub(crate) page: Color32,
    pub(crate) panel: Color32,
    pub(crate) panel_hover: Color32,
    pub(crate) selected: Color32,
    pub(crate) card: Color32,
    pub(crate) border: Color32,
    pub(crate) border_weak: Color32,
    pub(crate) checkbox_border: Color32,
    pub(crate) sep: Color32,
    pub(crate) text: Color32,
    pub(crate) text_base: Color32,
    pub(crate) text_weak: Color32,
    pub(crate) text_weaker: Color32,
    pub(crate) icon: Color32,
    pub(crate) accent: Color32,
    pub(crate) success: Color32,
    pub(crate) warning: Color32,
    pub(crate) danger: Color32,
    pub(crate) info: Color32,
    pub(crate) send_disabled: Color32,
    pub(crate) send_enabled: Color32,
    pub(crate) send_fg: Color32,
    pub(crate) selection: Color32,
    pub(crate) user_bubble: Color32,
    pub(crate) code_bg: Color32,
    pub(crate) inline_code_bg: Color32,
    pub(crate) shadow: Color32,
}

pub(crate) fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb(((hex >> 16) & 0xff) as u8, ((hex >> 8) & 0xff) as u8, (hex & 0xff) as u8)
}

fn from_tokens(t: PalTokens) -> Pal {
    Pal {
        dark: t.dark,
        page: rgb(t.page),
        panel: rgb(t.panel),
        panel_hover: rgb(t.panel_hover),
        selected: rgb(t.selected),
        card: rgb(t.card),
        border: rgb(t.border),
        border_weak: rgb(t.border_weak),
        checkbox_border: rgb(contrast::checkbox_unchecked_border(t.dark)),
        sep: rgb(t.sep),
        text: rgb(t.text),
        text_base: rgb(t.text_base),
        text_weak: rgb(t.text_weak),
        text_weaker: rgb(t.text_weaker),
        icon: rgb(t.icon),
        accent: rgb(t.accent),
        success: rgb(t.success),
        warning: rgb(t.warning),
        danger: rgb(t.danger),
        info: rgb(t.info),
        send_disabled: rgb(t.send_disabled),
        send_enabled: rgb(t.send_enabled),
        send_fg: rgb(t.send_fg),
        selection: if t.dark {
            Color32::from_rgba_unmultiplied(212, 122, 88, 64)
        } else {
            Color32::from_rgba_unmultiplied(156, 74, 47, 46)
        },
        user_bubble: rgb(t.user_bubble),
        code_bg: rgb(t.code_bg),
        inline_code_bg: rgb(t.inline_code_bg),
        shadow: Color32::from_rgba_unmultiplied(0, 0, 0, if t.dark { 110 } else { 16 }),
    }
}

pub(crate) fn pal(theme: &str) -> Pal {
    from_tokens(contrast::tokens(theme))
}
