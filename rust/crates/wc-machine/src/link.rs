//! The serial link (B1-B8): opening the port, the boot handshake, flow control, Stop's resync and the line
//! classifier's consequences. Python split this between `serialPortThread.py` and `messageProcessor.py`.

use std::time::Duration;

use wc_firmware::boot::{
    BAUDS, BOOT_BANNER_WINDOW_MS, EEPROM_READ_FAIL, EEPROM_REWRITE_NOTICE, board_banner, ends_boot, is_boot_banner,
    other_baud,
};
use wc_firmware::planner::{FEED_FORWARD_KEY, PLANNER_KEYS};
use wc_firmware::settings::{Sync, reinitialises_axes, setting_key, sync_reported};
use wc_firmware::{Reply, classify, split_glued};
use wc_gcode::firmware_gcode::{only_selects_tool, tool_change_line};
use wc_gcode::sanitise::{LineProblem, problem_with, sanitise};
use wc_gcode::shift::positioning_set_by;
use wc_protocol::main::{ActivateModal, Alarm, ControllerMessage, PauseButton, Units};

use crate::alarm::survives_alarm;
use crate::arcs::Sled;
use crate::clearance::BitHeight;
use crate::gpio::Led;
use crate::job::{Flow, blank, pause_button};
use crate::lost::Watch;
use crate::machine::{Controller, Effect, Link, Machine, Probe, Queued, alert, broadcast};
use serde_json::Value;

/// The 5 s poller Python used to reopen the port.
pub const RECONNECT: Duration = Duration::from_secs(5);
pub const RESYNC_DELAY: Duration = Duration::from_millis(250);
/// Longer than a reset takes to print its banner, shorter than the link timeout.
pub const BOOT_WAIT: Duration = Duration::from_secs(3);
/// No line at all for this long means the link is gone; the firmware reports status every 200 ms.
pub const LINK_TIMEOUT: Duration = Duration::from_secs(5);

const TOUCH_Z_FAILED: &str =
    "The probe did not touch the plate, so Z was not zeroed. Check the plate and its clip, then try again.";
const NOT_ZEROED: &str = "Probe finished but Z was not zeroed. The controller may have no Z axis attached, or Z was \
                          already at the probe's depth. Set Z before cutting.";
const PROBE_TITLE: &str = "Touch Z Failed";
const CONNECTION_LOST: &str = "Message: USB connection lost. This has likely caused the machine to loose it's \
                               calibration, which can cause erratic behavior. It is recommended to stop the program, \
                               remove the sled, and perform the chain calibration process. Press Continue to \
                               override and proceed with the cut.";
const RESTARTED: &str = "The controller restarted, so the job was stopped. Check the sled before starting again.";
const RESTARTED_PAUSED: &str = "The controller restarted while the job was paused. Check the sled before \
                                pressing Resume, which returns to the first line the controller lost.";

fn controller_message(text: &str) -> Effect {
    broadcast(&ControllerMessage(text.into()))
}

impl Machine {
    pub(crate) fn port_opened(&mut self, port: String, now: Duration, effects: &mut Vec<Effect>) {
        self.controller = Controller::new(now);
        self.planner = false;
        self.feed_forward = false;
        self.peak_error = false;
        self.feed_hold = false;
        self.controller.boot_deadline = Some(now + BOOT_WAIT);
        self.controller.buffering = self.settings.number("Maslow Settings", "bufferOn") != 0.0;
        self.job.controller_reset();
        self.bit = BitHeight::new();
        self.sled = Sled::new();
        effects.push(controller_message(&format!("Connected on port {port}")));
        self.link = Link::Connected { port };
        effects.push(broadcast(&self.connection_status()));
    }

    /// The port is gone: a running job stops, since the lines in the controller's buffer were lost.
    pub(crate) fn link_lost(&mut self, why: &str, now: Duration, effects: &mut Vec<Effect>) {
        if !matches!(self.link, Link::Connected { .. }) {
            return;
        }
        tracing::warn!(why, "controller link lost");
        self.queue_stop("The controller's connection was lost.", effects);
        if self.job.flow.in_job() {
            effects.push(broadcast(&ActivateModal::titled_alert("Connection Lost", CONNECTION_LOST)));
            self.pause_for_lost_link(effects);
        } else {
            effects.push(broadcast(&Alarm { message: "Alarm: Connection Failed or Invalid Firmware".into() }));
        }
        self.probing = false;
        self.bit.lost();
        self.link = Link::Disconnected { retry_at: now + RECONNECT };
        effects.push(Effect::ClosePort);
        effects.push(broadcast(&self.connection_status()));
    }

    pub(crate) fn tick(&mut self, now: Duration, effects: &mut Vec<Effect>) {
        self.upgrade_tick(now, effects);
        if let Link::Disconnected { retry_at } = self.link
            && now >= retry_at
        {
            let port =
                self.fixed_port.clone().unwrap_or_else(|| self.settings.text_or_empty("Maslow Settings", "COMport"));
            self.link = match port.is_empty() {
                true => Link::Disconnected { retry_at: now + RECONNECT },
                false => {
                    effects.push(Effect::OpenPort(port, self.port_baud()));
                    Link::Opening
                }
            };
        }
        if !matches!(self.link, Link::Connected { .. }) {
            return;
        }
        if now.saturating_sub(self.controller.last_line) > LINK_TIMEOUT {
            return self.link_lost("no controller line for 5 s", now, effects);
        }
        let controller = &mut self.controller;
        if controller.boot_deadline.is_some_and(|deadline| now >= deadline) {
            self.baud_retry = !self.controller.heard && !self.baud_retry;
            if self.baud_retry {
                return self.reopen_at_the_other_baud(effects);
            }
            tracing::info!("no boot message from the controller; connecting anyway");
            self.restart_not_seen(effects);
            self.handshake(now);
            self.controller.ready = true;
        }
        let controller = &mut self.controller;
        if controller.boot_in_progress && controller.last_banner.is_some_and(|at| now.saturating_sub(at) > BOOT_WAIT) {
            controller.boot_in_progress = false;
            controller.ready = true;
        }
        if controller.resync_after.is_some_and(|after| now >= after) {
            controller.caught_up = true;
        }
    }

    /// The `controllerBaud` that last brought an answer, or the other rate while that one is retried.
    pub(crate) fn port_baud(&self) -> u32 {
        let saved = self.settings.number("Computed Settings", "controllerBaud") as u32;
        let saved = if BAUDS.contains(&saved) { saved } else { BAUDS[0] };
        if self.baud_retry { other_baud(saved) } else { saved }
    }

    /// Nothing the firmware prints came in `BOOT_WAIT`, so it may talk at the other rate; reopening resets it.
    fn reopen_at_the_other_baud(&mut self, effects: &mut Vec<Effect>) {
        let Link::Connected { port } = std::mem::replace(&mut self.link, Link::Opening) else {
            return;
        };
        let baud = self.port_baud();
        tracing::info!(baud, "nothing from the controller; reopening at the other baud");
        effects.push(Effect::ClosePort);
        effects.push(broadcast(&self.connection_status()));
        effects.push(Effect::OpenPort(port, baud));
    }

    fn baud_heard(&mut self) {
        self.controller.heard = true;
        let baud = self.port_baud();
        self.baud_retry = false;
        if self.port_baud() != baud {
            self.set_setting("Computed Settings", "controllerBaud", Value::from(baud));
        }
    }

    /// B2: on each boot ask for the version, then units, G90 and `$$`; the sync after it writes what differs.
    fn handshake(&mut self, now: Duration) {
        self.upgrade_restarted(now);
        let units = if self.units() == Units::Inches { "G20 " } else { "G21 " };
        let line = |text: &str| Queued::Line { text: text.into(), boot: true };
        let controller = &mut self.controller;
        controller.boot_deadline = None;
        controller.queue.clear();
        controller.queue.extend([line("B05 "), line(units), line("G90 "), line("$$"), Queued::SettingsSync]);
    }

    fn boot(&mut self, now: Duration, effects: &mut Vec<Effect>) {
        tracing::info!("controller boot");
        self.queue_stop("The controller restarted.", effects);
        if matches!(self.job.flow, Flow::Streaming | Flow::Draining) {
            effects.push(alert(RESTARTED));
            self.end_job();
        } else if self.job.flow.in_job() && self.controller.boot_deadline.is_none() {
            effects.push(alert(RESTARTED_PAUSED));
        }
        self.rewind_job(effects);
        self.job.paused_at = None;
        let (eeprom_reset, buffering) = (self.controller.eeprom_reset, self.controller.buffering);
        self.controller = Controller { eeprom_reset, buffering, ..Controller::new(now) };
        // Its B05 says again whether it numbers lines; until then it does not.
        self.planner = false;
        self.feed_forward = false;
        self.peak_error = false;
        self.feed_hold = false;
        self.rewrite_notice = false;
        self.job.controller_reset();
        self.bit = BitHeight::new();
        self.sled = Sled::new();
        self.probing = false;
        self.restart_booted();
        self.handshake(now);
    }

    fn watch_for_boot(&mut self, line: &str, now: Duration, effects: &mut Vec<Effect>) {
        if line.contains(EEPROM_REWRITE_NOTICE) {
            self.rewrite_notice = true;
        }
        if !is_boot_banner(line) {
            return;
        }
        self.board = board_banner(line).or(self.board.take());
        let window = Duration::from_millis(BOOT_BANNER_WINDOW_MS);
        let last = self.controller.last_banner;
        if !self.controller.boot_in_progress || last.is_none_or(|at| now.saturating_sub(at) > window) {
            self.boot(now, effects);
        }
        self.controller.boot_in_progress = !ends_boot(line);
        self.controller.last_banner = Some(now);
        self.upgrade_banner(line, now, effects);
    }

    pub(crate) fn controller_line(&mut self, text: &str, now: Duration, effects: &mut Vec<Effect>) {
        if !matches!(self.link, Link::Connected { .. }) {
            return;
        }
        self.controller.last_line = now;
        effects.push(Effect::Log(text.to_string()));
        split_glued(text).iter().for_each(|line| self.one_line(line, now, effects));
    }

    fn one_line(&mut self, line: &str, now: Duration, effects: &mut Vec<Effect>) {
        self.watch_for_boot(line, now, effects);
        if self.controller.boot_deadline.is_some() && line == "ok" {
            // A board that did not reset on open, answering all the same.
            self.restart_not_seen(effects);
            self.handshake(now);
        }
        if line.contains(EEPROM_READ_FAIL) {
            self.controller.eeprom_reset = true;
            if !self.controller.queue.contains(&Queued::SettingsSync) {
                let read = Queued::Line { text: "$$".into(), boot: true };
                self.controller.queue.extend([read, Queued::SettingsSync]);
            }
        }
        if line == "z axis zeroed"
            && let Some(probe) = self.controller.probe.as_mut()
        {
            probe.zeroed = true;
        }
        self.z_limit_line(line);
        if line == "position loaded at:" {
            self.controller.stop_reload = false;
        }
        let reply = classify(line);
        if !self.controller.heard && (is_boot_banner(line) || !matches!(reply, Reply::Other(_) | Reply::Misread(_))) {
            self.baud_heard();
        }
        self.acknowledge(line, &reply, now, effects);
        if !self.planner {
            self.watch_for_lost_line(&reply, now, effects);
        }
        self.react(line, reply, now, effects);
    }

    fn acknowledge(&mut self, line: &str, reply: &Reply, now: Duration, effects: &mut Vec<Effect>) {
        let controller = &mut self.controller;
        if controller.resync_after.is_some() {
            if line.starts_with('<') && controller.caught_up {
                controller.resync_after = None;
                controller.accounting.clear();
                controller.ready = true;
            }
            return;
        }
        if controller.boot_in_progress || !matches!(reply, Reply::Ok | Reply::Error(_) | Reply::OkLine(_)) {
            return;
        }
        controller.ready = true;
        let acked = match reply {
            Reply::OkLine(number) => self.numbered_ack(Some(*number), now),
            Reply::Error(_) if self.controller.numbered.holds() => self.numbered_ack(None, now),
            _ => Vec::from_iter(self.controller.accounting.acked()),
        };
        if matches!(reply, Reply::Error(_)) {
            self.numbered_freed(acked.last());
        }
        let controller = &mut self.controller;
        controller.watch.acked(acked.last());
        if controller.accounting.is_empty() {
            self.bit.settled();
            self.sled.settled();
        }
        acked.iter().for_each(|sent| self.pacing_acked(Some(sent), now));
        // Identity, not position: a `~` sent mid-probe is acked first with an entry of its own.
        let answered = self.controller.probe.take_if(|probe| acked.iter().any(|sent| sent.id == probe.id));
        if let Some(probe) = answered {
            self.probe_answered(probe, matches!(reply, Reply::Ok | Reply::OkLine(_)), effects);
        }
    }

    /// A touch zeroes Z; a miss stops the firmware (`sys.stop`), so a job waits at the probe for Play to try again.
    fn probe_answered(&mut self, probe: Probe, ok: bool, effects: &mut Vec<Effect>) {
        self.probing = false;
        if ok && probe.zeroed {
            self.bit.zeroed();
            self.z_zero_changed();
        } else {
            self.bit.lost();
        }
        match (ok, probe.zeroed, probe.index) {
            (true, true, Some(_)) => {
                self.job.z_target = 0.0;
                if let Some((_, z)) = self.job.paused_at.as_mut() {
                    *z = 0.0;
                }
            }
            (true, true, None) => {}
            (true, false, _) => {
                self.queue_stop("Touch Z finished without zeroing Z.", effects);
                effects.push(broadcast(&ActivateModal::titled_alert(PROBE_TITLE, NOT_ZEROED)));
                self.pause_run(effects);
            }
            (false, _, index) => {
                self.queue_stop("Touch Z failed.", effects);
                effects.push(broadcast(&ActivateModal::titled_alert(PROBE_TITLE, TOUCH_Z_FAILED)));
                if let Some(index) = index.filter(|_| self.job.flow.in_job()) {
                    self.index = index;
                    self.job.flow = Flow::Held;
                    self.job.paused_at = None;
                    self.push_gcode_position(effects);
                    effects.push(pause_button(PauseButton::Resume));
                    self.leds.light(Led::Pause);
                }
            }
        }
    }

    /// What a line means beyond its ack: the messageProcessor's state changes and the UIProcessor's pushes.
    fn react(&mut self, line: &str, reply: Reply, now: Duration, effects: &mut Vec<Effect>) {
        match reply {
            Reply::Ok | Reply::OkLine(_) => {}
            Reply::Resend(from) => self.resend_requested(from, now),
            Reply::Status(status) => self.status_report(status, now, effects),
            Reply::Misread(text) => tracing::debug!(text, "misread controller report"),
            Reply::PositionError(error) => {
                self.planner_report(error.planner, error.space, now, effects);
                self.position_error(error, effects);
            }
            Reply::Setting { key, value } => self.reported_setting(line, key, value, effects),
            Reply::Measured(mm) if self.upgrade.collects_chains() => self.upgrade_measured(mm),
            Reply::Measured(mm) => self.measured(mm, now, effects),
            Reply::FakeServo(on) => self.fake_servo = on,
            Reply::MaslowPaused => self.firmware_paused(now, effects),
            Reply::ToolChange { tool } => self.tool_change_prompt(line, tool, effects),
            Reply::Message(text) => self.controller_notice(&text, effects),
            Reply::Alarm(text) => {
                self.halt(now, effects);
                let message = match text {
                    _ if text.contains("The sled is not keeping up") => "Alarm: Sled Not Keeping Up".into(),
                    _ if text.contains("Position Lost") => "Alarm: Position Lost.  Reset Chains.".into(),
                    other => other,
                };
                self.latch_alarm(message, true, effects);
            }
            Reply::BufferOverflow => {
                self.halt(now, effects);
                self.latch_alarm("Alarm: Controller Buffer Overflow".into(), true, effects);
            }
            Reply::FirmwareVersion(version) => {
                effects.push(self.alarm_after_boot());
                effects.push(controller_message(line));
                self.firmware_version = version.unwrap_or(self.firmware_version);
                self.planner = false;
                self.feed_forward = false;
                self.peak_error = false;
                self.feed_hold = false;
                if let Some(version) = version {
                    self.upgrade_version(version, now, effects);
                }
            }
            Reply::Capabilities(words) => {
                self.planner = words.iter().any(|word| word == "planner");
                self.feed_forward = words.iter().any(|word| word == "feed-forward");
                self.peak_error = words.iter().any(|word| word == "peak-error");
                self.feed_hold = words.iter().any(|word| word == "feed-hold");
                effects.push(controller_message(line));
                self.upgrade_capabilities(now, effects);
            }
            Reply::Error(_) | Reply::Other(_) => {
                if matches!(reply, Reply::Error(_)) {
                    self.park_cancelled();
                }
                self.upgrade_report(line);
                if !self.pid_line(line, now, effects) && !line.is_empty() {
                    effects.push(controller_message(line));
                }
            }
        }
    }

    /// `Message:` lines hold the job: the firmware likely pauses next.
    fn controller_notice(&mut self, text: &str, effects: &mut Vec<Effect>) {
        self.hold_streaming();
        let body = text.get(9..).unwrap_or_default();
        if text.contains("adjust Z-Axis") {
            self.manual_z_prompt();
            self.z_zero_changed();
            effects.push(broadcast(&ActivateModal::notification(body, true)));
        } else if text.contains("Unable to find valid") {
            // Setting the sprockets to zero reports a zero chain length, which is expected.
            if !(text.contains("lengths 0.00") || text.contains(", 0.00")) {
                self.unplaceable_sled(text.into(), effects);
            }
        } else {
            effects.push(broadcast(&ActivateModal::notification(body, false)));
        }
    }

    fn reported_setting(&mut self, line: &str, key: u32, value: f64, effects: &mut Vec<Effect>) {
        self.z_limit_setting(key, value);
        if self.controller.queue.contains(&Queued::SettingsSync) {
            self.controller.reported.push((key, value));
            return self.upgrade_setting(line, None);
        }
        let sync = sync_reported(&self.settings, self.firmware_version, key, value);
        self.upgrade_setting(line, if let Sync::Rewrite(text) = &sync { Some(text) } else { None });
        let written = match sync {
            Sync::Adopt { section, key, value, repair } => {
                self.set_setting(&section, &key, value);
                repair
            }
            Sync::Rewrite(line) if self.controller.reinit_suppressed && reinitialises_axes(&line) => None,
            Sync::Rewrite(line) => Some(line),
            Sync::Agrees => None,
        };
        if let Some(text) = written {
            self.announce_writes(std::slice::from_ref(&text), &[(key, value)], effects);
            self.controller.queue.push_back(Queued::Line { text, boot: false });
        }
    }

    /// The firmware stops itself on these and never acks the lines it held (B6).
    fn halt(&mut self, now: Duration, effects: &mut Vec<Effect>) {
        self.rewind_job(effects);
        if self.job.flow.in_job() {
            self.job.flow = Flow::Held;
        }
        self.await_resync(now);
    }

    /// The controller flushed its buffer, but acks sent before it did may still be in flight.
    pub(crate) fn await_resync(&mut self, now: Duration) {
        let controller = &mut self.controller;
        controller.accounting.clear();
        controller.numbered.flushed();
        controller.watch = Watch::default();
        controller.probe = None;
        controller.ready = false;
        controller.resync_after = Some(now + RESYNC_DELAY);
        controller.caught_up = false;
        self.job.feed_held = false;
        self.probing = false;
        self.bit.lost();
        self.sled.lost();
    }

    pub(crate) fn realtime(&mut self, text: &str, now: Duration, effects: &mut Vec<Effect>) {
        if !matches!(self.link, Link::Connected { .. }) {
            return;
        }
        let message = format!("{text}\n");
        effects.push(Effect::Realtime(message.clone().into_bytes()));
        effects.push(Effect::Log(format!("Sent: {text}")));
        self.controller.last_write = Some(now);
        self.controller.paced_until = None;
        self.controller.watch.realtime_written();
        if text == "!" {
            self.await_resync(now);
        } else {
            self.controller.accounting.realtime_sent(message.len());
            self.controller.ready = false;
        }
    }

    pub(crate) fn write(&mut self, text: &str, index: Option<usize>, now: Duration, effects: &mut Vec<Effect>) -> u64 {
        let message = format!("{text}\n");
        let idle = self.controller.accounting.is_empty();
        let id = match self.planner {
            true => self.write_numbered(text, index, now, effects),
            false => self.controller.accounting.sent(&message, index),
        };
        if let Some(index) = index {
            self.pacing_written(id, index, self.controller.last_write, now);
        }
        self.controller.ready = false;
        self.controller.last_write = Some(now);
        self.controller.paced_until = None;
        self.controller.watch.written(idle, now);
        if let Some(mode) = positioning_set_by(&message) {
            self.positioning = mode;
        }
        self.follow_z_rename(text);
        self.bit.written(text);
        self.sled.written(text);
        let setting = text.strip_prefix('$').and_then(|setting| setting.split_once('='));
        if let Some((key, value)) = setting.and_then(|(key, value)| Some((key.parse().ok()?, value.trim()))) {
            self.kinematics.update_setting(key, value);
        }
        if !self.planner {
            effects.push(Effect::Write(message.into_bytes()));
            effects.push(Effect::Log(format!("Sent: {text}")));
        }
        id
    }

    /// Connected, not resyncing and not held by a `Delay`.
    fn may_write(&self, now: Duration) -> bool {
        let controller = &self.controller;
        matches!(self.link, Link::Connected { .. })
            && controller.resync_after.is_none()
            && controller.hold_until.is_none_or(|until| now >= until)
            && !controller.numbered.holds()
    }

    /// The `linePacingMode` and `linePacingGapMs` settings decide (`pacing.rs`).
    fn paced(&mut self, now: Duration) -> bool {
        if self.planner {
            return true;
        }
        let controller = &mut self.controller;
        self.stats.pacing().due(controller.last_write, &mut controller.paced_until, now)
    }

    /// The controller has acked everything: a queued command, or an unbuffered job line, may go.
    fn can_write(&self, now: Duration) -> bool {
        self.may_write(now) && self.controller.accounting.is_empty() && self.controller.ready
    }

    /// Buffered, a job line goes whenever it fits the controller's free bytes.
    fn can_stream(&self, now: Duration) -> bool {
        let room = match self.controller.buffering || self.planner {
            true => self.next_line_fits(),
            false => self.controller.accounting.is_empty() && self.controller.ready,
        };
        self.job.flow == Flow::Streaming
            && !self.alarm_held()
            && !self.probing
            && !self.z_limits_awaited()
            && !self.gcode.is_empty()
            && self.controller.queue.is_empty()
            && self.may_write(now)
            && room
    }

    /// Writes whatever the controller has room for: a queued command first, else the job's next line.
    pub(crate) fn pump(&mut self, now: Duration, effects: &mut Vec<Effect>) {
        if matches!(self.link, Link::Connected { .. }) && self.controller.resync_after.is_none() {
            self.resend(now, effects);
        }
        self.take_unwritten();
        while self.can_write(now) {
            if self.restart_due() {
                return self.restart_controller(now, effects);
            }
            let Some(next) = self.controller.queue.pop_front() else {
                break;
            };
            if self.alarm_held() && !survives_alarm(&next) {
                tracing::warn!(?next, "dropped: an alarm holds the controller");
                continue;
            }
            let written = match next {
                Queued::SettingsSync => {
                    self.expand_settings_sync(effects);
                    false
                }
                Queued::Line { text, boot } if !self.paced(now) => {
                    self.controller.queue.push_front(Queued::Line { text, boot });
                    return;
                }
                Queued::Line { text, .. } => self.send_queued(&text, now, effects),
                Queued::Delay(wait) => {
                    self.controller.hold_until = Some(now + wait);
                    false
                }
                Queued::Mark(mark) => {
                    self.mark(mark, effects);
                    false
                }
                // While it waits, nothing after it may go.
                Queued::Raise(raise) => self.expand_raise(raise, now, effects),
                Queued::Advance => {
                    self.queue_go(now, effects);
                    false
                }
                Queued::FileDone => {
                    self.end_job();
                    false
                }
            };
            if written {
                return;
            }
        }
        self.take_unwritten();
        if self.can_stream(now) && !self.controller.axes_reinitialised && self.paced(now) {
            self.send_next_line(now, effects);
        }
    }

    /// Queued lines with nothing left to write once G90.1 and G91.1 are left out (a restart's arc-centre mode) only
    /// set that mode, so they need not wait for the controller's acks.
    fn take_unwritten(&mut self) {
        while let Some(Queued::Line { text, .. }) = self.controller.queue.front() {
            let command = sanitise(text);
            if blank(&command) || !self.sled.convert(&command, [0.0; 2]).is_ok_and(|line| blank(&line)) {
                break;
            }
            self.sled.sent(&command);
            self.controller.queue.pop_front();
        }
    }

    /// `_sendQueuedCommand`: false when the command was dropped instead of written.
    fn send_queued(&mut self, command: &str, now: Duration, effects: &mut Vec<Effect>) -> bool {
        let command = sanitise(command);
        if command.is_empty() {
            return false;
        }
        let command = format!("{command} ");
        let to_send = tool_change_line(&command, self.job.next_tool, self.job.tool).line;
        let checked = self
            .sled
            .convert(&to_send, [0.0; 2])
            .and_then(|line| problem_with(&line).or_else(|| self.z_limit_problem(&line)).map_or(Ok(line), Err));
        let to_send = match checked {
            Ok(line) => line,
            Err(problem) => {
                let reason = format!("That command {}", problem.reason());
                effects.push(broadcast(&ActivateModal::titled_alert(&format!("Command {}", problem.title()), &reason)));
                self.probing = self.probing && !command.contains("G38.2");
                if matches!(problem, LineProblem::ZLimit { .. }) {
                    self.drop_after_z_refusal(effects);
                }
                return false;
            }
        };
        self.manage_tool_change(&command);
        self.sled.sent(&command);
        let command = to_send;
        let unplanned = setting_key(&command).is_some_and(|key| {
            (!self.planner && PLANNER_KEYS.contains(&key)) || (!self.feed_forward && key == FEED_FORWARD_KEY)
        });
        if blank(&command) || only_selects_tool(&command) || unplanned || !self.may_reinitialise(&command, effects) {
            return false;
        }
        let id = self.write(&command, None, now, effects);
        self.controller.axes_reinitialised |= reinitialises_axes(&command);
        if command.starts_with("$RST") {
            // The firmware never acks a reset of its EEPROM.
            self.controller.accounting.acked();
            self.controller.ready = true;
        }
        self.track_probe(&command, id, None);
        self.follow_units_in(&command, effects);
        true
    }

    pub(crate) fn track_probe(&mut self, line: &str, id: u64, index: Option<usize>) {
        if line.contains("G38.2") {
            self.controller.probe = Some(Probe { id, index, zeroed: false });
            self.probing = true;
        }
    }

    pub(crate) fn queue(&mut self, lines: impl IntoIterator<Item = String>) {
        self.controller.queue.extend(lines.into_iter().map(|text| Queued::Line { text, boot: false }));
    }

    /// Stop drops what the user queued and any wait; the boot's handshake and settings sync still go out.
    pub(crate) fn drop_user_commands(&mut self) {
        self.controller.queue.retain(|queued| {
            matches!(queued, Queued::Line { boot: true, .. } | Queued::SettingsSync | Queued::Mark(_))
        });
        self.controller.hold_until = None;
        self.controller.paced_until = None;
        self.controller.raise_deadline = None;
    }

    pub(crate) fn ports_found(&mut self, ports: Vec<String>, effects: &mut Vec<Effect>) {
        self.ports = if ports.is_empty() { vec!["None".into()] } else { ports };
        effects.push(broadcast(&wc_protocol::settings::UpdatePorts(self.ports.clone())));
    }
}
