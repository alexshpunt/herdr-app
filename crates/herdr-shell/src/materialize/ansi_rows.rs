use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    mem::size_of,
    rc::Rc,
    str::Chars,
};

use gpui::{
    App, Div, Font, FontStyle, FontWeight, Hsla, ParentElement, SharedString, Styled,
    StyledText, TextRun, UnderlineStyle, div, font, px, rgb,
};

use crate::{spec::AnsiRowsSpec, value::scaled_px};

const MAX_CACHED_ROWS: usize = 4_096;
const MAX_CACHED_BYTES: usize = 4 * 1024 * 1024;
const DIM_OPACITY: f32 = 0.65;

thread_local! {
    // Parsed rows are independent of pane width, font and theme. Keep them out of
    // both the per-frame arena and the lifetime of a particular mod runtime.
    static CACHE: RefCell<RowCache> = RefCell::default();
}

/// Return the text and a uniform ANSI background without resolving theme colors.
pub(crate) fn inspect(line: String) -> (SharedString, Option<AnsiColor>) {
    CACHE.with_borrow_mut(|cache| {
        let row = cache.get(&line);
        (row.text.clone(), row.uniform_bg)
    })
}

pub(super) fn render(spec: AnsiRowsSpec, _cx: &mut App) -> Div {
    let font = font(spec.font_family.clone());
    let line_height = scaled_px(spec.line_height);
    let mut group = div()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .whitespace_nowrap()
        .text_size(scaled_px(spec.font_size))
        .line_height(line_height);

    CACHE.with_borrow_mut(|cache| {
        for (index, line) in spec.lines.iter().enumerate() {
            let parsed = cache.get(line);
            let background = spec.backgrounds.get(index).copied().flatten().or_else(|| {
                parsed
                    .uniform_bg
                    .and_then(|color| color.resolve(&spec.palette))
            });
            let mut row = div().h(line_height).flex_none().w_full();
            if let Some(background) = background {
                row = row.bg(background);
            }
            // One text element per row, regardless of how often the SGR style changes.
            if !parsed.text.is_empty() {
                let runs = parsed
                    .spans
                    .iter()
                    .map(|span| span.to_run(&font, &spec))
                    .collect();
                row = row.child(StyledText::new(parsed.text.clone()).with_runs(runs));
            }
            group = group.child(row);
        }
        group
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnsiColor {
    Indexed(u8),
    Rgb(u32),
}

impl AnsiColor {
    fn indexed(index: u16) -> Option<Self> {
        const LEVELS: [u32; 6] = [0, 95, 135, 175, 215, 255];
        let value = match index {
            0..=15 => return Some(Self::Indexed(index as u8)),
            16..=231 => {
                let index = usize::from(index - 16);
                (LEVELS[index / 36] << 16) | (LEVELS[index / 6 % 6] << 8) | LEVELS[index % 6]
            }
            232..=255 => (8 + u32::from(index - 232) * 10) * 0x010101,
            _ => return None,
        };
        Some(Self::Rgb(value))
    }

    fn resolve(self, palette: &[Hsla]) -> Option<Hsla> {
        match self {
            Self::Indexed(index) => palette.get(usize::from(index)).copied(),
            Self::Rgb(value) => Some(rgb(value).into()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Style {
    fg: Option<AnsiColor>,
    bg: Option<AnsiColor>,
    bold: bool,
    italic: bool,
    underline: bool,
    dim: bool,
    inverse: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct Span {
    len: usize,
    style: Style,
}

impl Span {
    fn to_run(&self, font: &Font, spec: &AnsiRowsSpec) -> TextRun {
        let style = self.style;
        let mut fg = style
            .fg
            .and_then(|color| color.resolve(&spec.palette))
            .unwrap_or(spec.foreground);
        let mut bg = style.bg.and_then(|color| color.resolve(&spec.palette));
        if style.inverse {
            (fg, bg) = (bg.unwrap_or(spec.inverse_background), Some(fg));
        }
        if style.dim {
            fg = fg.opacity(DIM_OPACITY);
            bg = bg.map(|color| color.opacity(DIM_OPACITY));
        }
        let mut font = font.clone();
        if style.bold {
            font.weight = FontWeight::SEMIBOLD;
        }
        if style.italic {
            font.style = FontStyle::Italic;
        }
        TextRun {
            len: self.len,
            font,
            color: fg,
            background_color: bg,
            underline: style.underline.then(|| UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            strikethrough: None,
        }
    }
}

struct ParsedRow {
    text: SharedString,
    spans: Vec<Span>,
    uniform_bg: Option<AnsiColor>,
}

impl ParsedRow {
    fn parse(raw: &str) -> Self {
        let mut text = String::new();
        let mut spans = Vec::new();
        let mut style = Style::default();
        let mut start = 0;
        let mut input = raw.chars();
        while let Some(ch) = input.next() {
            let sgr = match ch {
                '\x1b' => match input.next() {
                    Some('[') => read_csi(&mut input),
                    Some(']' | '_' | 'P' | '^' | 'X') => {
                        skip_control_string(&mut input);
                        None
                    }
                    Some('\x20'..='\x2f') => {
                        while matches!(input.next(), Some('\x20'..='\x2f')) {}
                        None
                    }
                    _ => None,
                },
                '\u{009b}' => read_csi(&mut input),
                '\u{0090}' | '\u{0098}' | '\u{009d}' | '\u{009e}' | '\u{009f}' => {
                    skip_control_string(&mut input);
                    None
                }
                '\t' => {
                    text.push_str("    ");
                    None
                }
                ch if !ch.is_control() => {
                    text.push(ch);
                    None
                }
                _ => None,
            };
            if let Some(params) = sgr {
                append_span(&mut spans, text.len() - start, style);
                start = text.len();
                update_style(&mut style, params);
            }
        }
        append_span(&mut spans, text.len() - start, style);
        let uniform_bg = spans
            .first()
            .and_then(|first| first.style.bg)
            .filter(|bg| spans.iter().all(|span| span.style.bg == Some(*bg)));
        Self {
            text: text.into(),
            spans,
            uniform_bg,
        }
    }
}

fn append_span(spans: &mut Vec<Span>, len: usize, style: Style) {
    if len == 0 {
        return;
    }
    if let Some(last) = spans.last_mut().filter(|last| last.style == style) {
        last.len += len;
    } else {
        spans.push(Span { len, style });
    }
}

/// Skip control payloads: Pi emits APC cursor markers and OSC 8 links, neither
/// of which contributes visible text or input behavior to this component.
fn skip_control_string(input: &mut Chars<'_>) {
    let mut escape = false;
    for ch in input {
        if ch == '\x07' || ch == '\u{009c}' || (escape && ch == '\\') {
            break;
        }
        escape = ch == '\x1b';
    }
}

fn read_csi<'a>(input: &mut Chars<'a>) -> Option<&'a str> {
    let rest = input.as_str();
    let mut len = 0;
    let mut sgr_params = true;
    for ch in input {
        match ch {
            'm' if sgr_params => return Some(&rest[..len]),
            '\x40'..='\x7e' => return None,
            '0'..='9' | ';' | ':' => {}
            _ => sgr_params = false,
        }
        len += ch.len_utf8();
    }
    None
}

fn update_style(style: &mut Style, params: &str) {
    let mut params = params
        .split([';', ':'])
        .filter(|value| !value.is_empty())
        .map(|value| value.parse::<u16>().unwrap_or(u16::MAX))
        .peekable();
    if params.peek().is_none() {
        *style = Style::default();
    }
    while let Some(code) = params.next() {
        match code {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underline = true,
            7 => style.inverse = true,
            22 => {
                style.bold = false;
                style.dim = false;
            }
            23 => style.italic = false,
            24 => style.underline = false,
            27 => style.inverse = false,
            30..=37 => style.fg = AnsiColor::indexed(code - 30),
            90..=97 => style.fg = AnsiColor::indexed(code - 90 + 8),
            40..=47 => style.bg = AnsiColor::indexed(code - 40),
            100..=107 => style.bg = AnsiColor::indexed(code - 100 + 8),
            39 => style.fg = None,
            49 => style.bg = None,
            38 | 48 => {
                if let Some(color) = read_extended_color(&mut params) {
                    if code == 38 {
                        style.fg = Some(color);
                    } else {
                        style.bg = Some(color);
                    }
                }
            }
            _ => {}
        }
    }
}

fn read_extended_color(params: &mut impl Iterator<Item = u16>) -> Option<AnsiColor> {
    match params.next()? {
        5 => AnsiColor::indexed(params.next()?),
        2 => {
            let r = u32::from(params.next()?.min(255));
            let g = u32::from(params.next()?.min(255));
            let b = u32::from(params.next()?.min(255));
            Some(AnsiColor::Rgb((r << 16) | (g << 8) | b))
        }
        _ => None,
    }
}

#[derive(Default)]
struct RowCache {
    rows: HashMap<Rc<str>, Rc<ParsedRow>>,
    inserted: VecDeque<(Rc<str>, usize)>,
    bytes: usize,
}

impl RowCache {
    fn get(&mut self, raw: &str) -> Rc<ParsedRow> {
        if let Some(row) = self.rows.get(raw) {
            return Rc::clone(row);
        }
        let row = Rc::new(ParsedRow::parse(raw));
        let cost = raw.len()
            + row.text.len()
            + row.spans.capacity() * size_of::<Span>()
            + size_of::<ParsedRow>();
        // Bound both the number of short strings and the memory taken by huge rows.
        if cost <= MAX_CACHED_BYTES {
            while self.rows.len() >= MAX_CACHED_ROWS || self.bytes + cost > MAX_CACHED_BYTES {
                let (old, cost) = self
                    .inserted
                    .pop_front()
                    .expect("cached rows have FIFO keys");
                self.rows.remove(&old);
                self.bytes -= cost;
            }
            let raw = Rc::<str>::from(raw);
            self.rows.insert(Rc::clone(&raw), Rc::clone(&row));
            self.inserted.push_back((raw, cost));
            self.bytes += cost;
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_visible_utf8_and_tabs_without_control_payloads() {
        let row = ParsedRow::parse(
            "世\t\x1b]8;;https://example.test\x1b\\🙂\x1b]8;;\x07\x1b_cursor\x1b\\\u{009b}2K!\n\x1b]unterminated",
        );
        assert_eq!(&*row.text, "世    🙂!");
        assert_eq!(row.spans.len(), 1);
        assert_eq!(row.spans[0].len, "世    🙂!".len());
        assert!(ParsedRow::parse("\x1b[0m").text.is_empty());
    }

    #[test]
    fn applies_terminal_palette_cube_truecolor_and_style_resets() {
        let row =
            ParsedRow::parse("\x1b[31;48;5;22;1;2;3;4;7m世\x1b[22;23;24;27;38:2::7:8:9m!\x1b[m?");
        assert_eq!(&*row.text, "世!?");
        assert_eq!(row.uniform_bg, None);
        assert_eq!(row.spans[0].len, "世".len());
        assert_eq!(
            row.spans[0].style,
            Style {
                fg: Some(AnsiColor::Indexed(1)),
                bg: Some(AnsiColor::Rgb(0x005f00)),
                bold: true,
                italic: true,
                underline: true,
                dim: true,
                inverse: true,
            }
        );
        assert_eq!(
            row.spans[1].style,
            Style {
                fg: Some(AnsiColor::Rgb(0x070809)),
                bg: Some(AnsiColor::Rgb(0x005f00)),
                ..Style::default()
            }
        );
        assert_eq!(row.spans[2].style, Style::default());
        assert_eq!(AnsiColor::indexed(244), Some(AnsiColor::Rgb(0x808080)));
        assert_eq!(AnsiColor::indexed(256), None);
    }

    #[test]
    fn extends_only_backgrounds_covering_the_entire_row() {
        let (text, background) = inspect("\x1b[44mx\x1b[91my\x1b[49m".into());
        assert_eq!(&*text, "xy");
        assert_eq!(background, Some(AnsiColor::Indexed(4)));
        let (_, background) = inspect("\x1b[44mx\x1b[49my".into());
        assert_eq!(background, None);
    }

    #[test]
    fn reuses_exact_rows_but_evicts_when_the_cache_fills() {
        let mut cache = RowCache::default();
        let first = cache.get("item");
        assert!(Rc::ptr_eq(&first, &cache.get("item")));
        for index in 0..MAX_CACHED_ROWS {
            cache.get(&format!("row {index}"));
        }
        assert!(!Rc::ptr_eq(&first, &cache.get("item")));
        assert_eq!(cache.rows.len(), MAX_CACHED_ROWS);
    }

    #[test]
    fn displays_rows_too_large_to_keep_without_displacing_cached_rows() {
        let mut cache = RowCache::default();
        let first = cache.get("item");
        let long = "x".repeat(MAX_CACHED_BYTES / 2);
        assert_eq!(&*cache.get(&long).text, long.as_str());
        assert!(Rc::ptr_eq(&first, &cache.get("item")));
        assert!(!cache.rows.contains_key(long.as_str()));
    }
}
