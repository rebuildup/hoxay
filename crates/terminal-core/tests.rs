//! Integration tests for terminal-core — real libghostty-vt through FFI.
//! Mirrors the behaviours the TS engine's contract guarantees and the
//! differential scenarios assert, at the library level.

use terminal_core::{
    CursorStyle, EngineColors, EngineKey, EngineMods, EngineMouse, GhosttySession, KeyAction,
    MouseAction, MouseButton, Rgb, ScreenPoint, SessionCallbacks, SessionOptions, SessionWidths,
    STYLE_BOLD, STYLE_INVERSE,
};

fn session(cols: u16, rows: u16) -> GhosttySession {
    GhosttySession::new(SessionOptions {
        cols,
        rows,
        scrollback_lines: Some(100),
        ..Default::default()
    })
    .unwrap()
}

/// All rows' cell texts concatenated per row — cells are single chars, so
/// tests search for substrings across the joined row.
fn screen_text(session: &mut GhosttySession) -> String {
    let mut out = String::new();
    session
        .frame_all(false, |_y, runs| {
            for run in runs {
                for cell in run.cells {
                    out.push_str(&cell.text);
                }
            }
        })
        .unwrap();
    out
}

#[test]
fn write_and_frame_shows_cells() {
    let mut s = session(12, 3);
    s.write(b"hello\r\nworld").unwrap();
    let mut rows = Vec::new();
    s.frame_all(false, |y, runs| {
        let text: String = runs.iter().flat_map(|r| r.cells.iter().map(|c| c.text.clone())).collect();
        rows.push((y, text));
    })
    .unwrap();
    assert_eq!(rows[0].1.trim_end(), "hello");
    assert_eq!(rows[1].1.trim_end(), "world");
    let cursor = s.cursor_state().unwrap();
    assert!(cursor.visible);
    assert_eq!((cursor.x, cursor.y), (5, 1));
}

#[test]
fn modes_reflect_written_escape_sequences() {
    let mut s = session(40, 6);
    s.write(b"\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1004h\x1b[?1h").unwrap();
    let m = s.modes().unwrap();
    assert_eq!(m.mouse.as_str(), "normal");
    assert_eq!(m.mouse_format.as_str(), "sgr");
    assert!(m.bracketed_paste);
    assert!(m.focus_reports);
    assert!(m.app_cursor);
    s.write(b"\x1b[?1003h").unwrap();
    assert_eq!(s.modes().unwrap().mouse.as_str(), "any");
    s.write(b"\x1b[?1l").unwrap();
    assert!(!s.modes().unwrap().app_cursor);
}

#[test]
fn sgr_mouse_and_bracketed_paste_encode() {
    let mut s = session(40, 6);
    s.write(b"\x1b[?1000h\x1b[?1006h\x1b[?2004h").unwrap();
    let press = s
        .encode_mouse(&EngineMouse {
            action: MouseAction::Press,
            button: Some(MouseButton::Left),
            mods: None,
            col: 3,
            row: 2,
        })
        .unwrap();
    assert_eq!(press, b"\x1b[<0;4;3M");
    let paste = s.encode_paste("a\tb").unwrap();
    assert_eq!(paste, b"\x1b[200~a\tb\x1b[201~");
    let enter = s
        .encode_key(&EngineKey { key: "ENTER".into(), mods: None, text: None, unshifted: None, action: None })
        .unwrap();
    assert_eq!(enter, b"\r");
}

/// DECSCUSR (`CSI Ps SP q`) drives the cursor visual style the
/// renderer paints — #1016 residual. Params 0-2 block, 3-4 underline,
/// 5-6 bar (odd = blinking); 0 also resets. Verified against real
/// libghostty-vt through the FFI, the same path `feed` uses for pty
/// output — what remains device-only is pixel output, covered by the
/// scene tests' PaintOp mapping.
#[test]
fn decscusr_selects_cursor_style() {
    let mut s = session(10, 3);
    // `cursor_state` reads the last frame's render state — a frame pass
    // must run between write and read, same as the real feed path.
    let style = |s: &mut GhosttySession| {
        s.frame_all(false, |_, _| {}).unwrap();
        s.cursor_state().unwrap().style
    };
    for (param, want) in [
        (0u8, CursorStyle::Block),
        (1, CursorStyle::Block),
        (2, CursorStyle::Block),
        (3, CursorStyle::Underline),
        (4, CursorStyle::Underline),
        (5, CursorStyle::Bar),
        (6, CursorStyle::Bar),
    ] {
        s.write(format!("\x1b[{param} q").as_bytes()).unwrap();
        assert_eq!(style(&mut s), want, "DECSCUSR param {param}");
    }
}

#[test]
fn replies_bell_and_clipboard_are_events() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let replies = Rc::new(RefCell::new(Vec::<Vec<u8>>::new()));
    let effects = Rc::new(RefCell::new(Vec::<String>::new()));
    let (r2, e2) = (replies.clone(), effects.clone());
    let mut s = GhosttySession::new(SessionOptions {
        cols: 20,
        rows: 4,
        callbacks: SessionCallbacks {
            on_reply: Some(Box::new(move |b| {
                r2.borrow_mut().push(b.to_vec());
                Ok(())
            })),
            on_bell: Some(Box::new(move || {
                e2.borrow_mut().push("bell".into());
                Ok(())
            })),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    s.write(b"\x1b[6n").unwrap(); // DSR cursor position
    assert_eq!(replies.borrow().len(), 1);
    assert!(replies.borrow()[0].starts_with(b"\x1b["));
    s.write(b"\x07").unwrap();
    assert_eq!(effects.borrow().as_slice(), ["bell"]);
}

#[test]
fn scrollback_and_resize() {
    let mut s = session(10, 3);
    s.write(b"one\ntwo\nthree\nfour\nfive\n").unwrap();
    let h = s.history().unwrap();
    assert!(h.scrollback > 0);
    s.resize(20, 4, 8.0, 16.0).unwrap();
    let text = screen_text(&mut s);
    assert!(text.contains("five"));
}

#[test]
fn alt_screen_and_scroll_from_bottom() {
    let mut s = session(10, 3);
    s.write(b"one\ntwo\nthree\nfour\nfive\n").unwrap();
    s.write(b"\x1b[?1049h").unwrap();
    assert!(s.modes().unwrap().alt_screen);
    s.write(b"ALT").unwrap();
    s.write(b"\x1b[?1049l").unwrap();
    assert!(!s.modes().unwrap().alt_screen);
    s.scroll_from_bottom(2).unwrap();
    let text = screen_text(&mut s);
    assert!(text.contains("three") || text.contains("four"));
}

#[test]
fn sync_output_hold_freezes_frames() {
    let mut s = session(20, 4);
    s.write(b"\x1b[?2026h").unwrap();
    assert!(s.modes().unwrap().sync_output);
    s.write(b"held").unwrap();
    s.write(b"\x1b[?2026l").unwrap();
    assert!(!s.modes().unwrap().sync_output);
    let text = screen_text(&mut s);
    assert!(text.contains("held"));
}

#[test]
fn win32_input_mode_scanned_from_bytes() {
    let mut s = session(40, 6);
    assert!(!s.modes().unwrap().win32_input);
    s.write(b"\x1b[?9001h").unwrap();
    assert!(s.modes().unwrap().win32_input);
    s.write(b"\x1b[?9001l").unwrap();
    assert!(!s.modes().unwrap().win32_input);
    // DECCOLM marks the grid touched
    s.write(b"\x1b[?3h").unwrap();
}

#[test]
fn legacy_control_rewrite_without_keyboard_protocol() {
    let mut s = session(40, 6);
    // ctrl+i encodes as CSI-u by the encoder but legacy mode wants 0x09
    let bytes = s
        .encode_key(&EngineKey {
            key: "I".into(),
            mods: Some(EngineMods { ctrl: true, ..Default::default() }),
            text: Some("\t".into()),
            unshifted: Some("i".into()),
            action: Some(KeyAction::Press),
        })
        .unwrap();
    assert_eq!(bytes, b"\t");
}

#[test]
fn selection_text_and_search() {
    let mut s = session(20, 5);
    s.write(b"hello world\nfoo bar baz\n").unwrap();
    let word = s.word_at(ScreenPoint { x: 1, y: 0 }).unwrap();
    assert!(word.is_some());
    let line = s.line_at(ScreenPoint { x: 1, y: 0 }).unwrap();
    assert!(line.is_some());
    let range = line.unwrap();
    let text = s.text_of(range).unwrap();
    assert!(text.contains("hello world"));
    let matches = s.search("bar").unwrap();
    assert_eq!(matches.len(), 1);
    let step = s.search_step(true).unwrap();
    assert!(step.is_some());
}

#[test]
fn hyperlink_uri_at_resolves_osc8() {
    // OSC 8 hyperlink refs surface through `grid_ref_hyperlink_uri`
    // (issue #1374): the URI at link cells, `None` on plain cells.
    let mut s = session(40, 5);
    s.write(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ plain")
        .unwrap();
    assert_eq!(
        s.hyperlink_uri_at(ScreenPoint { x: 0, y: 0 })
            .unwrap()
            .as_deref(),
        Some("https://example.com")
    );
    assert_eq!(
        s.hyperlink_uri_at(ScreenPoint { x: 3, y: 0 })
            .unwrap()
            .as_deref(),
        Some("https://example.com")
    );
    assert!(s
        .hyperlink_uri_at(ScreenPoint { x: 5, y: 0 })
        .unwrap()
        .is_none());
    assert!(s
        .hyperlink_uri_at(ScreenPoint { x: 0, y: 4 })
        .unwrap()
        .is_none());
}

#[test]
fn colors_and_palette_validation() {
    let mut s = session(10, 3);
    s.set_colors(&EngineColors {
        foreground: Some(Rgb(255, 0, 0)),
        background: Some(Rgb(0, 0, 255)),
        cursor: None,
        palette: Vec::new(),
    })
    .unwrap();
    let bad = EngineColors { palette: vec![Rgb(0, 0, 0); 3], ..Default::default() };
    assert!(s.set_colors(&bad).is_err());
}

#[test]
fn styled_runs_carry_flags() {
    let mut s = session(20, 3);
    s.write(b"\x1b[1;31mRED\x1b[0m plain").unwrap();
    let mut found_bold = false;
    s.frame_all(false, |_y, runs| {
        for run in runs {
            if run.flags & STYLE_BOLD != 0 {
                found_bold = true;
                let text: String = run.cells.iter().map(|c| c.text.clone()).collect();
                assert!(text.contains("RED"));
                // hex mode resolves palette red through the ghostty theme
                assert!(matches!(run.fg, Some(terminal_core::RunColor::Hex(_))));
            }
        }
    })
    .unwrap();
    assert!(found_bold);
    let _ = STYLE_INVERSE;
}

#[test]
fn dead_session_reports_failure_and_refuses() {
    let mut s = session(10, 3);
    // unknown key name fails the call and marks the session dead
    let err = s
        .encode_key(&EngineKey { key: "NO_SUCH_KEY".into(), mods: None, text: None, unshifted: None, action: None })
        .unwrap_err();
    assert!(err.contains("no key"));
    assert!(s.dead().is_some());
    // a failed call marks the session dead but does not poison the engine —
    // later calls still run (the TS session behaves the same)
    assert!(s.write(b"x").is_ok());
}

#[test]
fn disposed_session_refuses_calls() {
    let mut s = session(10, 3);
    s.dispose();
    assert!(s.modes().is_err());
}

#[test]
fn row_text_reads_kept_rows_without_joining_wraps() {
    // C3 groundwork (issue #599): one entry per terminal row — the unit
    // TerminalHistoryPage.rows carries — with absent rows reported as
    // None at the retention boundary.
    let mut s = session(8, 2);
    s.write(b"0123456789\r\n01234567\r\n89").unwrap();
    // physical kept rows: "01234567" / "89" (wrap continuation) /
    // "01234567" / "89" — scrollback 2 + screen 2
    assert_eq!(s.row_text(0).unwrap().as_deref(), Some("01234567"));
    assert_eq!(s.row_text(1).unwrap().as_deref(), Some("89"));
    assert_eq!(s.row_text(2).unwrap().as_deref(), Some("01234567"));
    assert_eq!(s.row_text(3).unwrap().as_deref(), Some("89"));
    assert_eq!(s.row_text(4).unwrap(), None);
    // scrollback rows stay readable after the viewport moves
    s.scroll_from_bottom(2).unwrap();
    assert_eq!(s.row_text(0).unwrap().as_deref(), Some("01234567"));
}

#[test]
fn core_widths_enable_grapheme_clustering() {
    let mut s = GhosttySession::new(SessionOptions {
        cols: 10,
        rows: 3,
        widths: SessionWidths::Core,
        ..Default::default()
    })
    .unwrap();
    s.write("e\u{301}".as_bytes()).unwrap(); // e + combining acute
    let text = screen_text(&mut s);
    assert!(text.contains("e"));
}

#[test]
fn has_image_reports_store_membership_without_pixels() {
    let mut s = session(10, 3);
    assert!(!s.has_image(7).unwrap());
    s.write(b"\x1b_Ga=T,f=24,s=1,v=1,i=7;AAAA\x1b\\").unwrap();
    assert!(s.has_image(7).unwrap());
    assert!(!s.has_image(8).unwrap());
}

/// Issue #713: the live scrollback path must apply the byte cap
/// together with the line cap — the TS `engine.ts` sets
/// `SCROLLBACK_MAX_BYTES` whenever `scrollbackLines` is passed, so a
/// lines-only `set_scrollback` must not leave history bounded by lines
/// alone.
#[test]
fn set_scrollback_applies_paired_byte_cap() {
    let mut s = GhosttySession::new(SessionOptions::default()).unwrap();
    assert_eq!(s.scrollback_lines(), None);
    assert_eq!(s.scrollback_bytes_cap(), None);

    s.set_scrollback(1_000).unwrap();
    assert_eq!(s.scrollback_lines(), Some(1_000));
    assert_eq!(
        s.scrollback_bytes_cap(),
        Some(terminal_core::session::SCROLLBACK_BYTES)
    );

    // Construction pairing (scrollback_lines at open) was already in
    // place — pin it so the two paths cannot drift apart.
    let s2 = session(10, 3);
    assert_eq!(s2.scrollback_lines(), Some(100));
    assert_eq!(
        s2.scrollback_bytes_cap(),
        Some(terminal_core::session::SCROLLBACK_BYTES)
    );
}

/// Issue #713: the paired scrollback limits are visible through the
/// engine's `GHOSTTY_TERMINAL_DATA_SCROLLBACK_MAX_*` readback keys —
/// deterministic regardless of libghostty-vt's page-granular pruning.
#[test]
fn engine_scrollback_limits_read_back_configured_values() {
    use terminal_core::{EngineOptions, GhosttyEngine, Widths};
    let mut e = GhosttyEngine::new(
        10,
        3,
        EngineOptions {
            widths: Widths::Xterm,
            images: None,
            scrollback_lines: Some(100_000),
            scrollback_bytes: None,
            events: None,
        },
    )
    .unwrap();
    // The live path the session layer drives: line cap first, then the
    // paired byte cap.
    e.set_scrollback(100_000).unwrap();
    e.set_scrollback_bytes(4 * 1024).unwrap();
    assert_eq!(e.scrollback_max_lines().unwrap(), Some(100_000));
    assert_eq!(e.scrollback_max_bytes().unwrap(), Some(4 * 1024));

    // A fresh engine with no options reports whatever the
    // libghostty-vt module default is (possibly unlimited → `None`).
    let mut bare = GhosttyEngine::new(
        10,
        3,
        EngineOptions {
            widths: Widths::Xterm,
            images: None,
            scrollback_lines: None,
            scrollback_bytes: None,
            events: None,
        },
    )
    .unwrap();
    eprintln!(
        "module default scrollback limits: bytes={:?} lines={:?}",
        bare.scrollback_max_bytes().unwrap(),
        bare.scrollback_max_lines().unwrap()
    );
}

/// Issue #713: `SCROLLBACK_MAX_BYTES` actually bounds retained history
/// below the line cap — applied live through the same engine calls the
/// session layer makes (`set_scrollback` + `set_scrollback_bytes`).
/// libghostty-vt prunes only whole ~400KB pages, so the behavioral
/// check needs history spanning several pages: a small cap retains
/// ~one page of rows while a multi-MiB cap retains several.
#[test]
fn engine_scrollback_byte_cap_bounds_history() {
    use terminal_core::{EngineOptions, GhosttyEngine, Widths};
    let mut input = String::new();
    for i in 0..6_000 {
        input.push_str(&format!("H{i:05} {}\r\n", "x".repeat(100)));
    }
    let mut capped = GhosttyEngine::new(
        120,
        40,
        EngineOptions {
            widths: Widths::Xterm,
            images: None,
            scrollback_lines: Some(2_000),
            scrollback_bytes: None,
            events: None,
        },
    )
    .unwrap();
    capped.set_scrollback(2_000).unwrap();
    capped.set_scrollback_bytes(256 * 1024).unwrap();
    capped.write(input.as_bytes()).unwrap();
    let small = capped.history().unwrap().scrollback;

    let mut generous = GhosttyEngine::new(
        120,
        40,
        EngineOptions {
            widths: Widths::Xterm,
            images: None,
            scrollback_lines: Some(2_000),
            scrollback_bytes: Some(64 * 1024 * 1024),
            events: None,
        },
    )
    .unwrap();
    generous.write(input.as_bytes()).unwrap();
    let large = generous.history().unwrap().scrollback;
    eprintln!("byte-cap scrollback: small={small} large={large}");
    assert!(
        large > small,
        "larger byte cap must retain more history (small={small}, large={large})"
    );
    assert!(
        small < 1_000,
        "sub-page byte cap must keep history near one page, got {small}"
    );
}

#[test]
fn text_rows_exposes_cell_text_wide_flags_and_wrap_flags() {
    let mut s = GhosttySession::new(SessionOptions {
        cols: 10,
        rows: 4,
        widths: SessionWidths::Core,
        ..Default::default()
    })
    .unwrap();
    s.write("한e\u{301} 👨\u{200d}👩\u{200d}👧\r\nabcdefghijklmno\r\nplain".as_bytes())
        .unwrap();
    let history = s.history().unwrap();
    let rows = s.text_rows(0, history.total as u32).unwrap();
    assert_eq!(rows.len(), history.total as usize);
    let flat = |row: &terminal_core::TextRow| row.cells.iter().map(|c| c.text.as_str()).collect::<String>();
    let start = history.scrollback as usize;
    let r0 = rows[start].as_ref().unwrap();
    assert_eq!(flat(r0), "한 e\u{301} 👨\u{200d}👩\u{200d}👧     ");
    use terminal_core::CellWide::*;
    assert_eq!(r0.cells[0].wide, Wide);
    assert_eq!(r0.cells[0].text, "한");
    assert_eq!(r0.cells[1].wide, SpacerTail);
    assert_eq!(r0.cells[2].text, "e\u{301}");
    assert_eq!(r0.cells[4].text, "👨\u{200d}👩\u{200d}👧");
    assert_eq!(r0.cells[4].wide, Wide);
    assert_eq!(r0.cells[5].wide, SpacerTail);
    let r1 = rows[start + 1].as_ref().unwrap();
    let r2 = rows[start + 2].as_ref().unwrap();
    assert!(flat(r1).starts_with("abcdefghij"));
    assert!(r1.soft_wrapped);
    assert!(r2.wrap_continuation);
    assert!(flat(r2).starts_with("klmno"));
    let r3 = rows[start + 3].as_ref().unwrap();
    assert!(flat(r3).starts_with("plain"));
    assert!(!r3.soft_wrapped);
    assert!(!r3.wrap_continuation);
    // out-of-range rows resolve to None rather than failing
    let tail = s.text_rows(history.total as u32, history.total as u32 + 2).unwrap();
    assert_eq!(tail, vec![None, None]);
}
