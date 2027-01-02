//! Project frame and routing contracts using real editor documents.
#![cfg(feature = "tui")]
mod common;
use common::Fixture;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use embedide_terminal::tui::{
    layout::Frame,
    screen::{Screen, Theme},
    workspace::{Focus, Workspace},
};
use std::fs;
use unicode_width::UnicodeWidthStr;
fn key(app: &mut Workspace, code: KeyCode) {
    app.handle(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}
fn ctrl(app: &mut Workspace, ch: char) {
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char(ch),
        KeyModifiers::CONTROL,
    )));
}
fn text(app: &mut Workspace, text: &str) {
    for ch in text.chars() {
        key(app, KeyCode::Char(ch));
    }
}
fn frame_text(frame: &Frame) -> String {
    frame
        .rows
        .iter()
        .map(|r| r.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}
#[test]
fn workspace_starts_without_project_or_tool_execution_and_opens_explorer_selection() {
    let f = Fixture::new();
    f.write("a.c", "int main() {}");
    let mut app = Workspace::open(&f.0, 100, 28).unwrap();
    assert_eq!(app.focus(), Focus::Explorer);
    // The explorer lists the file, indented under its folder header.
    assert!(frame_text(&app.frame().unwrap()).contains("   a.c"));
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.focus(), Focus::Editor);
    assert_eq!(app.editor().state().buffer().contents(), "int main() {}");
    assert!(app.command("build").is_err());
    assert!(!app.is_closed());
}
#[test]
fn each_document_keeps_history_and_modified_state_and_quit_can_be_cancelled() {
    let f = Fixture::new();
    let first = f.write("a.c", "first");
    let second = f.write("b.c", "second");
    let mut app = Workspace::open(&f.0, 100, 28).unwrap();
    app.open_file(&first).unwrap();
    text(&mut app, "iA");
    key(&mut app, KeyCode::Esc);
    app.open_file(&second).unwrap();
    text(&mut app, "iB");
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.document_count(), 2);
    key(&mut app, KeyCode::F(10));
    assert_eq!(app.editor().state().buffer().contents(), "Afirst");
    text(&mut app, "u");
    assert_eq!(app.editor().state().buffer().contents(), "first");
    key(&mut app, KeyCode::F(10));
    assert_eq!(app.editor().state().buffer().contents(), "Bsecond");
    ctrl(&mut app, 'q');
    assert!(frame_text(&app.frame().unwrap()).contains("Discard ALL"));
    key(&mut app, KeyCode::Esc);
    assert!(!app.is_closed());
    ctrl(&mut app, 'w');
    key(&mut app, KeyCode::Char('n'));
    assert_eq!(app.document_count(), 2);
    ctrl(&mut app, 'w');
    key(&mut app, KeyCode::Char('y'));
    assert_eq!(app.document_count(), 1);
    assert_eq!(fs::read_to_string(second).unwrap(), "second");
}
#[test]
fn palette_receives_text_before_editor_and_normal_typing_never_starts_a_build() {
    let f = Fixture::new();
    let path = f.write("main.c", "source");
    let mut app = Workspace::open(&f.0, 90, 24).unwrap();
    app.open_file(&path).unwrap();
    text(&mut app, "ibuild flash debug");
    key(&mut app, KeyCode::Esc);
    assert_eq!(
        app.editor().state().buffer().contents(),
        "build flash debugsource"
    );
    ctrl(&mut app, 'k');
    text(&mut app, "show problems");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.focus(), Focus::Panel);
    assert!(frame_text(&app.frame().unwrap()).contains("Problems"));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.focus(), Focus::Editor);
}
#[test]
fn workspace_frames_are_cell_bounded_and_tiny_resize_never_panics() {
    let f = Fixture::new();
    let path = f.write("猫.c", "a\t猫e\u{301}👩‍💻");
    let mut app = Workspace::open(&f.0, 120, 30).unwrap();
    app.open_file(&path).unwrap();
    for (width, height) in [
        (0, 0),
        (1, 1),
        (2, 2),
        (10, 5),
        (30, 10),
        (80, 24),
        (120, 30),
        (65535, 65535),
    ] {
        app.handle(Event::Resize(width, height));
        for command in ["help", "explorer", "problems"] {
            app.command(command).unwrap();
            let frame = app.frame().unwrap();
            assert!(frame.rows.len() <= usize::from(height.min(256)));
            for row in &frame.rows {
                let text: String = row.runs.iter().map(|r| r.text.as_str()).collect();
                assert!(
                    UnicodeWidthStr::width(text.as_str())
                        <= usize::from(width.min(1024)).saturating_sub(1),
                    "{width} {height} {text:?}"
                );
                assert!(!text.contains('\x1b'));
            }
            if let Some((x, y)) = frame.cursor {
                assert!(x < width && y < height);
            }
        }
    }
}
#[test]
fn theme_change_invalidates_screen_once_and_identical_frames_produce_no_output() {
    let f = Fixture::new();
    let mut app = Workspace::open(&f.0, 100, 24).unwrap();
    let frame = app.frame().unwrap();
    let mut screen = Screen::default();
    let mut output = Vec::new();
    screen.draw(&frame, &mut output).unwrap();
    output.clear();
    assert!(!screen.draw(&frame, &mut output).unwrap());
    screen.set_theme(Theme::Light);
    assert!(screen.draw(&frame, &mut output).unwrap());
    assert!(!output.is_empty());
}
#[test]
fn flash_confirmation_cancel_never_executes_the_configured_backend() {
    let f = Fixture::new();
    let mut elf = [0; 64];
    elf[..4].copy_from_slice(b"\x7fELF");
    elf[5] = 1;
    elf[18] = 40;
    fs::write(f.path("firmware.elf"), elf).unwrap();
    f.write("embedide.json", r#"{"version":1,"native":{"targets":[{"name":"Fixture Board","chip":"RP2040","probe":"1234:5678:EXACT","artifact":"firmware.elf","compiler_target":"thumbv6m-none-eabi"}],"tools":{"probe-rs":"must-not-execute"}}}"#);
    let mut app = Workspace::open(&f.0, 100, 28).unwrap();
    app.command("flash").unwrap();
    let preview = frame_text(&app.frame().unwrap());
    assert!(preview.contains("probe-rs"));
    assert!(
        !preview.contains("must-not-execute"),
        "a project cannot choose the flashing program"
    );
    assert!(preview.contains("--verify"));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.notification(), "Cancelled");
    assert!(!app.tick());
}
#[cfg(unix)]
#[test]
fn editing_remains_live_during_background_build_and_diagnostics_jump_to_source() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let f = Fixture::new();
    let source = f.write("main.c", "one\ntwo\nthree");
    f.write(
        "Makefile",
        "all:\n\t@printf 'main.c:2:1: error: fixture diagnostic\\n'; sleep 0.2; exit 2\n",
    );
    let mut app = Workspace::open(&f.0, 100, 28).unwrap();
    app.open_file(&source).unwrap();
    app.command("build").unwrap();
    assert_eq!(app.focus(), Focus::Editor);
    text(&mut app, "iX");
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.editor().state().buffer().contents(), "Xone\ntwo\nthree");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) && !app.notification().contains("Finished:") {
        app.tick();
        thread::sleep(Duration::from_millis(10));
    }
    assert!(app.notification().contains("Some(2)"));
    app.command("problems").unwrap();
    assert!(frame_text(&app.frame().unwrap()).contains("fixture diagnostic"));
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.focus(), Focus::Editor);
    assert_eq!(app.editor().state().position().unwrap().line, 1);
    assert!(app.editor().state().is_modified());
}

#[test]
fn panels_work_without_the_alt_key_for_terminals_that_cannot_send_it() {
    // The FreeBSD console sends Alt+1 as a plain "1" (its keymap has no Alt prefix), so panels also answer to
    // the Normal-mode leader (Space) and Ctrl+] instead of Alt+digit and Alt+digit+Delete.
    let f = Fixture::new();
    f.write("a.c", "int main() {}");
    let mut app = Workspace::open(&f.0, 100, 28).unwrap();
    key(&mut app, KeyCode::Enter); // open a.c: editor focus, Normal mode
    assert_eq!(app.focus(), Focus::Editor);
    text(&mut app, " 1"); // Space 1: explorer
    assert_eq!(app.focus(), Focus::Explorer);
    ctrl(&mut app, ']'); // Ctrl+] moves focus on
    assert_ne!(app.focus(), Focus::Explorer);
    // back in the editor: Space 2 opens the AI panel, Space A hides it again
    for _ in 0..4 {
        if app.focus() == Focus::Editor {
            break;
        }
        ctrl(&mut app, ']');
    }
    assert_eq!(app.focus(), Focus::Editor);
    text(&mut app, " 2");
    assert_eq!(app.focus(), Focus::Assistant);
    ctrl(&mut app, ']');
    assert_eq!(app.focus(), Focus::Editor);
    text(&mut app, " A");
    assert!(
        !frame_text(&app.frame().unwrap()).contains("AI ·"),
        "the AI panel is hidden"
    );
    // and the explorer: Space E hides it
    text(&mut app, " E");
    assert!(!frame_text(&app.frame().unwrap()).contains("   a.c"));
    // the legacy-terminal encoding of Ctrl+] (0x1d) arrives as Ctrl+5
    text(&mut app, " 1");
    assert_eq!(app.focus(), Focus::Explorer);
    ctrl(&mut app, '5');
    assert_ne!(app.focus(), Focus::Explorer);
}

#[test]
fn goto_label_handles_utf8_prefix_and_reload_keeps_manifest_profile() {
    let f = Fixture::new();
    f.write(
        "embedide.toml",
        "schema = 1\n[project]\nname = \"demo\"\nlanguage = \"c\"\n[build]\nsystem = \"native\"\nsources = [\"src\"]\n[profiles.debug]\n[profiles.custom]\nflags = [\"-O2\"]\n",
    );
    std::fs::create_dir_all(f.0.join("src")).unwrap();
    f.write("src/main.c", "int main(void) { return 0; }\n");
    f.write("prog.s", "target:\n    nop\n; —target\n");
    let mut app = Workspace::open(&f.0, 100, 28).unwrap();
    // Opening a manifest project must not create `build/` on disk.
    assert!(!f.0.join("build").exists());
    app.command("profile:custom").unwrap();
    app.command("reload").unwrap();
    app.command("settings").unwrap();
    assert!(
        frame_text(&app.frame().unwrap()).contains("Profile: custom"),
        "reload must keep the selected embedide.toml profile"
    );
    // `:label` with cursor right after a multi-byte UTF-8 punctuation char (`—`) must not panic.
    app.open_file(&f.0.join("prog.s")).unwrap();
    text(&mut app, "3G$");
    text(&mut app, ":label");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.editor().state().position().unwrap().line, 0);
}

#[test]
fn v030_focus_skips_hidden_panels_tabs_stay_stable_and_qemu_confirms() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.0.join("src")).unwrap();
    f.write("src/a.c", "int alpha(void) { return 1; }\n");
    f.write("src/b.c", "int beta(void) { return 2; }\n");
    f.write(
        "embedide.toml",
        "schema = 1\n[project]\nname = \"demo\"\nlanguage = \"c\"\n[build]\nsystem = \"native\"\nsources = [\"src\"]\n[profiles.debug]\n[debug]\nmode = \"qemu\"\nqemu = \"qemu-system-arm\"\nqemu_args = [\"-machine\", \"lm3s6965evb\"]\nelf = \"fw.elf\"\n",
    );
    let mut app = Workspace::open(&f.0, 120, 32).unwrap();
    app.open_file(&f.0.join("src/a.c")).unwrap();
    app.open_file(&f.0.join("src/b.c")).unwrap();
    // Non-rotating tabs keep a.c before b.c even when b.c is active.
    let frame = app.frame().unwrap();
    let tab_row: String = frame.rows[0].runs.iter().map(|r| r.text.as_str()).collect();
    assert!(
        tab_row.find("a.c").unwrap() < tab_row.find("b.c").unwrap(),
        "tabs must not rotate: {tab_row}"
    );
    // Prev/next tab shortcuts work cleanly.
    app.command("prev_document").unwrap();
    assert_eq!(
        app.editor().state().path(),
        Some(f.0.join("src/a.c").as_path())
    );
    // Hiding explorer and assistant keeps F6 cycling strictly between visible panels.
    app.command("hide_explorer").unwrap();
    app.command("hide_assistant").unwrap();
    assert_eq!(app.focus(), Focus::Editor);
    key(&mut app, KeyCode::F(6));
    assert_eq!(app.focus(), Focus::Panel);
    key(&mut app, KeyCode::F(6));
    assert_eq!(app.focus(), Focus::Editor);
    // Relative line numbers & Ctrl+E dismissing popup while staying in Insert mode.
    text(&mut app, ":set rnu");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.notification(), "Relative line numbers enabled");
    text(&mut app, "ial");
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('e'),
        KeyModifiers::CONTROL,
    )));
    assert_eq!(
        app.editor().input().mode(),
        embedide_editor::vim::Mode::Insert
    );
    key(&mut app, KeyCode::Esc);
    // QEMU command reads manifest [debug] and requires explicit confirmation.
    app.command("debug_qemu").unwrap();
    let text_frame = frame_text(&app.frame().unwrap());
    assert!(text_frame.contains("SIMULATED QEMU"), "{text_frame}");
    assert!(text_frame.contains("qemu-system-arm"), "{text_frame}");
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.notification(), "Cancelled");
    // In-file substitution via :%s/a/b/g works cleanly.
    app.open_file(&f.0.join("src/a.c")).unwrap();
    text(&mut app, ":%s/alpha/gamma/g");
    key(&mut app, KeyCode::Enter);
    assert!(app.editor().state().buffer().contents().contains("gamma"));
}

#[test]
fn v030_fuzzy_palette_and_fallback_search_work_without_rg() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.0.join("nested")).unwrap();
    f.write("nested/mod.rs", "pub fn sensor_read() -> u32 { 42 }\n");
    let mut app = Workspace::open(&f.0, 120, 32).unwrap();
    // Ctrl+P finds nested file even when explorer folder is collapsed.
    ctrl(&mut app, 'p');
    text(&mut app, "nested/mod.rs");
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        app.editor().state().path(),
        Some(f.0.join("nested/mod.rs").as_path())
    );
    // Fuzzy Ctrl+K matches command IDs and labels (`qemu`).
    ctrl(&mut app, 'k');
    text(&mut app, "qemu");
    assert!(frame_text(&app.frame().unwrap()).contains("QEMU"));
    key(&mut app, KeyCode::Esc);
}

#[test]
fn explorer_hides_dotfiles_until_toggled_with_dot() {
    let f = Fixture::new();
    f.write(".hidden-file", "x");
    std::fs::create_dir_all(f.0.join("dir")).unwrap();
    f.write("dir/.nested-hidden", "x");
    f.write("dir/seen.c", "int x;");
    let mut app = Workspace::open(&f.0, 120, 32).unwrap();
    let screen = |app: &mut Workspace| frame_text(&app.frame().unwrap());
    // Hidden from the first frame on, including inside an expanded folder.
    assert!(!screen(&mut app).contains(".hidden-file"));
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app).contains("seen.c"));
    assert!(!screen(&mut app).contains(".nested-hidden"));
    key(&mut app, KeyCode::Char('.'));
    assert!(screen(&mut app).contains(".hidden-file"));
    assert!(screen(&mut app).contains(".nested-hidden"));
    key(&mut app, KeyCode::Char('.'));
    assert!(!screen(&mut app).contains(".hidden-file"));
}

#[test]
fn drawer_starts_as_one_row_and_f4_and_escape_open_and_collapse_it() {
    let f = Fixture::new();
    f.write("main.c", "int x;");
    let mut app = Workspace::open(&f.0, 120, 32).unwrap();
    let screen = |app: &mut Workspace| frame_text(&app.frame().unwrap());
    assert!(screen(&mut app).contains("F4 open"));
    key(&mut app, KeyCode::F(4));
    assert_eq!(app.focus(), Focus::Panel);
    assert!(!screen(&mut app).contains("F4 open"));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.focus(), Focus::Editor);
    assert!(screen(&mut app).contains("F4 open"));
}

#[test]
fn one_status_line_carries_mode_file_and_position_without_duplicate_bars() {
    let f = Fixture::new();
    let path = f.write("main.c", "int x;");
    let mut app = Workspace::open(&f.0, 120, 32).unwrap();
    app.open_file(&path).unwrap();
    let screen = frame_text(&app.frame().unwrap());
    assert_eq!(screen.matches(" NORMAL ").count(), 1, "{screen}");
    assert_eq!(screen.matches("Ln 1, Col 1").count(), 1, "{screen}");
    assert!(!screen.contains("Normal main.c"), "{screen}");
    assert!(!screen.contains("| Ready"), "{screen}");
    // The command line keeps the compact mode badge.
    text(&mut app, ":w");
    let frame = app.frame().unwrap();
    let last = frame_text(&frame);
    assert!(
        last.lines().last().unwrap().starts_with(" CMD  :w"),
        "{last}"
    );
}
