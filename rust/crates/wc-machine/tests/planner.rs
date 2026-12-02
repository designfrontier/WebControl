//! A planner build's line protocol beyond the transcripts: Pause and its `G4 P0` (a feed hold on 51.31), an alarm
//! resuming at the reported line, the lost-ack guards, and an `rs` for a line WebControl no longer holds.

mod rig;

use rig::{Rig, alerts, pushed, settings, written};
use serde_json::json;
use wc_machine::files::{Gcode, Origin, Request};
use wc_machine::{Effect, Event};
use wc_protocol::main::PauseButton;

const CAPABILITIES: &str = "Capabilities: planner line-numbers accel-settings status-line";
const STILL: &str = "<Idle,MPos:0.00,0.00,0.00,WPos:0.000,0.000,0.000>";

fn number(line: &str) -> Option<&str> {
    line.strip_prefix('N')?.split_once(' ').map(|(number, _)| number)
}

/// Answers every line as a planner build would, until the machine writes nothing more.
fn answer(rig: &mut Rig, mut lines: Vec<String>) -> Vec<String> {
    let mut all = Vec::new();
    while !lines.is_empty() {
        let replies: Vec<String> = lines
            .iter()
            .flat_map(|line| match (line.trim(), number(line)) {
                ("B05", _) => vec!["Firmware Version 51.29".into(), CAPABILITIES.into(), "ok".into()],
                (_, Some(number)) => vec![format!("ok N{number}")],
                _ => vec!["ok".into()],
            })
            .collect();
        all.append(&mut lines);
        lines = replies.iter().flat_map(|reply| written(&rig.rx(reply))).collect();
        lines.extend(written(&rig.advance(100)));
    }
    all
}

fn planner() -> Rig {
    let mut rig = Rig::new();
    rig.open();
    let boot: Vec<String> =
        ["PCB v1.1 Detected", "Grbl v1.00", "ready", "ok"].iter().flat_map(|line| written(&rig.rx(line))).collect();
    answer(&mut rig, boot);
    rig.rx(STILL);
    rig.advance(100);
    rig
}

fn report(line: u64, queued: u32, space: u32) -> String {
    format!("[PE:0.00,0.00,{space},1650.50,1651.25,{line},{queued}]")
}

/// Job lines go one per pass, so a few ticks send all that fit.
fn start(rig: &mut Rig, lines: &[&str]) -> Vec<String> {
    rig.machine.load_gcode(&lines.iter().map(|line| format!("{line}\n")).collect::<String>());
    let mut sent = written(&rig.act("startRun"));
    sent.extend(written(&rig.advance(100)));
    sent
}

#[test]
fn the_handshake_after_the_capability_is_numbered() {
    let mut rig = Rig::new();
    rig.open();
    let boot: Vec<String> =
        ["PCB v1.1 Detected", "Grbl v1.00", "ready", "ok"].iter().flat_map(|line| written(&rig.rx(line))).collect();
    let sent = answer(&mut rig, boot);
    assert_eq!(&sent[..4], ["B05", "M110 N1", "N1 G21*27", "N2 G90*18"]);
    assert!(rig.machine.snapshot().planner);
}

#[test]
fn pause_waits_for_g4_p0() {
    let mut rig = planner();
    rig.machine.load_gcode("G1 X1 F600\nG1 X2\nG1 X3\n");
    assert_eq!(written(&rig.act("startRun")), ["M110 N5", "N5 G1 X1 F600*52"]);
    rig.act("pauseRun");
    assert!(written(&rig.rx("ok")).is_empty(), "M110's ok frees only itself");
    assert_eq!(written(&rig.rx("ok N5")), ["N6 G4 P0*107"], "queued moves run out; the dwell says when");
    rig.rx(STILL);
    rig.advance(1100);
    assert!(written(&rig.rx(&report(5, 1, 127))).is_empty(), "the dwell waits for the move: no lost ack");
    rig.rx("ok N6");
    assert_eq!(rig.machine.snapshot().upload_flag, 2);
    assert_eq!(rig.machine.snapshot().gcode_index, 1);
}

#[test]
fn an_alarm_resumes_at_the_line_the_report_named() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "G1 X2", "G1 X3"]);
    ["ok", "ok N5", "ok N6", "ok N7"].iter().for_each(|line| {
        rig.rx(line);
    });
    rig.rx(&report(6, 2, 127));
    rig.rx("ALARM: The sled is not keeping up with its expected position and has halted.");
    assert_eq!(rig.machine.snapshot().gcode_index, 1, "N6 is file line 2");
}

#[test]
fn a_line_waiting_for_moves_or_running_is_no_lost_ack() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "M5", "G1 X3"]);
    ["ok", "ok N5"].iter().for_each(|line| {
        rig.rx(line);
    });
    rig.advance(1100);
    assert!(written(&rig.rx(&report(5, 1, 127))).is_empty(), "M5 waits for the move");
    rig.advance(1100);
    assert!(written(&rig.rx(&report(6, 0, 127))).is_empty(), "M5 runs");
    rig.advance(1100);
    assert_eq!(written(&rig.rx(&report(0, 0, 127))), ["N6 M5*32", "N7 G1 X3*100"], "nothing runs: M5 was lost");
}

#[test]
fn the_control_screen_shows_the_line_the_report_names() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "G1 X2", "G1 X3"]);
    ["ok", "ok N5", "ok N6"].iter().for_each(|line| {
        rig.rx(line);
    });
    rig.rx(&report(5, 2, 127));
    assert_eq!(rig.machine.snapshot().gcode_index, 0);
    assert_eq!(rig.machine.snapshot().gcode_line, "G1 X1 F600 ");
    rig.rx(&report(6, 1, 127));
    assert_eq!(rig.machine.snapshot().gcode_index, 1);
}

#[test]
fn the_viewer_marks_where_the_running_line_leads() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "G91", "G1 X2 Y1", "G1 X3"]);
    ["ok", "ok N5", "ok N6", "ok N7"].iter().for_each(|line| {
        rig.rx(line);
    });
    let marked = |rig: &mut Rig, line| {
        let position = pushed(&rig.rx(&report(line, 1, 127)), "gcodePositionMessage");
        position.iter().map(|p| (p["xval"].clone(), p["yval"].clone(), p["gcodeLineIndex"].clone())).collect::<Vec<_>>()
    };
    assert_eq!(marked(&mut rig, 5), [(json!(1.0), json!(0.0), json!(0))]);
    assert_eq!(marked(&mut rig, 7), [(json!(3.0), json!(1.0), json!(2))]);
}

#[test]
fn an_rs_for_lines_an_alarm_flushed_does_not_hold_play() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "G1 X2", "G1 X3"]);
    ["ok", "ok N5", "ok N6"].iter().for_each(|line| {
        rig.rx(line);
    });
    rig.rx(&report(6, 2, 100));
    rig.rx("ALARM: The sled is not keeping up with its expected position and has halted.");
    rig.rx("rs N8");
    rig.advance(300);
    rig.rx(STILL);
    assert_eq!(written(&rig.act("startRun")), ["~"]);
    let sent = written(&rig.rx("ok"));
    assert_eq!(sent.first().map(String::as_str), Some("M110 N8"), "{sent:?}");
}

#[test]
fn a_firmware_pause_is_no_lost_ack() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "M0", "G1 X3"]);
    ["ok", "ok N5"].iter().for_each(|line| {
        rig.rx(line);
    });
    rig.rx("Maslow Paused");
    rig.advance(1100);
    assert!(written(&rig.rx(&report(6, 0, 127))).is_empty());
}

#[test]
fn an_rs_for_a_line_no_longer_held_renumbers() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "G1 X2"]);
    rig.rx("ok");
    rig.rx("ok N5");
    assert_eq!(written(&rig.rx("ok N6")), ["N7 G4 P0*106"]);
    assert_eq!(written(&rig.rx("rs N3")), ["M110 N7", "N7 G4 P0*106"]);
    rig.rx("ok");
    rig.rx("ok N7");
    assert_eq!(rig.machine.snapshot().upload_flag, 0);
}

#[test]
fn an_error_for_the_resent_line_frees_every_copy() {
    let mut rig = planner();
    start(&mut rig, &["G1 X1 F600", "G1 X2", "G1 X3"]);
    rig.rx("ok");
    rig.rx("ok N5");
    assert_eq!(written(&rig.rx("rs N6")), ["N6 G1 X2*100"]);
    assert_eq!(written(&rig.rx("error: Invalid statement")), ["N7 G1 X3*100"]);
}

#[test]
fn a_lost_ack_sends_every_line_not_acked_again() {
    let mut rig = planner();
    let long = "G1 X100.123456 Y200.123456 Z-1.234567 F1000";
    let sent = start(&mut rig, &[long, long, long, long]);
    assert_eq!(sent.len(), 3, "M110 and two lines fill the ring");
    rig.rx("ok");
    rig.advance(1100);
    let again = written(&rig.rx(&report(0, 0, 127)));
    assert_eq!(again, sent[1..]);
    let effects = rig.send(Event::Tick);
    assert!(alerts(&effects).is_empty());
}

#[test]
fn a_build_without_the_capability_is_not_numbered() {
    let mut rig = planner();
    rig.rx("Firmware Version 51.29");
    rig.rx("ok");
    assert!(!rig.machine.snapshot().planner);
    rig.rx("rs N3");
    assert_eq!(written(&rig.act_with("move", "up".into(), "1".into())), ["G91"]);
}

/// Stops a planner job while the report names N6, file line 2.
fn stopped_at_line_2() -> Rig {
    let mut rig = planner();
    start(&mut rig, &["G21", "G1 X1 F600", "G1 X2", "G1 X3"]);
    ["ok", "ok N5", "ok N6", "ok N7"].iter().for_each(|line| {
        rig.rx(line);
    });
    rig.rx(&report(6, 2, 127));
    rig.act("stopRun");
    assert_eq!(rig.machine.snapshot().stopped_at, Some(1));
    rig
}

#[test]
fn stop_tells_play_the_line_it_left() {
    let mut rig = planner();
    start(&mut rig, &["G21", "G1 X1 F600", "G1 X2", "G1 X3"]);
    rig.rx("ok");
    rig.rx(&report(6, 2, 127));
    let stop = rig.act("stopRun");
    assert_eq!(pushed(&stop, "statusMessage")[0]["stoppedAt"], 1);
    assert_eq!(rig.machine.snapshot().stopped_at, Some(1));
}

#[test]
fn play_a_file_or_a_line_change_forgets_the_stopped_line() {
    let mut played = stopped_at_line_2();
    played.advance(300);
    played.rx(STILL);
    assert!(!written(&played.act("startRun")).is_empty());
    assert_eq!(played.machine.snapshot().stopped_at, None, "Play");

    let mut moved = stopped_at_line_2();
    moved.act_with("moveGcodeIndex", json!(1), json!(""));
    moved.act_with("moveGcodeIndex", json!(-1), json!(""));
    assert_eq!(moved.machine.snapshot().stopped_at, None, "back at the line, but it moved");

    let mut same = stopped_at_line_2();
    same.act_with("moveGcodeGoto", json!(1), json!(""));
    assert_eq!(same.machine.snapshot().stopped_at, None, "Go to line");

    let mut cleared = stopped_at_line_2();
    cleared.act("clearGCode");
    assert_eq!(cleared.machine.snapshot().stopped_at, None, "clear");

    let mut loaded = stopped_at_line_2();
    let gcode = Box::new(Gcode::parse("G0 X9\nG0 X8\n", &settings(&[])).unwrap());
    loaded.send(Event::Request { id: 2, request: Request::LoadGcode { gcode, file: None, origin: Origin::Edit } });
    assert_eq!(loaded.machine.snapshot().stopped_at, None, "an edit keeps the index but is another file");
}

const FEED_HOLD: &str =
    "Capabilities: planner line-numbers accel-settings status-line feed-forward peak-error feed-hold";
const HELD: &str = "<Pause,MPos:0.50,0.00,0.00,WPos:0.000,0.000,0.000>";

/// A 51.31 job with N5 in flight when Pause holds it.
fn held() -> Rig {
    let mut rig = planner();
    rig.rx("Firmware Version 51.31");
    rig.rx(FEED_HOLD);
    rig.machine.load_gcode("G1 X1 F600\nG1 X2\nG1 X3\n");
    assert_eq!(written(&rig.act("startRun")), ["M110 N5", "N5 G1 X1 F600*52"]);
    let pause = rig.act("pauseRun");
    assert!(pause.contains(&Effect::Realtime(vec![0x0B])), "{pause:?}");
    assert_eq!(written(&pause), [""], "the hold byte alone, no G4 P0");
    rig
}

#[test]
fn pause_holds_the_queued_moves_and_resume_goes_on_with_them() {
    let mut rig = held();
    assert_eq!(rig.machine.snapshot().upload_flag, 2);
    assert_eq!(rig.machine.snapshot().pause_button, PauseButton::Resume);
    assert!(written(&rig.rx("ok")).is_empty(), "nothing streams while held");
    rig.rx(HELD);
    rig.advance(1100);
    assert!(written(&rig.rx(&report(5, 1, 127))).is_empty(), "no acks while held: no lost ack");
    let resume = written(&rig.act("resumeRun"));
    assert_eq!(resume, ["~", "N6 G1 X2*100"], "no restart: the firmware kept its moves, and the file goes on");
    assert_eq!(rig.machine.snapshot().upload_flag, 1);
    assert_eq!(rig.machine.snapshot().pause_button, PauseButton::Pause);
    rig.rx("ok");
    assert!(written(&rig.rx(&report(5, 2, 127))).is_empty(), "the timeout counts from the ~");
}

#[test]
fn a_tool_change_the_firmware_ran_during_a_hold_resumes_as_a_tool_change() {
    let mut rig = held();
    rig.rx("Tool Change: Please insert tool 2");
    rig.rx("Maslow Paused");
    assert!(rig.machine.snapshot().manual_z_axis_adjust);
    rig.act("resumeRun");
    assert!(!rig.machine.snapshot().manual_z_axis_adjust, "Resume finishes the tool change, not just the hold");
    assert_eq!(rig.machine.snapshot().upload_flag, 1);
}

#[test]
fn a_move_while_held_is_refused_until_resume_or_stop() {
    let mut rig = held();
    let refused = rig.act("home");
    assert!(alerts(&refused)[0].starts_with("The controller paused with other lines waiting"), "{refused:?}");
    assert!(written(&refused).is_empty());
    assert!(written(&rig.act("stopRun")).contains(&"!".to_string()));
    assert_eq!(rig.machine.snapshot().upload_flag, 0);
    rig.advance(300);
    rig.rx(STILL);
    assert!(alerts(&rig.act("home")).is_empty(), "Stop ends the hold");
}

#[test]
fn an_m0_on_a_feed_hold_build_pauses_and_resumes_as_before() {
    let mut rig = planner();
    rig.rx("Firmware Version 51.31");
    rig.rx(FEED_HOLD);
    start(&mut rig, &["G1 X1 F600", "M0", "G1 X3"]);
    ["ok", "ok N5"].iter().for_each(|line| {
        rig.rx(line);
    });
    rig.rx("Maslow Paused");
    assert_eq!(rig.machine.snapshot().pause_button, PauseButton::Resume);
    assert_eq!(written(&rig.act("resumeRun")).first().map(String::as_str), Some("~"));
    assert_eq!(rig.machine.snapshot().upload_flag, 1);
}

#[test]
fn the_ack_timeout_counts_from_the_resume() {
    let mut rig = planner();
    rig.rx("Firmware Version 51.31");
    rig.rx(FEED_HOLD);
    let long = "G1 X100.123456 Y200.123456 Z-1.234567 F1000";
    rig.machine.load_gcode(&format!("{long}\n{long}\n{long}\n{long}\n"));
    rig.act("startRun");
    rig.advance(100);
    rig.act("pauseRun");
    rig.rx("ok");
    rig.advance(1100);
    assert_eq!(written(&rig.act("resumeRun")), ["~"], "the ring is full");
    rig.rx("ok");
    assert!(written(&rig.rx(&report(0, 0, 127))).is_empty());
}
