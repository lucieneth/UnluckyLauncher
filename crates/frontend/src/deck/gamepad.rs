//! Reads controllers. Steam gives the launcher a virtual one, which Linux lists as a joystick.

use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedReceiver;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadButton {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L1,
    R1,
    L2,
    R2,
    /// The right stick
    ScrollUp,
    ScrollDown,
    Menu,
}

impl PadButton {
    /// How long it is held until it counts again, and after that
    fn repeats(self) -> Option<(Duration, Duration)> {
        match self {
            PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right => Some((Duration::from_millis(380), Duration::from_millis(110))),
            PadButton::ScrollUp | PadButton::ScrollDown => Some((Duration::from_millis(16), Duration::from_millis(16))),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Pressed(PadButton),
    Released(PadButton),
}

const BUTTON: u8 = 1;
const AXIS: u8 = 2;

/// Turns what one joystick reports into buttons. `buttons` and `axes` are the kernel's codes by number.
struct Decoder {
    buttons: Vec<u16>,
    axes: Vec<u8>,
    /// Which way each axis is pushed
    pushed: Vec<i8>,
}

impl Decoder {
    const BTN_SOUTH: u16 = 0x130;
    const BTN_TL2: u16 = 0x138;
    const BTN_TR2: u16 = 0x139;

    fn new(buttons: Vec<u16>, axes: Vec<u8>) -> Self {
        let pushed = vec![0; axes.len()];
        Self { buttons, axes, pushed }
    }

    /// Some mice and motion sensors are joysticks too.
    fn is_gamepad(&self) -> bool {
        self.buttons.contains(&Self::BTN_SOUTH)
    }

    /// The state when the joystick is opened comes as events of other kinds, which are left out.
    fn decode(&mut self, kind: u8, number: u8, value: i16) -> Option<Change> {
        let number = usize::from(number);
        match kind {
            BUTTON => {
                let button = match *self.buttons.get(number)? {
                    Self::BTN_SOUTH => PadButton::A,
                    0x131 => PadButton::B,
                    0x133 => PadButton::X,
                    0x134 => PadButton::Y,
                    0x136 => PadButton::L1,
                    0x137 => PadButton::R1,
                    Self::BTN_TL2 => PadButton::L2,
                    Self::BTN_TR2 => PadButton::R2,
                    0x13b => PadButton::Menu,
                    0x220 => PadButton::Up,
                    0x221 => PadButton::Down,
                    0x222 => PadButton::Left,
                    0x223 => PadButton::Right,
                    _ => return None,
                };
                Some(if value != 0 { Change::Pressed(button) } else { Change::Released(button) })
            },
            AXIS => {
                let axis = *self.axes.get(number)?;
                if let 0x02 | 0x05 = axis {
                    return self.decode_trigger(number, axis, value);
                }
                // The left stick, the D-pad and the right stick
                let (negative, positive) = match axis {
                    0x00 | 0x10 => (PadButton::Left, PadButton::Right),
                    0x01 | 0x11 => (PadButton::Up, PadButton::Down),
                    0x04 => (PadButton::ScrollUp, PadButton::ScrollDown),
                    _ => return None,
                };
                let before = self.pushed[number];
                // Further to push than to let go, so that a stick held in between doesn't flicker
                let needed = if before == 0 { 18_000 } else { 11_000 };
                let now = if i32::from(value).abs() < needed { 0 } else { value.signum() as i8 };
                self.pushed[number] = now;
                let button = |way: i8| if way < 0 { negative } else { positive };
                match (before, now) {
                    (before, now) if before == now => None,
                    (before, 0) => Some(Change::Released(button(before))),
                    (_, now) => Some(Change::Pressed(button(now))),
                }
            },
            _ => None,
        }
    }

    /// A trigger rests at the lowest value. Controllers that have buttons for them as well are done with those.
    fn decode_trigger(&mut self, number: usize, axis: u8, value: i16) -> Option<Change> {
        if self.buttons.contains(&Self::BTN_TL2) {
            return None;
        }
        let button = if axis == 0x02 { PadButton::L2 } else { PadButton::R2 };
        let before = self.pushed[number] != 0;
        let now = value > if before { -16_000 } else { 0 };
        self.pushed[number] = now.into();
        match (before, now) {
            (false, true) => Some(Change::Pressed(button)),
            (true, false) => Some(Change::Released(button)),
            _ => None,
        }
    }
}

/// Repeats a held direction, and drops the second copy of a press when Steam's virtual controller and
/// the real one behind it are both visible.
#[derive(Default)]
struct Presses {
    held: Option<(PadButton, usize, Instant)>,
    last: Option<(PadButton, usize, Instant)>,
}

impl Presses {
    const SAME_PRESS: Duration = Duration::from_millis(40);

    fn change(&mut self, change: Change, pad: usize, now: Instant) -> Option<PadButton> {
        match change {
            Change::Pressed(button) => {
                if self.last.is_some_and(|(last, from, at)| last == button && from != pad && now - at < Self::SAME_PRESS) {
                    return None;
                }
                self.last = Some((button, pad, now));
                self.held = button.repeats().map(|(after, _)| (button, pad, now + after));
                Some(button)
            },
            Change::Released(button) => {
                if self.held.is_some_and(|(held, from, _)| held == button && from == pad) {
                    self.held = None;
                }
                None
            },
        }
    }

    fn unplugged(&mut self, pad: usize) {
        if self.held.is_some_and(|(_, from, _)| from == pad) {
            self.held = None;
        }
    }

    fn repeat(&mut self, now: Instant) -> Option<PadButton> {
        let (button, _, at) = self.held.as_mut()?;
        if now < *at {
            return None;
        }
        *at = now + button.repeats().map_or(Duration::MAX, |(_, every)| every);
        Some(*button)
    }

    fn next_repeat(&self) -> Option<Instant> {
        self.held.map(|(_, _, at)| at)
    }
}

/// Presses of every connected controller, until the receiver is dropped.
#[cfg(target_os = "linux")]
pub fn listen() -> Option<UnboundedReceiver<PadButton>> {
    let (sender, receiver) = futures::channel::mpsc::unbounded();
    let thread = std::thread::Builder::new().name("gamepad".into()).spawn(move || linux::run(sender));
    match thread {
        Ok(_) => Some(receiver),
        Err(err) => {
            log::warn!("Unable to listen to controllers: {err}");
            None
        },
    }
}

/// Only the keyboard works in Deck mode elsewhere.
#[cfg(not(target_os = "linux"))]
pub fn listen() -> Option<UnboundedReceiver<PadButton>> {
    None
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        fs::{File, OpenOptions},
        io::Read,
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    use futures::channel::mpsc::UnboundedSender;

    use super::{Decoder, PadButton, Presses};

    /// How often to look for controllers that were connected since
    const SCAN_EVERY: Duration = Duration::from_secs(2);
    const EVENT_SIZE: usize = 8;

    struct Pad {
        id: usize,
        path: PathBuf,
        /// `None` for a joystick that isn't a controller, so that it isn't opened again
        open: Option<(File, Decoder)>,
    }

    /// `_IOR('j', number, [u8; size])` of `linux/joystick.h`
    const fn read_request(number: u32, size: usize) -> u32 {
        2 << 30 | (size as u32) << 16 | (b'j' as u32) << 8 | number
    }

    fn query<T: Copy + Default, const N: usize>(file: &File, number: u32) -> std::io::Result<[T; N]> {
        let mut values = [T::default(); N];
        let request = read_request(number, size_of::<[T; N]>());
        // SAFETY: the kernel writes at most the size in the request, which is the size of `values`
        let result = unsafe { libc::ioctl(file.as_raw_fd(), request as _, values.as_mut_ptr()) };
        if result < 0 { Err(std::io::Error::last_os_error()) } else { Ok(values) }
    }

    fn open(path: &Path) -> std::io::Result<Option<(File, Decoder)>> {
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        let [axis_count] = query::<u8, 1>(&file, 0x11)?;
        let [button_count] = query::<u8, 1>(&file, 0x12)?;
        let axes = query::<u8, 0x40>(&file, 0x32)?;
        let buttons = query::<u16, 0x200>(&file, 0x34)?;
        let decoder = Decoder::new(
            buttons.into_iter().take(button_count.into()).collect(),
            axes.into_iter().take(axis_count.into()).collect(),
        );
        Ok(decoder.is_gamepad().then_some((file, decoder)))
    }

    fn scan(pads: &mut Vec<Pad>, next_id: &mut usize) {
        let joysticks: Vec<PathBuf> = std::fs::read_dir("/dev/input").into_iter().flatten().flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("js"))
            .map(|entry| entry.path())
            .collect();
        pads.retain(|pad| pad.open.is_some() || joysticks.contains(&pad.path));
        for path in joysticks {
            if pads.iter().any(|pad| pad.path == path) {
                continue;
            }
            // The permissions of a new device may arrive a moment after it, then the next scan opens it.
            if let Ok(open) = open(&path) {
                *next_id += 1;
                pads.push(Pad { id: *next_id, path, open });
            }
        }
    }

    pub fn run(sender: UnboundedSender<PadButton>) {
        let mut pads = Vec::new();
        let mut next_id = 0;
        let mut presses = Presses::default();
        let mut next_scan = Instant::now();

        while !sender.is_closed() {
            let now = Instant::now();
            if now >= next_scan {
                scan(&mut pads, &mut next_id);
                next_scan = now + SCAN_EVERY;
            }

            let wake = presses.next_repeat().map_or(next_scan, |repeat| repeat.min(next_scan));
            // Rounded up, so that it doesn't wake just before and spin
            let timeout = wake.saturating_duration_since(now).as_millis() as libc::c_int + 1;
            let mut fds: Vec<libc::pollfd> = pads.iter()
                .filter_map(|pad| pad.open.as_ref())
                .map(|(file, _)| libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 })
                .collect();
            // SAFETY: `fds` holds as many entries as stated, of files that are open
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };

            let now = Instant::now();
            pads.retain_mut(|pad| {
                let Some((file, decoder)) = &mut pad.open else { return true };
                let mut event = [0; EVENT_SIZE];
                loop {
                    match file.read(&mut event) {
                        Ok(EVENT_SIZE) => {},
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return true,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        // Disconnected
                        _ => {
                            presses.unplugged(pad.id);
                            return false;
                        },
                    }
                    // The time (4 bytes), the value, the kind and the number
                    let value = i16::from_ne_bytes([event[4], event[5]]);
                    if let Some(change) = decoder.decode(event[6], event[7], value)
                        && let Some(button) = presses.change(change, pad.id, now)
                    {
                        _ = sender.unbounded_send(button);
                    }
                }
            });
            if let Some(button) = presses.repeat(now) {
                _ = sender.unbounded_send(button);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use core::prelude::v1::test;

        use super::read_request;

        #[test]
        fn requests_match_the_kernel_header() {
            assert_eq!(read_request(0x11, 1), 0x8001_6a11);
            assert_eq!(read_request(0x32, 0x40), 0x8040_6a32);
            assert_eq!(read_request(0x34, 0x400), 0x8400_6a34);
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    /// The layout of an Xbox 360 controller, which Steam's virtual one copies
    fn xbox() -> Decoder {
        Decoder::new(
            vec![0x130, 0x131, 0x133, 0x134, 0x136, 0x137, 0x13a, 0x13b, 0x13c, 0x13d, 0x13e],
            vec![0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x10, 0x11],
        )
    }

    #[test]
    fn buttons_and_dpad() {
        let mut pad = xbox();
        assert!(pad.is_gamepad());
        assert_eq!(pad.decode(BUTTON, 0, 1), Some(Change::Pressed(PadButton::A)));
        assert_eq!(pad.decode(BUTTON, 0, 0), Some(Change::Released(PadButton::A)));
        assert_eq!(pad.decode(BUTTON, 7, 1), Some(Change::Pressed(PadButton::Menu)));
        assert_eq!(pad.decode(AXIS, 7, 32767), Some(Change::Pressed(PadButton::Down)));
        assert_eq!(pad.decode(AXIS, 7, 0), Some(Change::Released(PadButton::Down)));
        // The state at the start and a number that doesn't exist
        assert_eq!(pad.decode(BUTTON | 0x80, 0, 1), None);
        assert_eq!(pad.decode(BUTTON, 40, 1), None);
    }

    #[test]
    fn triggers_count_once() {
        let mut pad = xbox();
        assert_eq!(pad.decode(AXIS, 2, i16::MIN), None);
        assert_eq!(pad.decode(AXIS, 2, 9_000), Some(Change::Pressed(PadButton::L2)));
        assert_eq!(pad.decode(AXIS, 2, 32767), None);
        assert_eq!(pad.decode(AXIS, 2, -2_000), None);
        assert_eq!(pad.decode(AXIS, 2, i16::MIN), Some(Change::Released(PadButton::L2)));
        assert_eq!(pad.decode(AXIS, 5, 32767), Some(Change::Pressed(PadButton::R2)));

        // A controller that has the triggers as buttons too
        let mut pad = Decoder::new(vec![0x130, 0x138, 0x139], vec![0x00, 0x01, 0x02]);
        assert_eq!(pad.decode(AXIS, 2, 32767), None);
        assert_eq!(pad.decode(BUTTON, 1, 1), Some(Change::Pressed(PadButton::L2)));
    }

    #[test]
    fn right_stick_scrolls_while_held() {
        let start = Instant::now();
        let mut pad = xbox();
        let mut presses = Presses::default();
        let change = pad.decode(AXIS, 4, 32767).unwrap();
        assert_eq!(presses.change(change, 1, start), Some(PadButton::ScrollDown));
        assert_eq!(presses.repeat(start + Duration::from_millis(16)), Some(PadButton::ScrollDown));
    }

    #[test]
    fn stick_does_not_flicker() {
        let mut pad = xbox();
        assert_eq!(pad.decode(AXIS, 1, -12_000), None);
        assert_eq!(pad.decode(AXIS, 1, i16::MIN), Some(Change::Pressed(PadButton::Up)));
        assert_eq!(pad.decode(AXIS, 1, -12_000), None);
        assert_eq!(pad.decode(AXIS, 1, 20_000), Some(Change::Pressed(PadButton::Down)));
        assert_eq!(pad.decode(AXIS, 1, 500), Some(Change::Released(PadButton::Down)));
    }

    #[test]
    fn held_directions_repeat() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut presses = Presses::default();
        assert_eq!(presses.change(Change::Pressed(PadButton::Down), 1, start), Some(PadButton::Down));
        assert_eq!(presses.repeat(after(300)), None);
        assert_eq!(presses.repeat(after(380)), Some(PadButton::Down));
        assert_eq!(presses.repeat(after(400)), None);
        assert_eq!(presses.repeat(after(490)), Some(PadButton::Down));
        presses.change(Change::Released(PadButton::Down), 1, after(500));
        assert_eq!(presses.repeat(after(900)), None);

        presses.change(Change::Pressed(PadButton::A), 1, after(1000));
        assert_eq!(presses.repeat(after(5000)), None);
    }

    #[test]
    fn one_press_seen_twice_counts_once() {
        let start = Instant::now();
        let mut presses = Presses::default();
        let press = Change::Pressed(PadButton::A);
        assert_eq!(presses.change(press, 1, start), Some(PadButton::A));
        assert_eq!(presses.change(press, 2, start + Duration::from_millis(5)), None);
        assert_eq!(presses.change(press, 1, start + Duration::from_millis(30)), Some(PadButton::A));
        assert_eq!(presses.change(press, 2, start + Duration::from_millis(500)), Some(PadButton::A));
    }
}
