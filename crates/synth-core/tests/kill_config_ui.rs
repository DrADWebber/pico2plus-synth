// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Task 026: tests that catch the bugs of dev/mutations/026-config-ui.tsv (SPEC §15.5, §15.6, §15.7).

use synth_core::config::{ConfigError, ErrorKind, Event, Reader, Settings, Wifi};
use synth_core::ui::gesture::{Detector, Gesture, SAMPLE_MS};
use synth_core::ui::morse::{Colour, Light, Message, Sender, code, file_short_name, short_name};

/// Runs `d` from `start` over `(pressed, ms)` runs, sampling every `SAMPLE_MS`; the gestures with their time
/// relative to `start`. (Copied from gesture.rs's tests.)
fn run(d: &mut Detector, start: u32, runs: &[(bool, u32)]) -> Vec<(Gesture, u32)> {
    let mut out = Vec::new();
    let mut t = 0_u32;
    for &(level, ms) in runs {
        for _ in 0..ms / SAMPLE_MS {
            if let Some(g) = d.tick(level, start.wrapping_add(t)) {
                out.push((g, t));
            }
            t += SAMPLE_MS;
        }
    }
    out
}

/// All events of `src`, written compactly. (Copied from config.rs's tests.)
fn events(src: &str) -> Result<std::string::String, ConfigError> {
    let mut r = Reader::new(src);
    let mut out = std::string::String::new();
    while let Some(e) = r.read()? {
        match e {
            Event::BeginObject => out.push('{'),
            Event::EndObject => out.push('}'),
            Event::BeginArray => out.push('['),
            Event::EndArray => out.push(']'),
            Event::Key(k) => out.push_str(&format!("k:{} ", k.chars().collect::<std::string::String>())),
            Event::Str(s) => out.push_str(&format!("s:{} ", s.chars().collect::<std::string::String>())),
            Event::Num(n) => out.push_str(&format!("n:{} ", n.raw())),
            Event::Bool(b) => out.push_str(&format!("b:{b} ")),
            Event::Null => out.push_str("null "),
        }
    }
    Ok(out)
}

// REQ: UI-12
#[test]
fn a_gap_of_exactly_300_ms_is_a_double() {
    // Debounced: press at 40, release at 140, second press at 440 — a gap of exactly 300 ms.
    let mut d = Detector::new(true);
    let got = run(
        &mut d,
        0,
        &[(false, 20), (true, 100), (false, 300), (true, 100), (false, 500)],
    );
    assert_eq!(
        got,
        [(Gesture::Double, 540)],
        "a gap of exactly 300 ms is still a double"
    );
}

// REQ: UI-12
#[test]
fn a_press_of_exactly_400_ms_gives_nothing() {
    // Debounced: press at 40, release at 440 — held exactly 400 ms.
    let mut d = Detector::new(false);
    assert!(
        run(&mut d, 0, &[(false, 20), (true, 400), (false, 500)]).is_empty(),
        "a press of exactly 400 ms is not short"
    );
}

// REQ: UI-12
#[test]
fn a_held_second_press_reports_the_first_short_at_400_ms() {
    // Debounced: press at 20, release at 120 (a short), second press at 220.
    let mut d = Detector::new(true);
    let got = run(&mut d, 0, &[(true, 100), (false, 100), (true, 700), (false, 500)]);
    assert_eq!(
        got,
        [(Gesture::Short, 620), (Gesture::Long, 820)],
        "the first short is reported when the second press reaches 400 ms, and the second goes on as a fresh press"
    );
}

// REQ: UI-12
#[test]
fn a_short_is_never_lost_when_ticks_are_rare() {
    // The rule's example, ticked at exactly these times: released at 0, pressed at 10 and 30, released at
    // 100 and 120, pressed again at 130, then no tick until 600, still pressed.
    let mut d = Detector::new(true);
    assert_eq!(d.tick(false, 0), None);
    assert_eq!(d.tick(true, 10), None);
    assert_eq!(d.tick(true, 30), None);
    assert_eq!(d.tick(false, 100), None);
    assert_eq!(d.tick(false, 120), None);
    assert_eq!(d.tick(true, 130), None);
    assert_eq!(
        d.tick(true, 600),
        Some(Gesture::Short),
        "the first short is reported when the late press is seen"
    );
    assert_eq!(
        d.tick(true, 1200),
        Some(Gesture::Long),
        "the second press is a fresh press (long at 600 ms)"
    );
}

// REQ: UI-12
#[test]
fn is_pressed_is_the_debounced_level() {
    let mut d = Detector::new(false);
    assert_eq!(d.tick(true, 10), None);
    assert!(!d.is_pressed(), "a press younger than 20 ms is not pressed yet");
    assert_eq!(d.tick(false, 20), None);
    assert_eq!(d.tick(true, 30), None);
    assert!(!d.is_pressed(), "still under 20 ms of the new press");
    assert_eq!(d.tick(true, 50), None);
    assert!(d.is_pressed(), "steady for 20 ms: pressed");
    assert_eq!(d.tick(false, 100), None);
    assert!(d.is_pressed(), "a bounce under 20 ms does not unpress");
    assert_eq!(d.tick(true, 110), None);
    assert!(d.is_pressed());
}

// REQ: UI-13
#[test]
fn punctuation_codes_and_names_keep_their_digits() {
    assert_eq!(code('.'), Some(".-.-.-"), "the ITU code of .");
    assert_eq!(code(','), Some("--..--"));
    assert_eq!(code('@'), Some(".--.-."));
    assert_eq!(code('?'), Some("..--.."));
    assert_eq!(short_name("2step").as_str(), "2STEP", "a name keeps its digits");
    assert_eq!(short_name("A2B").as_str(), "A2B");
    assert_eq!(
        Message::style("2step").text.as_str(),
        "2STEP",
        "a message keeps its digits"
    );
    assert_eq!(Message::style("house 2").text.as_str(), "HOUSE 2");
}

// REQ: UI-13
#[test]
fn file_names_and_messages_are_cleaned_the_right_way() {
    // Only the part after the last dot is the extension.
    assert_eq!(file_short_name("/m/song.v2.mod").as_str(), "SONGV2");
    assert_eq!(file_short_name("/x/My.File.SF2").as_str(), "MYFILE");
    // Message text: single spaces between words, none at the start or the end.
    assert_eq!(
        Message::style("  house").text.as_str(),
        "HOUSE",
        "no space at the start"
    );
    assert_eq!(Message::style("house  ").text.as_str(), "HOUSE", "no space at the end");
    assert_eq!(Message::style("house   hall").text.as_str(), "HOUSE HALL");
}

// REQ: UI-13
#[test]
fn the_colours_are_full_brightness_rgb() {
    assert_eq!(Colour::White.rgb(), (255, 255, 255));
    assert_eq!(Colour::Blue.rgb(), (0, 0, 255));
    assert_eq!(Colour::Green.rgb(), (0, 255, 0));
    assert_eq!(Colour::Cyan.rgb(), (0, 255, 255));
    assert_eq!(Colour::Red.rgb(), (255, 0, 0));
}

// REQ: UI-13, CFG-1
#[test]
fn the_sender_speed_stop_and_default_speed() {
    let mut s = Sender::new(10);
    s.set_wpm(20);
    assert_eq!(s.wpm(), 20, "set_wpm says the new speed");
    s.send(Message::style("E"), 0);
    assert!(s.tick(0).on, "a dit at 20 wpm is on at 0");
    assert!(s.tick(59).on, "a dit at 20 wpm is 60 ms (1200 / wpm)");
    assert!(!s.tick(60).on, "a dit at 20 wpm ends at 60 ms");

    s.send(Message::style("HOUSE"), 0);
    s.tick(0);
    s.stop();
    assert!(!s.is_busy(), "a stopped sender is not busy");
    assert_eq!(s.message(), None, "a stopped sender has no message");
    assert_eq!(
        s.tick(1000),
        Light {
            on: false,
            colour: Colour::White
        },
        "the light is off and white after a stop"
    );

    assert_eq!(Settings::new().morse_wpm, 12, "out of the box the speed is 12 wpm");
    assert_eq!(
        Settings::parse(b"{}").expect("parse").morse_wpm,
        12,
        "a file without morse gives 12 wpm"
    );
}

// REQ: CFG-1
#[test]
fn the_settings_file_reads_windows_line_ends_exponents_and_control_chars() {
    // A file saved with Windows line ends reads the same as with \n.
    let doc = "{\n  \"wifi\": { \"ssid\": \"home\", \"password\": \"secret\" },\n  \"morse\": { \"wpm\": 20 }\n}";
    let crlf = doc.replace('\n', "\r\n");
    let a = Settings::parse(doc.as_bytes()).expect("lf");
    let b = Settings::parse(crlf.as_bytes()).expect("crlf");
    assert_eq!(a, b, "a \\r\\n file reads the same as a \\n file");
    assert_eq!(a.morse_wpm, 20);

    // An exponent may have a sign.
    assert_eq!(
        events(r#"{"a": [1e+2, 2.5E+3, 1E-2]}"#).expect("exponents"),
        "{k:a [n:1e+2 n:2.5E+3 n:1E-2 ]}"
    );

    // A raw control character (below U+0020, including U+001F) in a string is a ControlChar…
    let e = Settings::parse(b"{\"wifi\": {\"ssid\": \"a\x1f\"}}").expect_err("U+001F");
    assert_eq!(e.kind, ErrorKind::ControlChar);
    let e = Settings::parse(b"{\"wifi\": {\"ssid\": \"a\x01\"}}").expect_err("U+0001");
    assert_eq!(e.kind, ErrorKind::ControlChar);

    // …and write_json escapes every such character, so a value containing them reads back unchanged.
    let mut s = Settings::new();
    let mut w = Wifi::default();
    w.ssid.push_str("a\u{1}b\u{1f}c").expect("fits");
    s.wifi = Some(w);
    let mut buf = [0u8; 512];
    let n = s.write_json(&mut buf).expect("write");
    assert_eq!(Settings::parse(&buf[..n]).expect("read back"), s);
}
