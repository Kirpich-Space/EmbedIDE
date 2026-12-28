//! Regression tests for EmbedIDE 0.3.0 editor, auto-pairs, completion, and lexer fixes.
use embedide_editor::{
    completion::{
        expand_snippet, language_candidates, rank, replacement_start, Candidate, CandidateSource,
    },
    syntax::{highlight_line, highlight_line_in, Highlight, Language, LineState},
    vim::Key,
    Editor,
};
use std::path::Path;

fn feed_keys(editor: &mut Editor, keys: &[Key]) {
    for k in keys {
        editor.feed(k.clone()).expect("key feed succeeds");
    }
}

fn feed_str(editor: &mut Editor, s: &str) {
    for ch in s.chars() {
        editor.feed(Key::Char(ch)).expect("char feed succeeds");
    }
}

fn has_span(lang: Language, line: &str, text: &str, expected: Highlight) -> bool {
    let mut spans = Vec::new();
    highlight_line(lang, line, &LineState::Normal, &mut spans);
    spans
        .iter()
        .any(|s| &line[s.range.clone()] == text && s.kind == expected)
}

fn text_of(ed: &Editor) -> String {
    let buf = ed.state().buffer();
    buf.slice(0..buf.byte_len()).expect("slice succeeds")
}

#[test]
fn visual_downward_indent_and_dedent_utf8_never_fail() {
    let mut ed = Editor::new("    привет мир\n    вторая\nя".into());
    feed_keys(&mut ed, &[Key::Char('V'), Key::Char('j'), Key::Char('j')]);
    ed.feed(Key::BackTab).expect("dedent succeeds");
    assert_eq!(text_of(&ed), "привет мир\nвторая\nя");
    ed.feed(Key::Char('V')).unwrap();
    ed.feed(Key::Char('j')).unwrap();
    ed.feed(Key::Char('>')).unwrap();
    assert!(text_of(&ed).starts_with("    привет мир"));
}

#[test]
fn dg_dgg_matching_bracket_find_char_join_and_visual_o() {
    let mut ed = Editor::new("one\ntwo\nthree\nfour".into());
    feed_str(&mut ed, "jj");
    feed_str(&mut ed, "dgg");
    assert_eq!(text_of(&ed), "four");

    let mut ed = Editor::new("a\nb\nc\nd".into());
    feed_str(&mut ed, "j");
    feed_str(&mut ed, "dG");
    assert_eq!(text_of(&ed), "a");

    let mut ed = Editor::new("fn foo(a, b) { return a; }".into());
    feed_str(&mut ed, "f(");
    assert_eq!(ed.state().cursor(), 6);
    feed_str(&mut ed, "%");
    assert_eq!(ed.state().cursor(), 11);

    let mut ed = Editor::new("alpha\n    beta".into());
    feed_str(&mut ed, "J");
    assert_eq!(text_of(&ed), "alpha beta");

    let mut ed = Editor::new("hello world".into());
    feed_str(&mut ed, "vll");
    let before = ed.state().selection().unwrap();
    feed_str(&mut ed, "o");
    let after = ed.state().selection().unwrap();
    assert_eq!(before.anchor, after.head);
    assert_eq!(before.head, after.anchor);
}

#[test]
fn cc_preserves_indent_and_diw_never_crosses_newline() {
    let mut ed = Editor::new("    alpha\n    beta".into());
    feed_str(&mut ed, "cc");
    assert_eq!(text_of(&ed), "    \n    beta");
    assert_eq!(ed.state().cursor(), 4);

    let mut ed = Editor::new("first\n\nsecond".into());
    feed_str(&mut ed, "j");
    feed_str(&mut ed, "diw");
    assert_eq!(text_of(&ed), "first\n\nsecond");

    // Visual single-char on an empty line must not consume `\n`.
    let before = text_of(&ed);
    feed_str(&mut ed, "vy");
    assert_eq!(text_of(&ed), before);
    assert!(ed.state().selection().is_none());
}

#[test]
fn auto_pairs_skip_over_smart_backspace_and_paste_normalization() {
    let mut ed = Editor::new(String::new());
    ed.set_indent(embedide_editor::indent::IndentStyle::default().with_auto_pairs(true));
    feed_str(&mut ed, "i(");
    assert_eq!(text_of(&ed), "()");
    assert_eq!(ed.state().cursor(), 1);
    // Skip over closing `)`.
    feed_str(&mut ed, ")");
    assert_eq!(text_of(&ed), "()");
    assert_eq!(ed.state().cursor(), 2);
    // Re-enter pair and smart-backspace both halves.
    feed_str(&mut ed, "[");
    assert_eq!(text_of(&ed), "()[]");
    ed.feed(Key::Backspace).unwrap();
    assert_eq!(text_of(&ed), "()");

    // Bracketed paste strips `\0`/`\x1b` and normalizes bare `\r` to LF.
    ed.feed(Key::Text("a\0b\rc\x1bd".into())).unwrap();
    assert_eq!(text_of(&ed), "()ab\ncd");
}

#[test]
fn languages_detection_and_lexer_fixes() {
    assert_eq!(
        Language::detect(Some(Path::new("main.go")), ""),
        Language::Go
    );
    assert_eq!(
        Language::detect(Some(Path::new("Makefile")), ""),
        Language::Makefile
    );
    assert_eq!(
        Language::detect(Some(Path::new("linker.ld")), ""),
        Language::LinkerScript
    );
    assert_eq!(
        Language::detect(Some(Path::new("MAIN.CPP")), ""),
        Language::Cpp
    );
    assert_eq!(
        Language::detect(Some(Path::new("boot.inc")), ""),
        Language::Asm
    );

    // Go keyword & builtin
    assert!(has_span(
        Language::Go,
        "func main() { nil }",
        "func",
        Highlight::Keyword
    ));
    assert!(has_span(
        Language::Go,
        "func main() { nil }",
        "nil",
        Highlight::Constant
    ));

    // Makefile target, variable, recipe
    assert!(has_span(
        Language::Makefile,
        "all: main.o",
        "all",
        Highlight::Function
    ));
    assert!(has_span(
        Language::Makefile,
        "\t$(CC) -c $<",
        "$(CC)",
        Highlight::Variable
    ));

    // Rust raw identifier & attribute with inner string containing `]`
    let mut rs_spans = Vec::new();
    highlight_line(
        Language::Rust,
        "let r#match = 0.abs();",
        &LineState::Normal,
        &mut rs_spans,
    );
    assert!(!rs_spans
        .iter()
        .any(|s| s.kind == Highlight::Keyword && s.range.start >= 6));
    assert!(rs_spans
        .iter()
        .any(|s| s.kind == Highlight::Number && &"let r#match = 0.abs();"[s.range.clone()] == "0"));

    // C++11 multiline raw string
    let mut cpp_spans = Vec::new();
    let end = highlight_line(
        Language::Cpp,
        "auto s = R\"TAG(hello \"world",
        &LineState::Normal,
        &mut cpp_spans,
    );
    assert!(matches!(end, LineState::CppRawStr(_)));
    let end2 = highlight_line(Language::Cpp, "line2)TAG\";", &end, &mut cpp_spans);
    assert_eq!(end2, LineState::Normal);

    // Fortran fixed-form `C` comment & `1.0d-3` & `1.eq.2`
    assert!(has_span(
        Language::Fortran,
        "C comment line",
        "C comment line",
        Highlight::Comment
    ));
    assert!(has_span(
        Language::Fortran,
        "x = 1.0d-3",
        "1.0d-3",
        Highlight::Number
    ));
    assert!(has_span(
        Language::Fortran,
        "if (1.eq.2)",
        "1",
        Highlight::Number
    ));
    assert!(has_span(
        Language::Fortran,
        "if (1.eq.2)",
        ".eq.",
        Highlight::Operator
    ));

    // Zig mid-line multiline string
    assert!(has_span(
        Language::Zig,
        "const s = \\\\hello",
        "\\\\hello",
        Highlight::String
    ));

    // Python 4 closing triple quotes
    let mut py_spans = Vec::new();
    let py_end = highlight_line(
        Language::Python,
        "s = \"\"\"text\"\"\"\"",
        &LineState::Normal,
        &mut py_spans,
    );
    assert_eq!(py_end, LineState::Normal);

    // R dotted identifiers (`data.frame` is a Type in R, `read.csv` is a Function)
    assert!(has_span(
        Language::R,
        "df <- data.frame(a=1)",
        "data.frame",
        Highlight::Type
    ));
    assert!(has_span(
        Language::R,
        "df <- read.csv('a.csv')",
        "read.csv",
        Highlight::Function
    ));

    // NASM string & directive
    let mut asm_spans = Vec::new();
    highlight_line_in(
        Language::Asm,
        Some(embedide_editor::asm::Dialect::Nasm),
        "global _start",
        &LineState::Normal,
        &mut asm_spans,
    );
    assert!(asm_spans.iter().any(|s| s.kind == Highlight::Preprocessor));

    // TOML nested array line must not become `[table]` Type
    let mut toml_spans = Vec::new();
    highlight_line(
        Language::Toml,
        "  [1, 2],",
        &LineState::Normal,
        &mut toml_spans,
    );
    assert!(!toml_spans.iter().any(|s| s.kind == Highlight::Type));
}

#[test]
fn completion_fuzzy_source_ranking_overlap_and_snippets() {
    let mut lsp_item = Candidate::simple("println_fmt", "function", "fn()", CandidateSource::Lsp);
    lsp_item.sort = "1".into();
    let buf_item = Candidate::word("println_buf");
    let ranked = rank(&[buf_item, lsp_item], "print", 10);
    assert_eq!(ranked[0], 1, "LSP item must outrank local buffer word");

    let zig_import = Candidate::simple("@import", "builtin", "", CandidateSource::Keyword);
    assert_eq!(replacement_start("@imp", 4, 1, &zig_import), 0);

    let cpp_vec = Candidate::simple("std::vector", "type", "", CandidateSource::Keyword);
    assert_eq!(replacement_start("std::vec", 8, 5, &cpp_vec), 0);

    let (expanded, cur) = expand_snippet("if (${1:cond}) {\n    $0\n}");
    assert_eq!(expanded, "if (cond) {\n    \n}");
    assert_eq!(cur, "if (cond) {\n    ".len());

    let go = language_candidates(Language::Go);
    assert!(go.iter().any(|c| c.label == "func"));
    assert!(go.iter().any(|c| c.is_snippet && c.label == "iferr"));
}
