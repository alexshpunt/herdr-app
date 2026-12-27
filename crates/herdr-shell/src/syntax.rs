// HERDR: built-in pure-Rust syntax highlighting for script editors, adapted from Base's showcase.
use std::{
    collections::HashMap,
    num::NonZeroUsize,
    ops::Range,
    sync::{Arc, LazyLock},
};

use gpui::{Context, HighlightStyle, SharedString, Window};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use syntect::{
    easy::HighlightLines,
    highlighting::{Color, FontStyle, StyleModifier, ThemeItem, ThemeSet},
    parsing::{
        ParseState, Scope, ScopeStack, SyntaxDefinition, SyntaxReference, SyntaxSet,
        SyntaxSetBuilder,
    },
    util::LinesWithEndings,
};

/// Loading the default syntax definitions deserializes a few megabytes, so share
/// one set across every highlighter instance.
static SYNTAX_SET: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

/// A small, WASM-compatible example adapter for Base's parser-independent
/// highlighting API. Syntect identifies scopes; the application-owned resolver
/// supplies all colors and font styles.
pub(crate) struct SyntectHighlighter {
    language: SharedString,
    syntax: &'static SyntaxReference,
    /// Non-overlapping highlights, ordered by start offset.
    highlights: Vec<(Range<usize>, &'static str)>,
    fold_ranges: Vec<FoldRange>,
    /// Scope ids are cheap to compare but expensive to stringify, so remember
    /// the semantic name each one maps to.
    semantic_names: HashMap<Scope, Option<&'static str>>,
}

const MAX_TOKENS_PER_LINE: usize = 8192;

impl SyntectHighlighter {
    pub(crate) fn new(language: &str) -> Option<Self> {
        let syntax = find_syntax(language)?;

        Some(Self {
            language: language.to_owned().into(),
            syntax,
            highlights: Vec::new(),
            fold_ranges: Vec::new(),
            semantic_names: HashMap::new(),
        })
    }

    fn push_highlight(&mut self, range: Range<usize>, scopes: &ScopeStack) {
        if range.is_empty() {
            return;
        }

        let markdown = self.syntax.name == "Markdown";
        let mut names = scopes.scopes.iter().rev().filter_map(|scope| {
            *self
                .semantic_names
                .entry(*scope)
                .or_insert_with(|| semantic_name(*scope, markdown))
        });
        let mut name = names.next();
        // URL escapes and separators have their own nested scopes.
        if markdown && name != Some("link") && names.any(|outer| outer == "link") {
            name = Some("link");
        }
        if let Some(name) = name {
            // Syntect splits a Markdown URL at each path separator.
            if name == "link"
                && let Some((previous, "link")) = self.highlights.last_mut()
                && previous.end == range.start
            {
                previous.end = range.end;
            } else {
                self.highlights.push((range, name));
            }
        }
    }

    fn reparse(&mut self, text: &str) {
        let mut parser = ParseState::new(self.syntax);
        let mut lines = Vec::new();
        let mut base = 0;
        self.highlights.clear();

        let limit = NonZeroUsize::new(MAX_TOKENS_PER_LINE);
        for line in LinesWithEndings::from(text) {
            if let Ok(parsed) = parser.parse_line_with_limit(line, &SYNTAX_SET, limit) {
                // Corrections are one-based since the last reset. Later replays win.
                for (number, ops) in parsed.replayed {
                    if let Some(index) = number.checked_sub(1)
                        && let Some((_, previous)) = lines.get_mut(base + index)
                    {
                        *previous = Some(ops);
                    }
                }
                lines.push((line.len(), Some(parsed.ops)));
            } else {
                lines.push((line.len(), None));
                parser = ParseState::new(self.syntax);
                base = lines.len();
            }
        }

        let mut scopes = ScopeStack::new();
        let mut offset = 0;
        for (len, ops) in lines {
            if let Some(ops) = ops {
                let mut cursor = 0;
                for (index, operation) in ops {
                    self.push_highlight(offset + cursor..offset + index, &scopes);
                    let _ = scopes.apply(&operation);
                    cursor = index;
                }
                self.push_highlight(offset + cursor..offset + len, &scopes);
            } else {
                scopes = ScopeStack::new();
            }
            offset += len;
        }
    }
}

type CodeHighlighter =
    dyn Fn(&gpui_base::text::CodeBlock) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync;

// Stable Arcs let TextView retain cached highlights across view re-renders.
static DARK_CODE: LazyLock<Arc<CodeHighlighter>> =
    LazyLock::new(|| Arc::new(|block| highlight_code(block, true)));
static LIGHT_CODE: LazyLock<Arc<CodeHighlighter>> =
    LazyLock::new(|| Arc::new(|block| highlight_code(block, false)));
static CODE_THEMES: LazyLock<ThemeSet> = LazyLock::new(|| {
    let mut themes = ThemeSet::load_defaults();
    // In the TS and TSX grammars declaration keywords are storage scopes.
    // Give them a distinct, readable accent on the raised code surface.
    let scope = concat!(
        "source.ts storage.type.ts, source.ts storage.type.interface.ts, ",
        "source.tsx storage.type.tsx, source.tsx storage.type.interface.tsx, ",
        "source.ts keyword.control, source.tsx keyword.control",
    )
    .parse::<syntect::highlighting::ScopeSelectors>()
    .expect("static declaration keyword scopes");
    for (name, [r, g, b]) in [
        ("base16-ocean.dark", [0xd9, 0xb8, 0xff]),
        ("InspiredGitHub", [0x70, 0x2f, 0x8a]),
    ] {
        themes
            .themes
            .get_mut(name)
            .expect("bundled code theme")
            .scopes
            .insert(
                0,
                ThemeItem {
                    scope: scope.clone(),
                    style: StyleModifier {
                        foreground: Some(Color { r, g, b, a: 255 }),
                        font_style: Some(FontStyle::BOLD),
                        ..Default::default()
                    },
                },
            );
    }
    themes
});
static REPLY_SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

static POWERSHELL_REPLY_SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(|| {
    // The pure-Rust bundle lacks PowerShell. Our grammar is self-contained;
    // adding it to that bundle would eagerly unpack and relink every language.
    let mut set = SyntaxSetBuilder::new();
    set.add(
        SyntaxDefinition::load_from_str(
            include_str!("syntax/powershell.sublime-syntax"),
            true,
            Some("PowerShell"),
        )
        .expect("bundled PowerShell syntax is valid"),
    );
    set.build()
});

pub(crate) fn code_highlighter(dark: bool) -> Arc<CodeHighlighter> {
    if dark {
        DARK_CODE.clone()
    } else {
        LIGHT_CODE.clone()
    }
}

fn highlight_code(
    block: &gpui_base::text::CodeBlock,
    dark: bool,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let language = block.lang().unwrap_or_default();
    let Some((set, syntax)) = find_reply_syntax(&language) else {
        return Vec::new();
    };
    let theme_name = if dark {
        "base16-ocean.dark"
    } else {
        "InspiredGitHub"
    };
    let theme = &CODE_THEMES.themes[theme_name];
    let mut highlighter = HighlightLines::new(syntax, theme);
    let text = block.code();
    let mut offset = 0;
    let mut result = Vec::new();
    for line in LinesWithEndings::from(&text) {
        if let Ok(spans) = highlighter.highlight_line(line, set) {
            for (style, span) in spans {
                let end = offset + span.len();
                let color = style.foreground;
                let rgba = u32::from_be_bytes([color.r, color.g, color.b, color.a]);
                result.push((
                    offset..end,
                    HighlightStyle {
                        color: Some(gpui::rgba(rgba).into()),
                        font_weight: style
                            .font_style
                            .contains(FontStyle::BOLD)
                            .then_some(gpui::FontWeight::BOLD),
                        ..Default::default()
                    },
                ));
                offset = end;
            }
        } else {
            offset += line.len();
        }
    }
    result
}

fn find_reply_syntax(language: &str) -> Option<(&'static SyntaxSet, &'static SyntaxReference)> {
    let language = language
        .split_ascii_whitespace()
        .next()?
        .to_ascii_lowercase();
    let token = match language.as_str() {
        "typescript" | "ts" | "mts" | "cts" => "ts",
        "typescriptreact" | "tsx" => "tsx",
        "js" | "javascript" | "mjs" | "cjs" => "js",
        "sh" | "shell" | "bash" | "zsh" => "sh",
        "pwsh" | "ps" | "ps1" | "psm1" | "psd1" | "powershell" => "ps1",
        "mkd" | "md" | "markdown" => "md",
        "yaml" | "yml" => "yaml",
        "patch" | "diff" => "diff",
        other => other,
    };
    let set = if token == "ps1" {
        &*POWERSHELL_REPLY_SYNTAXES
    } else {
        &*REPLY_SYNTAXES
    };
    set.find_syntax_by_token(token).map(|syntax| (set, syntax))
}

fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    SYNTAX_SET
        .find_syntax_by_token(language)
        .or_else(|| SYNTAX_SET.find_syntax_by_extension(language))
}

impl InputHighlighter for SyntectHighlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        // `syntect` has no incremental mode, so the whole document is reparsed.
        // Read the rope once and reuse that string for folding too.
        let text = text.to_string();
        self.reparse(&text);
        self.fold_ranges = if folding {
            brace_fold_ranges(&text)
        } else {
            Vec::new()
        };
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        resolve_styles(&self.highlights, range, resolver)
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        self.fold_ranges.clone()
    }

    fn fold_ranges_for_edit(&self, _: Range<usize>, _: &Rope) -> Vec<FoldRange> {
        self.fold_ranges.clone()
    }
}

/// Turn the highlights overlapping `range` into gap-free style runs.
///
/// `highlights` is ordered and non-overlapping, so the first candidate is found
/// by binary search instead of scanning the whole document on every frame.
fn resolve_styles(
    highlights: &[(Range<usize>, &'static str)],
    range: &Range<usize>,
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let first = highlights.partition_point(|(highlight, _)| highlight.end <= range.start);
    let mut runs = Vec::new();
    let mut cursor = range.start;

    for (highlight_range, name) in &highlights[first..] {
        if highlight_range.start >= range.end {
            break;
        }

        let start = highlight_range.start.max(range.start);
        let end = highlight_range.end.min(range.end);
        if start >= end || end <= cursor {
            continue;
        }
        if cursor < start {
            runs.push((cursor..start, HighlightStyle::default()));
        }
        runs.push((start..end, resolver.style(name).unwrap_or_default()));
        cursor = end;
    }

    if cursor < range.end {
        runs.push((cursor..range.end, HighlightStyle::default()));
    }
    runs
}

fn semantic_name(scope: Scope, markdown: bool) -> Option<&'static str> {
    let scope = scope.build_string();
    // Other grammars, including reStructuredText, use the same markup prefixes.
    if markdown && let Some(name) = markup_name(&scope) {
        return Some(name);
    }
    let name = if scope.starts_with("comment") {
        "comment"
    } else if scope.starts_with("constant.character.escape") {
        "string.escape"
    } else if scope.starts_with("string") {
        "string"
    } else if scope.starts_with("constant.numeric") {
        "number"
    } else if scope.starts_with("constant.language.boolean") {
        "boolean"
    } else if scope.starts_with("keyword.operator") {
        "operator"
    } else if scope.starts_with("keyword") || scope.starts_with("storage") {
        "keyword"
    } else if scope.starts_with("entity.name.function") || scope.starts_with("support.function") {
        "function"
    } else if scope.starts_with("entity.name.type")
        || scope.starts_with("entity.name.class")
        || scope.starts_with("support.type")
    {
        "type"
    } else if scope.starts_with("variable") {
        "variable"
    } else if scope.starts_with("constant") {
        "constant"
    } else if scope.starts_with("punctuation") {
        "punctuation"
    } else {
        return None;
    };
    Some(name)
}

/// HERDR: Markdown's scopes, so a Markdown editor shows its structure. A marker
/// (`#`, `**`, a list bullet) takes its construct's name rather than
/// `punctuation`, the way VS Code colors it. Lists and links name only their
/// marker and URL: the list item's own text stays plain.
fn markup_name(scope: &str) -> Option<&'static str> {
    const NAMES: &[(&[&str], &str)] = &[
        (
            &["markup.heading", "punctuation.definition.heading"],
            "heading",
        ),
        (&["markup.bold", "punctuation.definition.bold"], "strong"),
        (
            &["markup.italic", "punctuation.definition.italic"],
            "emphasis",
        ),
        (&["markup.raw", "punctuation.definition.raw"], "code"),
        (
            &["markup.quote", "punctuation.definition.blockquote"],
            "quote",
        ),
        (
            &[
                "markup.list.numbered.bullet",
                "markup.list.unnumbered.bullet",
                "punctuation.definition.list_item",
            ],
            "list",
        ),
        (
            &[
                "markup.underline.link",
                "punctuation.separator.path.markdown",
            ],
            "link",
        ),
    ];
    NAMES
        .iter()
        .find(|(prefixes, _)| prefixes.iter().any(|prefix| scope.starts_with(prefix)))
        .map(|(_, name)| *name)
}

/// HERDR: a Markdown name a mod gave no color takes the color of a code name,
/// so a mod that themes `keyword`, `string` and `comment` themes Markdown too.
fn markup_fallback(root: &str) -> Option<&'static str> {
    Some(match root {
        "heading" | "strong" | "list" => "keyword",
        "code" => "string",
        "quote" => "comment",
        "link" => "function",
        _ => return None,
    })
}

fn brace_fold_ranges(text: &str) -> Vec<FoldRange> {
    let mut starts = Vec::new();
    let mut ranges = Vec::new();

    for (line_number, line) in text.lines().enumerate() {
        let mut chars = line.chars().peekable();
        let mut quoted = false;
        let mut escaped = false;
        while let Some(character) = chars.next() {
            if !quoted && character == '/' && chars.peek() == Some(&'/') {
                break;
            }
            if character == '"' && !escaped {
                quoted = !quoted;
            } else if !quoted && character == '{' {
                starts.push(line_number);
            } else if !quoted && character == '}' {
                if let Some(start_line) = starts.pop() {
                    if start_line < line_number {
                        ranges.push(FoldRange::new(start_line, line_number));
                    }
                }
            }
            escaped = quoted && character == '\\' && !escaped;
            if character != '\\' {
                escaped = false;
            }
        }
    }
    ranges
}

/// HERDR: semantic overrides fall back to readable, dark-editor defaults.
#[derive(Default)]
pub(crate) struct SyntaxStyles(pub std::collections::HashMap<String, gpui::Hsla>);

impl HighlightStyleResolver for SyntaxStyles {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let root = name.split('.').next()?;
        let fallback = markup_fallback(root);
        let color = self
            .0
            .get(name)
            .or_else(|| self.0.get(root))
            .or_else(|| fallback.and_then(|fallback| self.0.get(fallback)))
            .copied()
            .or_else(|| {
                let rgb = match fallback.unwrap_or(root) {
                    "comment" => 0x7f848e,
                    "string" => 0x98c379,
                    "number" => 0xd19a66,
                    "keyword" => 0xc678dd,
                    "boolean" | "constant" => 0xe5c07b,
                    "function" => 0x61afef,
                    "type" => 0xe5c07b,
                    "operator" => 0x56b6c2,
                    // Unclassified identifiers and punctuation follow the theme foreground.
                    _ => return None,
                };
                Some(gpui::rgb(rgb).into())
            });
        let font_weight = matches!(root, "heading" | "strong").then_some(gpui::FontWeight::BOLD);
        let font_style = (root == "emphasis").then_some(gpui::FontStyle::Italic);
        (color.is_some() || font_weight.is_some() || font_style.is_some()).then(|| HighlightStyle {
            color,
            font_weight,
            font_style,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_code_highlights_in_both_appearances_and_leaves_unknown_languages_plain() {
        let source = "def greet(name):\n    return \"Привет\"\n";
        let code = gpui_base::text::CodeBlock::from_code(source, Some("python"));
        let dark = code_highlighter(true)(&code);
        let light = code_highlighter(false)(&code);
        for runs in [&dark, &light] {
            assert!(!runs.is_empty());
            assert_eq!(runs.first().unwrap().0.start, 0);
            assert_eq!(runs.last().unwrap().0.end, source.len());
            assert!(runs.windows(2).all(|pair| pair[0].0.end == pair[1].0.start));
            assert!(
                runs.iter()
                    .all(|(range, _)| source.is_char_boundary(range.start)
                        && source.is_char_boundary(range.end))
            );
        }
        assert_ne!(dark[0].1.color, light[0].1.color);
        let unknown =
            gpui_base::text::CodeBlock::from_code(source, Some("unknown-language-example"));
        assert!(code_highlighter(true)(&unknown).is_empty());
    }

    #[test]
    fn reply_code_fences_highlight_common_languages_in_both_themes() {
        let cases = [
            (
                "typescript",
                "interface User { name: string }\nconst user: User = { name: \"Alex\" };\n",
                "interface",
            ),
            ("ts", "const value: number = 42;\n", "number"),
            (
                "tsx",
                "const App = () => <Button label=\"Run\">{42}</Button>;\n",
                "Button",
            ),
            ("js", "const value = \"example\";\n", "const"),
            ("json", "{\"enabled\": true, \"count\": 3}\n", "true"),
            ("yml", "enabled: true\nname: \"Example\"\n", "true"),
            ("toml", "[appearance]\nenabled = true\n", "true"),
            (
                "shell",
                "if [ -n \"$name\" ]; then\n  echo \"hello\"\nfi\n",
                "if",
            ),
            (
                "pwsh",
                "$name = \"World\"\nWrite-Output \"Hello $name\"\n",
                "$name",
            ),
            ("markdown", "# Heading\n\n**bold** and `code`\n", "Heading"),
            ("diff", "@@ -1 +1 @@\n-old\n+new\n", "+new"),
        ];

        for (language, source, sample) in cases {
            let code = gpui_base::text::CodeBlock::from_code(source, Some(language));
            let offset = source.find(sample).expect("sample occurs in its fixture");
            for dark in [false, true] {
                let runs = code_highlighter(dark)(&code);
                assert!(!runs.is_empty(), "missing grammar for {language}");
                assert_eq!(runs.first().unwrap().0.start, 0, "{language}");
                assert_eq!(runs.last().unwrap().0.end, source.len(), "{language}");
                assert!(
                    runs.windows(2).all(|pair| pair[0].0.end == pair[1].0.start),
                    "{language}"
                );
                let styled = runs
                    .iter()
                    .find(|(range, _)| range.contains(&offset))
                    .unwrap();
                assert!(
                    runs.iter().any(|(_, style)| style.color != styled.1.color),
                    "{language} (dark={dark}): the sample should have a different color from other tokens"
                );
            }
        }
        let source = "    let x = 1;\n";
        let code = gpui_base::text::CodeBlock::from_code(source, Some("unknown-reply-language"));
        assert!(code_highlighter(false)(&code).is_empty());
    }

    #[test]
    fn typescript_declaration_keywords_stand_out_from_plain_code() {
        let source = "interface User { name: string }\nconst user: User = { name: 'Alex' };\n";
        for language in ["ts", "tsx"] {
            let code = gpui_base::text::CodeBlock::from_code(source, Some(language));
            for (dark, color) in [(true, 0xd9b8ff), (false, 0x702f8a)] {
                let runs = code_highlighter(dark)(&code);
                let style = |token| {
                    let offset = source.find(token).unwrap();
                    runs.iter()
                        .find(|(range, _)| range.contains(&offset))
                        .unwrap()
                        .1
                };
                for token in ["interface", "const"] {
                    assert_eq!(
                        style(token).color,
                        Some(gpui::rgb(color).into()),
                        "{language} {token}, dark={dark}"
                    );
                    assert_eq!(style(token).font_weight, Some(gpui::FontWeight::BOLD));
                }
                assert_ne!(style("const").color, style("User").color);
                assert_ne!(style("const").color, style("Alex").color);
            }
        }
    }

    #[test]
    fn resolved_styles_cover_the_requested_range_without_gaps() {
        let runs = resolve_styles(
            &[(2..4, "keyword"), (6..8, "string")],
            &(0..10),
            &SyntaxStyles::default(),
        );
        let ranges: Vec<_> = runs.into_iter().map(|(range, _)| range).collect();
        assert_eq!(ranges, vec![0..2, 2..4, 4..6, 6..8, 8..10]);
    }

    #[test]
    fn semantic_overrides_and_nested_names_resolve() {
        let color = gpui::rgb(0xc678dd).into();
        let styles = SyntaxStyles(HashMap::from([("string".into(), color)]));
        assert_eq!(styles.style("string.escape").unwrap().color, Some(color));
        assert!(styles.style("keyword").is_some());
        assert!(find_syntax("rust").is_some());
        assert!(find_syntax("rs").is_some());
        assert!(find_syntax("unknown-language").is_none());
    }

    fn highlight_names<'a>(language: &str, text: &'a str) -> Vec<(&'a str, &'static str)> {
        let mut highlighter = SyntectHighlighter::new(language).unwrap();
        highlighter.reparse(text);
        highlighter
            .highlights
            .into_iter()
            .map(|(range, name)| (text[range].trim(), name))
            .filter(|(text, _)| !text.is_empty())
            .collect()
    }

    #[test]
    fn js_highlighter_does_not_hang_on_arrow_function_near_stack_limit() {
        let text = format!("{}\n() => 1;\n{}", "{".repeat(94), "}".repeat(94));
        let mut highlighter = SyntectHighlighter::new("js").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            highlighter.reparse(&text);
            highlighter.reparse("const answer = 42;");
            tx.send(highlighter.highlights).unwrap();
        });
        let highlights = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
        assert!(highlights.contains(&(15..17, "number")));
    }

    #[test]
    fn over_budget_line_is_plain_and_next_line_starts_fresh() {
        let text = format!(
            "/*\n*/{}\nconst answer = 42;",
            ";".repeat(MAX_TOKENS_PER_LINE)
        );
        let mut expected = highlight_names("js", "/*\n");
        expected.extend(highlight_names("js", "const answer = 42;"));
        assert_eq!(highlight_names("js", &text), expected);
    }

    #[test]
    fn normal_code_keeps_its_highlights() {
        for (language, text, keyword) in [
            ("js", "const answer = 42;", "const"),
            ("rs", "let answer = 42;", "let"),
        ] {
            let names = highlight_names(language, text);
            assert!(names.contains(&(keyword, "keyword")), "{names:?}");
            assert!(names.contains(&("42", "number")), "{names:?}");
        }
    }

    #[test]
    fn markdown_quote_ends_after_unmatched_backtick() {
        let text = "> a stray ` backtick\n\nplain text\n";
        let mut highlighter = SyntectHighlighter::new("md").unwrap();
        highlighter.reparse(text);
        let plain = text.find("plain text").unwrap();
        assert!(
            highlighter
                .highlights
                .iter()
                .all(|(range, _)| range.end <= plain),
            "{:?}",
            highlighter.highlights
        );
    }

    #[test]
    fn markdown_links_include_url_escapes() {
        for url in [
            "https://example.org/a%20b",
            "https://example.org/a/b?q=a%20b",
        ] {
            let text = format!("[x]({url})");
            let names = highlight_names("md", &text);
            assert!(names.contains(&(url, "link")), "{names:?}");
        }
    }

    #[test]
    fn markdown_shows_its_structure() {
        let text =
            "# Title\n\n- item with `code` and **bold** and *it*\n\n> quote\n\n[x](http://x)\n";
        let names = highlight_names("markdown", text);
        assert_eq!(highlight_names("md", text), names);
        for expected in [
            ("#", "heading"),
            ("Title", "heading"),
            ("-", "list"),
            ("`", "code"),
            ("code", "code"),
            ("**", "strong"),
            ("bold", "strong"),
            ("it", "emphasis"),
            ("quote", "quote"),
            ("http://x", "link"),
        ] {
            assert!(names.contains(&expected), "{expected:?} not in {names:?}");
        }
        assert!(!names.iter().any(|(text, _)| text.contains("item with")));
    }

    #[test]
    fn restructuredtext_keeps_its_existing_syntax() {
        let names = highlight_names("rst", "**strong** and *emphasis* and ``literal``.\n");
        assert!(names.contains(&("**", "punctuation")), "{names:?}");
        assert!(
            !names
                .iter()
                .any(|(text, _)| matches!(*text, "strong" | "emphasis" | "literal")),
            "{names:?}"
        );
    }

    #[test]
    fn markdown_names_follow_code_colors_and_set_weight() {
        let keyword = gpui::rgb(0x112233).into();
        let heading = gpui::rgb(0x445566).into();
        let styles = SyntaxStyles(HashMap::from([("keyword".into(), keyword)]));
        let style = styles.style("heading").unwrap();
        assert_eq!(style.color, Some(keyword));
        assert_eq!(style.font_weight, Some(gpui::FontWeight::BOLD));
        assert_eq!(
            styles.style("emphasis").unwrap().font_style,
            Some(gpui::FontStyle::Italic)
        );
        assert!(styles.style("code").unwrap().color.is_some());

        let styles = SyntaxStyles(HashMap::from([
            ("keyword".into(), keyword),
            ("heading".into(), heading),
        ]));
        assert_eq!(styles.style("heading").unwrap().color, Some(heading));
    }
}
