//! The RCA remote, as the board reports it: which button a NEC frame is,
//! how frames fold into presses, and which frames of a press are published.
//!
//! No hardware here, so it is tested on the host (`make test`). The firmware
//! feeds it decoded frames from the GPIO interrupt and acts on what it says.
//!
//! # What gets published
//!
//! - **The first frame of a press**, always, with `repeat: 0`. That covers
//!   frames from buttons that aren't in the table too, as `unknown`.
//! - **Held repeats** only for buttons it makes sense to hold (volume up
//!   and down), and only every Nth one ([`publishable`]). That keeps the
//!   volume ramp at the speed Node-RED had (it published `repeat % 3 == 0`).
//! - **Never** repeats of power, mute or an unknown button: a held power
//!   button is one press.
//!
//! This depends on NEC's repeat timing, so it is decided on the board, and
//! Home Assistant never has to know about it.

#![no_std]

use core::fmt;

/// Frames of the same command closer together than this are one held press.
/// NEC resends a repeat frame about every 108 ms while a button is down; the
/// old Linux bridge used the same 200 ms window.
pub const REPEAT_GAP_US: u64 = 200_000;

/// The default for `[ir] hold_repeat_every`.
pub const DEFAULT_HOLD_REPEAT_EVERY: u16 = 3;

/// A button on the RCA remote.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    /// Power, which the remote sends as one toggle for both directions.
    PowerToggle,
    VolumeUp,
    VolumeDown,
    /// Mute (a toggle on the receiver).
    Mute,
}

impl Button {
    /// Maps a decoded NEC address/command pair to a button, or `None` for a
    /// frame from any other button or remote.
    ///
    /// The pairs are the codes the old Linux bridge matched on, split back
    /// out of the lirc scan codes it saw: the kernel packs a standard NEC
    /// frame as `addr << 8 | cmd`, so `0xA05F` is address `0xA0`, command
    /// `0x5F`. Mute came through as the extended scan code `0x010014`, so
    /// that button is sent from address `0x01`, not `0xA0`.
    pub fn from_nec(addr: u8, cmd: u8) -> Option<Button> {
        match (addr, cmd) {
            (0xa0, 0x5f) => Some(Button::PowerToggle),
            (0xa0, 0x40) => Some(Button::VolumeUp),
            (0xa0, 0x5d) => Some(Button::VolumeDown),
            (0x01, 0x14) => Some(Button::Mute),
            _ => None,
        }
    }

    /// The `event_type` Home Assistant sees.
    pub fn event_type(self) -> &'static str {
        match self {
            Button::PowerToggle => "power_toggle",
            Button::VolumeUp => "volume_up",
            Button::VolumeDown => "volume_down",
            Button::Mute => "mute",
        }
    }

    /// The name `GET /api/v1/ir` and the console use (as `rooms/basement` did).
    pub fn as_str(self) -> &'static str {
        match self {
            Button::PowerToggle => "PowerToggle",
            Button::VolumeUp => "VolumeUp",
            Button::VolumeDown => "VolumeDown",
            Button::Mute => "Mute",
        }
    }

    /// Whether a held button is reported as it repeats.
    pub fn holdable(self) -> bool {
        matches!(self, Button::VolumeUp | Button::VolumeDown)
    }
}

/// The `event_type` of a frame that isn't in the table.
pub const UNKNOWN: &str = "unknown";

/// Every `event_type`, in the order discovery lists them.
pub const EVENT_TYPES: [&str; 5] = ["power_toggle", "volume_up", "volume_down", "mute", UNKNOWN];

/// One decoded NEC frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Frame {
    pub addr: u8,
    pub cmd: u8,
    /// A NEC repeat frame rather than a full one.
    pub repeat: bool,
    /// Monotonic microseconds at which it was decoded.
    pub at_us: u64,
}

/// A frame placed within its press.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Press {
    pub addr: u8,
    pub cmd: u8,
    pub button: Option<Button>,
    /// 0 for the frame that started the press, then 1, 2, … for each frame
    /// folded into it.
    pub repeat: u32,
}

impl Press {
    /// Whether this frame started a new press.
    pub fn is_new(&self) -> bool {
        self.repeat == 0
    }

    /// The event to publish for this frame, if it is one.
    pub fn event(&self, hold_repeat_every: u16) -> Option<Event> {
        publishable(self.button, self.repeat, hold_repeat_every).then_some(Event {
            button: self.button,
            addr: self.addr,
            cmd: self.cmd,
            repeat: self.repeat,
        })
    }
}

/// Folds frames into presses.
#[derive(Clone, Copy, Default, Debug)]
pub struct Tracker {
    last: Option<Last>,
}

#[derive(Clone, Copy, Debug)]
struct Last {
    addr: u8,
    cmd: u8,
    at_us: u64,
    repeat: u32,
}

impl Tracker {
    pub const fn new() -> Self {
        Tracker { last: None }
    }

    /// Places `frame` in a press: the one before it, if it is the same
    /// button and either a NEC repeat frame or within [`REPEAT_GAP_US`] of
    /// the last frame, or a new one.
    pub fn frame(&mut self, frame: Frame) -> Press {
        let repeat = match self.last {
            Some(last)
                if last.addr == frame.addr
                    && last.cmd == frame.cmd
                    && (frame.repeat || frame.at_us.saturating_sub(last.at_us) < REPEAT_GAP_US) =>
            {
                last.repeat.saturating_add(1)
            }
            _ => 0,
        };
        self.last = Some(Last {
            addr: frame.addr,
            cmd: frame.cmd,
            at_us: frame.at_us,
            repeat,
        });
        Press {
            addr: frame.addr,
            cmd: frame.cmd,
            button: Button::from_nec(frame.addr, frame.cmd),
            repeat,
        }
    }
}

/// Whether frame `repeat` of a press of `button` is published.
///
/// The first frame always is. After that, only holdable buttons, and only
/// every `hold_repeat_every`th frame (0 turns held repeats off).
pub fn publishable(button: Option<Button>, repeat: u32, hold_repeat_every: u16) -> bool {
    if repeat == 0 {
        return true;
    }
    let every = u32::from(hold_repeat_every);
    every != 0 && button.is_some_and(Button::holdable) && repeat.is_multiple_of(every)
}

/// A button press as Home Assistant's MQTT `event` entity takes it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Event {
    pub button: Option<Button>,
    pub addr: u8,
    pub cmd: u8,
    pub repeat: u32,
}

impl Event {
    pub fn event_type(&self) -> &'static str {
        self.button.map(Button::event_type).unwrap_or(UNKNOWN)
    }
}

/// The JSON payload: `{"event_type":"volume_up","repeat":3}`, plus the NEC
/// `address` and `command` for an unknown button, so it can be mapped from
/// Home Assistant's logbook.
impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            r#"{{"event_type":"{}","repeat":{}"#,
            self.event_type(),
            self.repeat
        )?;
        if self.button.is_none() {
            write!(f, r#","address":{},"command":{}"#, self.addr, self.cmd)?;
        }
        f.write_str("}")
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::format;
    use std::vec::Vec;

    use super::*;

    const POWER: (u8, u8) = (0xa0, 0x5f);
    const VOL_UP: (u8, u8) = (0xa0, 0x40);

    fn frame((addr, cmd): (u8, u8), repeat: bool, at_ms: u64) -> Frame {
        Frame {
            addr,
            cmd,
            repeat,
            at_us: at_ms * 1000,
        }
    }

    /// A press held for `repeats` NEC repeat frames, 108 ms apart, from `at_ms`.
    fn hold(button: (u8, u8), at_ms: u64, repeats: u64) -> Vec<Frame> {
        let mut frames = std::vec![frame(button, false, at_ms)];
        for i in 1..=repeats {
            frames.push(frame(button, true, at_ms + 40 + i * 108));
        }
        frames
    }

    fn events(frames: &[Frame], every: u16) -> Vec<Event> {
        let mut tracker = Tracker::new();
        frames
            .iter()
            .filter_map(|&f| tracker.frame(f).event(every))
            .collect()
    }

    #[test]
    fn table() {
        assert_eq!(Button::from_nec(0xa0, 0x5f), Some(Button::PowerToggle));
        assert_eq!(Button::from_nec(0xa0, 0x40), Some(Button::VolumeUp));
        assert_eq!(Button::from_nec(0xa0, 0x5d), Some(Button::VolumeDown));
        assert_eq!(Button::from_nec(0x01, 0x14), Some(Button::Mute));
        assert_eq!(Button::from_nec(0x01, 0x0d), None);
    }

    #[test]
    fn held_power_is_one_press() {
        let events = events(&hold(POWER, 0, 20), 3);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].button, Some(Button::PowerToggle));
        assert_eq!(events[0].repeat, 0);
    }

    #[test]
    fn held_volume_publishes_every_third_repeat() {
        let repeats: Vec<u32> = events(&hold(VOL_UP, 0, 10), 3)
            .iter()
            .map(|e| e.repeat)
            .collect();
        assert_eq!(repeats, [0, 3, 6, 9]);
    }

    #[test]
    fn hold_every_is_configurable_and_zero_turns_it_off() {
        assert_eq!(events(&hold(VOL_UP, 0, 4), 1).len(), 5);
        assert_eq!(events(&hold(VOL_UP, 0, 10), 0).len(), 1);
    }

    #[test]
    fn unknown_buttons_publish_only_the_first_frame() {
        let events = events(&hold((0x01, 0x0d), 0, 9), 3);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].button, None);
    }

    #[test]
    fn separate_presses_start_over() {
        let mut frames = hold(POWER, 0, 2);
        frames.extend(hold(POWER, 1000, 2));
        let events = events(&frames, 3);
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|e| e.repeat == 0));
    }

    #[test]
    fn full_frames_within_the_gap_fold_into_one_press() {
        // Some remotes resend the full frame rather than NEC repeats.
        let frames = [
            frame(POWER, false, 0),
            frame(POWER, false, 110),
            frame(POWER, false, 220),
        ];
        assert_eq!(events(&frames, 3).len(), 1);
    }

    #[test]
    fn a_different_button_is_a_new_press() {
        let frames = [frame(VOL_UP, false, 0), frame(POWER, false, 50)];
        let mut tracker = Tracker::new();
        assert!(tracker.frame(frames[0]).is_new());
        assert!(tracker.frame(frames[1]).is_new());
    }

    #[test]
    fn json() {
        let event = |button, addr, cmd, repeat| {
            format!(
                "{}",
                Event {
                    button,
                    addr,
                    cmd,
                    repeat
                }
            )
        };
        assert_eq!(
            event(Some(Button::PowerToggle), 0xa0, 0x5f, 0),
            r#"{"event_type":"power_toggle","repeat":0}"#
        );
        assert_eq!(
            event(Some(Button::VolumeUp), 0xa0, 0x40, 3),
            r#"{"event_type":"volume_up","repeat":3}"#
        );
        assert_eq!(
            event(None, 1, 13, 0),
            r#"{"event_type":"unknown","repeat":0,"address":1,"command":13}"#
        );
    }

    #[test]
    fn event_types_match_buttons() {
        for button in [
            Button::PowerToggle,
            Button::VolumeUp,
            Button::VolumeDown,
            Button::Mute,
        ] {
            assert!(EVENT_TYPES.contains(&button.event_type()));
        }
        assert!(EVENT_TYPES.contains(&UNKNOWN));
    }
}
