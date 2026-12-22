//! Pure markdown block AST parser, code-fence-safe `<think>` splitter, inline span
//! tokenizer (`code`, `**bold**`, `*italic*`), and bounded LRU AST cache.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineSpan {
    Plain(String),
    Code(String),
    Bold(String),
    Italic(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdBlock {
    Heading { level: u8, text: String },
    Paragraph { text: String },
    CodeBlock { lang: String, code: String },
    Bullet { text: String },
    OrderedItem { number: String, text: String },
    BlockQuote { text: String },
    ThinkBlock { content: String, closed: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdTable {
    pub headers: Vec<String>,
    pub alignments: Vec<ColumnAlign>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdElement {
    Block(MdBlock),
    Table(MdTable),
    HorizontalRule,
}

fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ').count()
}

fn fence_open_with(line: &str) -> Option<(char, usize, String)> {
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    let rest = line.get(indent..)?;
    let ch = rest.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let ticks = rest.chars().take_while(|c| *c == ch).count();
    if ticks < 3 {
        return None;
    }
    let info = rest.get(ticks..)?.trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch, ticks, info.to_string()))
}

pub fn fence_open(line: &str) -> Option<(usize, String)> {
    fence_open_with(line).map(|(_, len, info)| (len, info))
}

fn fence_close_char(line: &str, fence_len: usize, ch: char) -> bool {
    let indent = leading_spaces(line);
    if indent > 3 {
        return false;
    }
    let Some(rest) = line.get(indent..) else {
        return false;
    };
    let ticks = rest.chars().take_while(|c| *c == ch).count();
    ticks >= fence_len && rest.get(ticks..).is_some_and(|r| r.trim().is_empty())
}

pub fn fence_close(line: &str, fence_len: usize) -> bool {
    let indent = leading_spaces(line);
    if indent > 3 {
        return false;
    }
    let Some(rest) = line.get(indent..) else {
        return false;
    };
    let Some(ch) = rest.chars().next() else {
        return false;
    };
    if ch != '`' && ch != '~' {
        return false;
    }
    fence_close_char(line, fence_len, ch)
}

fn parse_ordered_prefix(trimmed: &str) -> Option<(&str, &str)> {
    let bytes = trimmed.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits == 0 || digits > 6 || digits + 1 >= bytes.len() {
        return None;
    }
    if (bytes[digits] == b'.' || bytes[digits] == b')') && bytes[digits + 1] == b' ' {
        Some((&trimmed[..digits + 1], trimmed[digits + 2..].trim_start()))
    } else {
        None
    }
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = trimmed.get(hashes..)?;
    let text = rest.strip_prefix(' ')?;
    Some((u8::try_from(hashes).ok()?, text.trim()))
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let mut chars = trimmed.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '-' && first != '*' && first != '_' {
        return false;
    }
    let mut count = 1usize;
    for c in chars {
        if c != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn split_table_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(stripped) = s.strip_prefix('|') {
        s = stripped;
    }
    if s.ends_with('|') && !s.ends_with("\\|") {
        s = &s[..s.len() - 1];
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if chars.peek() == Some(&'|') {
                cur.push('|');
                let _ = chars.next();
            } else {
                cur.push(c);
            }
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn parse_delimiter_row(line: &str) -> Option<Vec<ColumnAlign>> {
    if !line.contains('|') && !line.contains('-') {
        return None;
    }
    let cells = split_table_row(line);
    if cells.is_empty() || cells.iter().all(|c| c.is_empty()) {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let t = cell.trim();
        if t.is_empty() {
            return None;
        }
        let left = t.starts_with(':');
        let right = t.ends_with(':');
        let mut middle = if left { t.get(1..)? } else { t };
        if right && !middle.is_empty() {
            middle = middle.get(..middle.len() - 1)?;
        }
        if middle.is_empty() || !middle.chars().all(|c| c == '-') {
            return None;
        }
        aligns.push(if left && right {
            ColumnAlign::Center
        } else if left {
            ColumnAlign::Left
        } else if right {
            ColumnAlign::Right
        } else {
            ColumnAlign::None
        });
    }
    Some(aligns)
}

fn normalize_row(mut row: Vec<String>, width: usize) -> Vec<String> {
    row.truncate(width);
    while row.len() < width {
        row.push(String::new());
    }
    row
}

/// Split assistant content into normal, table, and `<think>...</think>` elements while
/// ignoring tags that appear inside fenced code blocks or inline backticks.
pub fn parse_markdown_elements(text: &str) -> Vec<MdElement> {
    let mut blocks: Vec<MdElement> = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut quote: Vec<String> = Vec::new();
    let mut code: Vec<String> = Vec::new();
    let mut think: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut fence_len = 0usize;
    let mut fence_char = '`';
    let mut lang = String::new();
    let mut in_think = false;
    let mut think_fence: Option<(char, usize)> = None;

    let flush_para = |out: &mut Vec<MdElement>, buf: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(MdElement::Block(MdBlock::Paragraph { text: buf.join("\n") }));
            buf.clear();
        }
    };
    let flush_quote = |out: &mut Vec<MdElement>, buf: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(MdElement::Block(MdBlock::BlockQuote { text: buf.join("\n") }));
            buf.clear();
        }
    };

    let lines: Vec<&str> = text.lines().collect();
    let mut idx = 0usize;
    while idx < lines.len() {
        let raw = lines[idx];
        let line = raw.trim_end();
        idx += 1;

        if in_code {
            if fence_close_char(line, fence_len, fence_char) {
                blocks.push(MdElement::Block(MdBlock::CodeBlock {
                    lang: std::mem::take(&mut lang),
                    code: code.join("\n"),
                }));
                code.clear();
                in_code = false;
                fence_len = 0;
                fence_char = '`';
            } else {
                code.push(line.to_string());
            }
            continue;
        }

        if in_think {
            if let Some((ch, len)) = think_fence {
                if fence_close_char(line, len, ch) {
                    think_fence = None;
                }
                think.push(line.to_string());
                continue;
            }
            if let Some((ch, len, _)) = fence_open_with(line) {
                think_fence = Some((ch, len));
                think.push(line.to_string());
                continue;
            }
            if let Some(close_idx) = find_tag_outside_backticks(line, "</think>", 0) {
                let before = line.get(..close_idx).unwrap_or("").trim_end();
                if !before.is_empty() {
                    think.push(before.to_string());
                }
                blocks.push(MdElement::Block(MdBlock::ThinkBlock {
                    content: think.join("\n"),
                    closed: true,
                }));
                think.clear();
                in_think = false;
                let after = line
                    .get(close_idx + "</think>".len()..)
                    .unwrap_or("")
                    .trim();
                if !after.is_empty() {
                    para.push(after.to_string());
                }
            } else {
                think.push(line.to_string());
            }
            continue;
        }

        if let Some((ch, len, info)) = fence_open_with(line) {
            flush_para(&mut blocks, &mut para);
            flush_quote(&mut blocks, &mut quote);
            in_code = true;
            fence_len = len;
            fence_char = ch;
            lang = info;
            continue;
        }

        let trimmed = line.trim_start();
        let indent = leading_spaces(line);

        // Detect <think> only outside fenced code blocks and not inside inline code ticks.
        if let Some(open_idx) = find_tag_outside_backticks(trimmed, "<think>", 0) {
            let before = trimmed.get(..open_idx).unwrap_or("").trim_end();
            if !before.is_empty() {
                para.push(before.to_string());
            }
            flush_para(&mut blocks, &mut para);
            flush_quote(&mut blocks, &mut quote);
            let rest = trimmed.get(open_idx + "<think>".len()..).unwrap_or("");
            if let Some(close_idx) = find_tag_outside_backticks(rest, "</think>", 0) {
                blocks.push(MdElement::Block(MdBlock::ThinkBlock {
                    content: rest.get(..close_idx).unwrap_or("").trim().to_string(),
                    closed: true,
                }));
                let after = rest.get(close_idx + "</think>".len()..).unwrap_or("").trim();
                if !after.is_empty() {
                    para.push(after.to_string());
                }
            } else {
                in_think = true;
                if !rest.trim().is_empty() {
                    think.push(rest.trim_start().to_string());
                }
            }
            continue;
        }

        if trimmed.is_empty() {
            flush_para(&mut blocks, &mut para);
            flush_quote(&mut blocks, &mut quote);
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("> ").or_else(|| (trimmed == ">").then_some("")) {
            flush_para(&mut blocks, &mut para);
            quote.push(rest.to_string());
            continue;
        } else {
            flush_quote(&mut blocks, &mut quote);
        }

        // GFM table: header row with a pipe followed by a delimiter row.
        if trimmed.contains('|') {
            if let Some(next) = lines.get(idx) {
                let next_line = next.trim_end();
                if let Some(alignments) = parse_delimiter_row(next_line) {
                    let headers = split_table_row(trimmed);
                    if headers.len() == alignments.len() && !headers.is_empty() {
                        flush_para(&mut blocks, &mut para);
                        idx += 1;
                        let mut rows = Vec::new();
                        while let Some(row_raw) = lines.get(idx) {
                            let row_line = row_raw.trim_end();
                            if row_line.trim().is_empty()
                                || !row_line.contains('|')
                                || fence_open_with(row_line).is_some()
                            {
                                break;
                            }
                            rows.push(normalize_row(split_table_row(row_line), headers.len()));
                            idx += 1;
                        }
                        blocks.push(MdElement::Table(MdTable {
                            headers,
                            alignments,
                            rows,
                        }));
                        continue;
                    }
                }
            }
        }

        if is_horizontal_rule(trimmed) {
            flush_para(&mut blocks, &mut para);
            blocks.push(MdElement::HorizontalRule);
            continue;
        }

        if let Some((level, rest)) = parse_heading(trimmed) {
            flush_para(&mut blocks, &mut para);
            blocks.push(MdElement::Block(MdBlock::Heading {
                level,
                text: rest.to_string(),
            }));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            flush_para(&mut blocks, &mut para);
            let text = if indent == 0 {
                rest.to_string()
            } else {
                format!("{}{}", " ".repeat(indent), rest)
            };
            blocks.push(MdElement::Block(MdBlock::Bullet { text }));
            continue;
        }
        if let Some((num, rest)) = parse_ordered_prefix(trimmed) {
            flush_para(&mut blocks, &mut para);
            let text = if indent == 0 {
                rest.to_string()
            } else {
                format!("{}{}", " ".repeat(indent), rest)
            };
            blocks.push(MdElement::Block(MdBlock::OrderedItem {
                number: num.to_string(),
                text,
            }));
            continue;
        }

        para.push(line.to_string());
    }

    if in_code {
        blocks.push(MdElement::Block(MdBlock::CodeBlock {
            lang,
            code: code.join("\n"),
        }));
    }
    if in_think {
        blocks.push(MdElement::Block(MdBlock::ThinkBlock {
            content: think.join("\n"),
            closed: false,
        }));
    }
    flush_quote(&mut blocks, &mut quote);
    flush_para(&mut blocks, &mut para);
    blocks
}

/// Parse markdown into legacy block AST; tables degrade to readable paragraphs and
/// thematic breaks to a rule glyph until widgets render `parse_markdown_elements`.
pub fn parse_markdown(text: &str) -> Vec<MdBlock> {
    parse_markdown_elements(text)
        .into_iter()
        .map(|element| match element {
            MdElement::Block(block) => block,
            MdElement::Table(table) => {
                let mut lines = vec![table.headers.join(" | ")];
                for row in table.rows {
                    lines.push(row.join(" | "));
                }
                MdBlock::Paragraph { text: lines.join("\n") }
            }
            MdElement::HorizontalRule => MdBlock::Paragraph { text: "────────".into() },
        })
        .collect()
}

fn char_at(text: &str, idx: usize) -> Option<char> {
    text.get(idx..)?.chars().next()
}

fn run_len(text: &str, idx: usize, ch: char) -> usize {
    text.get(idx..)
        .map(|s| s.chars().take_while(|c| *c == ch).count())
        .unwrap_or(0)
}

fn find_tag_outside_backticks(line: &str, tag: &str, from: usize) -> Option<usize> {
    let mut in_ticks = 0usize;
    let mut i = from;
    while i < line.len() {
        let ch = char_at(line, i)?;
        if ch == '`' {
            let run = run_len(line, i, '`');
            if in_ticks == 0 {
                in_ticks = run;
            } else if in_ticks == run {
                in_ticks = 0;
            }
            i += run;
            continue;
        }
        if in_ticks == 0 && line.get(i..).is_some_and(|s| s.starts_with(tag)) {
            return Some(i);
        }
        i += ch.len_utf8();
    }
    None
}

fn find_code_close(text: &str, from: usize, run: usize) -> Option<(usize, usize)> {
    let mut j = from;
    while j < text.len() {
        let ch = char_at(text, j)?;
        if ch == '`' {
            let r = run_len(text, j, '`');
            if r == run {
                return Some((j, j + r));
            }
            j += r;
        } else {
            j += ch.len_utf8();
        }
    }
    None
}

fn find_emphasis_close(text: &str, from: usize) -> Option<(usize, usize)> {
    let mut j = from;
    let mut prev = '\0';
    while j < text.len() {
        let ch = char_at(text, j)?;
        if ch == '`' {
            let run = run_len(text, j, '`');
            let open_end = j + run;
            if let Some((_, ce)) = find_code_close(text, open_end, run) {
                j = ce;
            } else {
                j = open_end;
            }
            prev = '`';
            continue;
        }
        if ch == '*' && char_at(text, j + 1) == Some('*') {
            if j > from && prev != ' ' {
                return Some((j, j + 2));
            }
            j += 2;
            prev = '*';
            continue;
        }
        prev = ch;
        j += ch.len_utf8();
    }
    None
}

fn find_single_star_close(text: &str, from: usize) -> Option<(usize, usize)> {
    let mut j = from;
    let mut prev = '\0';
    while j < text.len() {
        let ch = char_at(text, j)?;
        if ch == '`' {
            let run = run_len(text, j, '`');
            let open_end = j + run;
            if let Some((_, ce)) = find_code_close(text, open_end, run) {
                j = ce;
            } else {
                j = open_end;
            }
            prev = '`';
            continue;
        }
        if ch == '*' {
            if char_at(text, j + 1) == Some('*') {
                j += 2;
                prev = '*';
                continue;
            }
            if j > from && prev != ' ' {
                return Some((j, j + 1));
            }
        }
        prev = ch;
        j += ch.len_utf8();
    }
    None
}

fn parse_link(text: &str, start: usize) -> Option<(&str, &str, usize)> {
    let rest = text.get(start..)?;
    let close_rel = rest.get(1..)?.find(']')?;
    let close_idx = start + 1 + close_rel;
    if char_at(text, close_idx + 1) != Some('(') {
        return None;
    }
    let url_start = close_idx + 2;
    let url_rel = text.get(url_start..)?.find(')')?;
    let url_end = url_start + url_rel;
    let label = text.get(start + 1..close_idx)?;
    let url = text.get(url_start..url_end)?.trim();
    if url.is_empty() {
        return None;
    }
    Some((label, url, url_end + 1))
}

fn push_plain(out: &mut Vec<InlineSpan>, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(InlineSpan::Plain(prev)) = out.last_mut() {
        prev.push_str(s);
    } else {
        out.push(InlineSpan::Plain(s.to_string()));
    }
}

fn push_styled(out: &mut Vec<InlineSpan>, s: &str, bold: bool, italic: bool) {
    if s.is_empty() {
        return;
    }
    if bold {
        out.push(InlineSpan::Bold(s.to_string()));
    } else if italic {
        out.push(InlineSpan::Italic(s.to_string()));
    } else {
        push_plain(out, s);
    }
}

fn parse_range(text: &str, bold: bool, italic: bool, depth: u8, out: &mut Vec<InlineSpan>) {
    if depth > 8 {
        push_styled(out, text, bold, italic);
        return;
    }
    let mut plain_start = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        let Some(ch) = char_at(text, i) else {
            break;
        };
        if ch == '`' {
            let run = run_len(text, i, '`');
            let open_end = i + run;
            if let Some((cs, ce)) = find_code_close(text, open_end, run) {
                if cs > open_end {
                    push_styled(out, text.get(plain_start..i).unwrap_or(""), bold, italic);
                    if let Some(content) = text.get(open_end..cs) {
                        out.push(InlineSpan::Code(content.to_string()));
                    }
                    i = ce;
                    plain_start = i;
                    continue;
                }
            }
            i = open_end;
            continue;
        }
        if ch == '*' {
            if char_at(text, i + 1) == Some('*') {
                let content_start = i + 2;
                if let Some((cs, ce)) = find_emphasis_close(text, content_start) {
                    if cs > content_start {
                        push_styled(out, text.get(plain_start..i).unwrap_or(""), bold, italic);
                        if let Some(inner) = text.get(content_start..cs) {
                            parse_range(inner, true, italic, depth + 1, out);
                        }
                        i = ce;
                        plain_start = i;
                        continue;
                    }
                }
                i += 2;
                continue;
            }
            let content_start = i + 1;
            let next = char_at(text, content_start);
            if next.is_some() && next != Some(' ') {
                if let Some((cs, ce)) = find_single_star_close(text, content_start) {
                    if cs > content_start {
                        push_styled(out, text.get(plain_start..i).unwrap_or(""), bold, italic);
                        if let Some(inner) = text.get(content_start..cs) {
                            parse_range(inner, bold, true, depth + 1, out);
                        }
                        i = ce;
                        plain_start = i;
                        continue;
                    }
                }
            }
            i += 1;
            continue;
        }
        if ch == '[' {
            if let Some((label, url, end)) = parse_link(text, i) {
                push_styled(out, text.get(plain_start..i).unwrap_or(""), bold, italic);
                parse_range(label, bold, italic, depth + 1, out);
                push_styled(out, &format!(" ({url})"), bold, italic);
                i = end;
                plain_start = i;
                continue;
            }
        }
        i += ch.len_utf8();
    }
    push_styled(out, text.get(plain_start..).unwrap_or(""), bold, italic);
}

/// Tokenize inline `` `code` ``, `**bold**`, `*italic*`, and `[label](url)` spans.
/// Unmatched backtick runs or emphasis markers remain plain text so in-flight
/// streaming tokens never flicker the rest of a paragraph.
pub fn parse_inline(text: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    parse_range(text, false, false, 0, &mut spans);
    spans
}

fn content_hash(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Bounded LRU cache of parsed markdown block ASTs so unchanged historical
/// messages never re-parse or re-allocate `Vec<MdBlock>` per frame.
pub struct MarkdownCache {
    cap: usize,
    tick: u64,
    entries: HashMap<(u64, usize), (u64, Arc<str>, Arc<[MdBlock]>)>,
    element_entries: HashMap<(u64, usize), (u64, Arc<str>, Arc<[MdElement]>)>,
    hits: u64,
    misses: u64,
}

impl Default for MarkdownCache {
    fn default() -> Self {
        Self::new(512)
    }
}

impl MarkdownCache {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(8),
            tick: 0,
            entries: HashMap::new(),
            element_entries: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub fn get_or_parse(&mut self, text: &str) -> Arc<[MdBlock]> {
        self.tick = self.tick.wrapping_add(1);
        let key = (content_hash(text), text.len());
        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.1.as_ref() == text {
                self.hits += 1;
                entry.0 = self.tick;
                return Arc::clone(&entry.2);
            }
        }
        self.misses += 1;
        if self.entries.len() >= self.cap && !self.entries.contains_key(&key) {
            let evict_count = (self.cap / 4).max(1);
            let mut ages: Vec<((u64, usize), u64)> =
                self.entries.iter().map(|(k, (t, _, _))| (*k, *t)).collect();
            ages.sort_by_key(|(_, t)| *t);
            for (k, _) in ages.into_iter().take(evict_count) {
                self.entries.remove(&k);
            }
        }
        let parsed: Arc<[MdBlock]> = parse_markdown(text).into();
        let text_arc: Arc<str> = Arc::from(text);
        self.entries.insert(key, (self.tick, text_arc, Arc::clone(&parsed)));
        parsed
    }

    pub fn get_or_parse_elements(&mut self, text: &str) -> Arc<[MdElement]> {
        self.tick = self.tick.wrapping_add(1);
        let key = (content_hash(text), text.len());
        if let Some(entry) = self.element_entries.get_mut(&key) {
            if entry.1.as_ref() == text {
                self.hits += 1;
                entry.0 = self.tick;
                return Arc::clone(&entry.2);
            }
        }
        self.misses += 1;
        if self.element_entries.len() >= self.cap && !self.element_entries.contains_key(&key) {
            let evict_count = (self.cap / 4).max(1);
            let mut ages: Vec<((u64, usize), u64)> =
                self.element_entries.iter().map(|(k, (t, _, _))| (*k, *t)).collect();
            ages.sort_by_key(|(_, t)| *t);
            for (k, _) in ages.into_iter().take(evict_count) {
                self.element_entries.remove(&k);
            }
        }
        let parsed: Arc<[MdElement]> = parse_markdown_elements(text).into();
        let text_arc: Arc<str> = Arc::from(text);
        self.element_entries
            .insert(key, (self.tick, text_arc, Arc::clone(&parsed)));
        parsed
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn misses(&self) -> u64 {
        self.misses
    }
}
