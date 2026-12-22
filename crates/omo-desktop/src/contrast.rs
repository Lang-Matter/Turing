//! WCAG 2.1 palette tokens, contrast helpers, and privacy redaction.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PalTokens {
    pub dark: bool,
    pub page: u32,
    pub panel: u32,
    pub panel_hover: u32,
    pub selected: u32,
    pub card: u32,
    pub border: u32,
    pub border_weak: u32,
    pub sep: u32,
    pub text: u32,
    pub text_base: u32,
    pub text_weak: u32,
    pub text_weaker: u32,
    pub icon: u32,
    pub accent: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    pub info: u32,
    pub chip_fg: u32,
    pub send_disabled: u32,
    pub send_enabled: u32,
    pub send_fg: u32,
    pub user_bubble: u32,
    pub code_bg: u32,
    pub inline_code_bg: u32,
}

pub const WCAG_AA_TEXT_CONTRAST: f64 = 4.5;
pub const WCAG_AA_NON_TEXT_CONTRAST: f64 = 3.0;

pub const fn light_tokens() -> PalTokens {
    PalTokens {
        dark: false,
        page: 0xf5f2eb,
        panel: 0xfaf8f4,
        panel_hover: 0xece8de,
        selected: 0xe7e2d6,
        card: 0xefece3,
        border: 0xdfd9cc,
        border_weak: 0xdfd9cc,
        sep: 0xe5dfd3,
        text: 0x1f1d1a,
        text_base: 0x433e37,
        text_weak: 0x5c564e,
        text_weaker: 0x6e675e,
        icon: 0x5c564e,
        accent: 0x9c4a2f,
        success: 0x2a5c45,
        warning: 0x875900,
        danger: 0xbd280e,
        info: 0x3250df,
        chip_fg: 0xffffff,
        send_disabled: 0xa7a7a7,
        send_enabled: 0x1f1d1a,
        send_fg: 0xfaf8f4,
        user_bubble: 0xefece3,
        code_bg: 0xfaf8f4,
        inline_code_bg: 0xe7e2d6,
    }
}

pub const fn dark_tokens() -> PalTokens {
    PalTokens {
        dark: true,
        page: 0x161513,
        panel: 0x1e1c19,
        panel_hover: 0x28241f,
        selected: 0x2e2a25,
        card: 0x26231f,
        border: 0x332f29,
        border_weak: 0x2a2621,
        sep: 0x332f29,
        // Slightly lifted from #ede8de (+2 RGB) so text on card (#26231f) clears 13.0:1 (13.05:1 vs 12.81:1).
        text: 0xefeae0,
        text_base: 0xc8c0b2,
        text_weak: 0x9e9688,
        // Clears WCAG AA 4.5:1 on panel (4.98:1), card (4.58:1), and panel_hover (4.52:1).
        text_weaker: 0x928a7d,
        icon: 0x9e9688,
        accent: 0xd47a58,
        success: 0x6eb292,
        warning: 0xfcd53a,
        danger: 0xfe6048,
        info: 0xedb2f1,
        // Dark ink on the terracotta accent chip (#d47a58) clears 4.5:1 (5.84:1 vs 2.67:1 for #ededed).
        chip_fg: 0x161513,
        send_disabled: 0x3a3a3a,
        send_enabled: 0xede8de,
        send_fg: 0x161513,
        user_bubble: 0x26231f,
        code_bg: 0x191714,
        inline_code_bg: 0x2e2a25,
    }
}

pub fn tokens(theme: &str) -> PalTokens {
    if theme == "dark" {
        dark_tokens()
    } else {
        light_tokens()
    }
}

/// Unchecked checkbox border stroke color, lifted to clear WCAG 2.1 non-text
/// UI contrast (`>= 3.0:1`) against both `panel` and `card` surfaces in light and dark themes.
pub const fn checkbox_unchecked_border(dark: bool) -> u32 {
    if dark { 0x8a8275 } else { 0x8a8275 }
}

fn srgb_channel_to_linear(c: u8) -> f64 {
    let v = (c as f64) / 255.0;
    if v <= 0.03928 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub fn relative_luminance(hex: u32) -> f64 {
    let r = srgb_channel_to_linear(((hex >> 16) & 0xff) as u8);
    let g = srgb_channel_to_linear(((hex >> 8) & 0xff) as u8);
    let b = srgb_channel_to_linear((hex & 0xff) as u8);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn contrast_ratio(fg: u32, bg: u32) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Mask API keys, bearer tokens, and user home directories before displaying or
/// logging diagnostic strings in the Inspector / Subagents views.
pub fn redact_sensitive_preview(input: &str) -> String {
    let mut s = redact_home_paths(input);
    s = redact_bearer_tokens(&s);
    for prefix in ["sk-or-v1-", "sk-ant-", "sk-proj-", "sk-", "or-", "AIza", "ghp_", "gho_", "xoxb-", "xoxp-"] {
        s = redact_prefixed_token(&s, prefix);
    }
    s
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.'
}

fn redact_prefixed_token(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(prefix) {
        let before_ok = pos == 0
            || !rest.as_bytes()[pos - 1].is_ascii_alphanumeric()
                && rest.as_bytes()[pos - 1] != b'_'
                && rest.as_bytes()[pos - 1] != b'-';
        out.push_str(&rest[..pos]);
        let after_prefix = &rest[pos + prefix.len()..];
        let tok_len = after_prefix.bytes().take_while(|b| is_token_char(*b)).count();
        let min_len = if prefix == "sk-" || prefix == "or-" { 12 } else { 10 };
        if before_ok && tok_len >= min_len {
            out.push_str(prefix);
            out.push_str("••••");
            rest = &after_prefix[tok_len..];
        } else {
            out.push_str(prefix);
            rest = after_prefix;
        }
    }
    out.push_str(rest);
    out
}

fn redact_bearer_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let needle = b"bearer ";
    let mut i = 0usize;
    while i < bytes.len() {
        if i + needle.len() <= bytes.len() && bytes[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let tok_start = i + needle.len();
            let tok_len = bytes[tok_start..]
                .iter()
                .take_while(|b| is_token_char(**b) || **b == b'=')
                .count();
            if before_ok && tok_len >= 8 {
                out.push_str(&input[i..tok_start]);
                out.push_str("••••");
                i = tok_start + tok_len;
                continue;
            }
        }
        let ch_len = input[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        out.push_str(&input[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn redact_home_paths(input: &str) -> String {
    let mut s = replace_user_dir(input, "C:\\Users\\", '\\');
    s = replace_user_dir(&s, "c:\\Users\\", '\\');
    s = replace_user_dir(&s, "C:/Users/", '/');
    s = replace_user_dir(&s, "c:/Users/", '/');
    s = replace_user_dir(&s, "/home/", '/');
    s = replace_user_dir(&s, "/Users/", '/');
    s
}

fn replace_user_dir(input: &str, prefix: &str, sep: char) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(prefix) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + prefix.len()..];
        let name_end = after
            .find(|c: char| c == sep || c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']'))
            .unwrap_or(after.len());
        let name = &after[..name_end];
        if !name.is_empty() && name != "Public" && name != "Default" {
            out.push('~');
            rest = &after[name_end..];
        } else {
            out.push_str(prefix);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}
