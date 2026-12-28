use std::{
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Function(u8),
    Tab,
    Escape,
    Enter,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Quit,
}

pub struct Terminal {
    native: platform::Native,
}

impl Terminal {
    pub fn enter() -> io::Result<Self> {
        STOP.store(false, Ordering::Relaxed);
        let terminal = Self {
            native: platform::Native::enter()?,
        };
        print!("\x1b[?1049h\x1b[?25l\x1b[2J");
        io::stdout().flush()?;
        Ok(terminal)
    }
    pub fn size(&self) -> (usize, usize) {
        self.native.size()
    }
    pub fn poll(&mut self, timeout: Duration) -> io::Result<Option<Key>> {
        if STOP.load(Ordering::Relaxed) {
            return Ok(Some(Key::Quit));
        }
        self.native.poll(timeout)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = write!(io::stdout(), "\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = io::stdout().flush();
        // Native modes are restored by the field's Drop implementation.
    }
}

pub fn panic_cleanup() {
    let _ = write!(io::stdout(), "\x1b[0m\x1b[?25h\x1b[?1049l");
    let _ = io::stdout().flush();
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{collections::VecDeque, mem};

    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    pub struct Native {
        original: libc::termios,
        handlers: Vec<(libc::c_int, libc::sighandler_t)>,
        pending: VecDeque<u8>,
    }

    impl Native {
        pub fn enter() -> io::Result<Self> {
            // SAFETY: termios is initialized by tcgetattr before it is read; fd 0 is stdin.
            unsafe {
                let mut original = mem::zeroed();
                if libc::tcgetattr(0, &mut original) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let mut raw = original;
                libc::cfmakeraw(&mut raw);
                if libc::tcsetattr(0, libc::TCSANOW, &raw) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let handlers = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP]
                    .into_iter()
                    .map(|signal| {
                        (
                            signal,
                            libc::signal(signal, stop as *const () as libc::sighandler_t),
                        )
                    })
                    .collect();
                Ok(Self {
                    original,
                    handlers,
                    pending: VecDeque::new(),
                })
            }
        }
        pub fn size(&self) -> (usize, usize) {
            // SAFETY: ioctl writes a winsize of the correct type to our valid stack allocation.
            unsafe {
                let mut size: libc::winsize = mem::zeroed();
                if libc::ioctl(1, libc::TIOCGWINSZ, &mut size) == 0
                    && size.ws_col > 0
                    && size.ws_row > 0
                {
                    (size.ws_col as usize, size.ws_row as usize)
                } else {
                    (100, 30)
                }
            }
        }
        fn read_more(&mut self, timeout: Duration) -> io::Result<()> {
            // SAFETY: poll/read receive valid buffers and lengths; stdin remains owned by the process.
            unsafe {
                let mut fd = libc::pollfd {
                    fd: 0,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let result =
                    libc::poll(&mut fd, 1, timeout.as_millis().min(i32::MAX as u128) as i32);
                if result < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        return Ok(());
                    }
                    return Err(error);
                }
                if result > 0 {
                    let mut bytes = [0u8; 128];
                    let count = libc::read(0, bytes.as_mut_ptr().cast(), bytes.len());
                    if count <= 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "terminal input closed",
                        ));
                    }
                    self.pending.extend(&bytes[..count as usize]);
                }
            }
            Ok(())
        }
        pub fn poll(&mut self, timeout: Duration) -> io::Result<Option<Key>> {
            if self.pending.is_empty() {
                self.read_more(timeout)?;
            }
            let Some(first) = self.pending.pop_front() else {
                return Ok(None);
            };
            if first == 0x1b {
                if self.pending.is_empty() {
                    self.read_more(Duration::from_millis(35))?;
                }
                if self
                    .pending
                    .front()
                    .is_some_and(|b| *b == b'[' || *b == b'O')
                {
                    self.pending.pop_front();
                    let mut sequence = Vec::new();
                    for _ in 0..16 {
                        if self.pending.is_empty() {
                            self.read_more(Duration::from_millis(35))?;
                        }
                        let Some(b) = self.pending.pop_front() else {
                            break;
                        };
                        sequence.push(b);
                        if b.is_ascii_alphabetic() || b == b'~' {
                            break;
                        }
                    }
                    return Ok(match sequence.as_slice() {
                        b"P" | b"11~" => Some(Key::Function(1)),
                        b"Q" | b"12~" => Some(Key::Function(2)),
                        b"R" | b"13~" => Some(Key::Function(3)),
                        b"S" | b"14~" => Some(Key::Function(4)),
                        b"15~" => Some(Key::Function(5)),
                        b"17~" => Some(Key::Function(6)),
                        b"18~" => Some(Key::Function(7)),
                        b"19~" => Some(Key::Function(8)),
                        b"20~" => Some(Key::Function(9)),
                        b"21~" => Some(Key::Function(10)),
                        b"23~" => Some(Key::Function(11)),
                        b"24~" => Some(Key::Function(12)),
                        b"A" => Some(Key::Up),
                        b"B" => Some(Key::Down),
                        b"C" => Some(Key::Right),
                        b"D" => Some(Key::Left),
                        b"H" | b"1~" => Some(Key::Home),
                        b"F" | b"4~" => Some(Key::End),
                        b"5~" => Some(Key::PageUp),
                        b"6~" => Some(Key::PageDown),
                        _ => None,
                    });
                }
                return Ok(Some(Key::Escape));
            }
            let key = match first {
                3 => Key::Quit,
                b'\t' => Key::Tab,
                b'\r' | b'\n' => Key::Enter,
                8 | 127 => Key::Backspace,
                32..=126 => Key::Char(first as char),
                0xc2..=0xf4 => {
                    let count = if first < 0xe0 {
                        2
                    } else if first < 0xf0 {
                        3
                    } else {
                        4
                    };
                    let mut bytes = vec![first];
                    for _ in 1..count {
                        if self.pending.is_empty() {
                            self.read_more(Duration::from_millis(35))?;
                        }
                        let Some(b) = self.pending.pop_front() else {
                            return Ok(None);
                        };
                        bytes.push(b);
                    }
                    let Ok(text) = std::str::from_utf8(&bytes) else {
                        return Ok(None);
                    };
                    Key::Char(text.chars().next().unwrap())
                }
                _ => return Ok(None),
            };
            Ok(Some(key))
        }
    }
    impl Drop for Native {
        fn drop(&mut self) {
            // SAFETY: restoring the termios and signal handlers captured by enter().
            unsafe {
                libc::tcsetattr(0, libc::TCSANOW, &self.original);
                for &(signal, handler) in &self.handlers {
                    libc::signal(signal, handler);
                }
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::{Console::*, Threading::WaitForSingleObject},
    };

    unsafe extern "system" fn stop(event: u32) -> i32 {
        if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
            STOP.store(true, Ordering::Relaxed);
            1
        } else {
            0
        }
    }

    pub struct Native {
        input: HANDLE,
        output: HANDLE,
        input_mode: u32,
        output_mode: u32,
        input_cp: u32,
        output_cp: u32,
        surrogate: Option<u16>,
    }
    impl Native {
        pub fn enter() -> io::Result<Self> {
            // SAFETY: console APIs use borrowed standard handles and valid output pointers.
            unsafe {
                let input = GetStdHandle(STD_INPUT_HANDLE);
                let output = GetStdHandle(STD_OUTPUT_HANDLE);
                let (mut input_mode, mut output_mode) = (0, 0);
                if GetConsoleMode(input, &mut input_mode) == 0
                    || GetConsoleMode(output, &mut output_mode) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                let native = Self {
                    input,
                    output,
                    input_mode,
                    output_mode,
                    input_cp: GetConsoleCP(),
                    output_cp: GetConsoleOutputCP(),
                    surrogate: None,
                };
                let mode = (input_mode | ENABLE_EXTENDED_FLAGS | ENABLE_WINDOW_INPUT)
                    & !(ENABLE_LINE_INPUT
                        | ENABLE_ECHO_INPUT
                        | ENABLE_PROCESSED_INPUT
                        | ENABLE_QUICK_EDIT_MODE
                        | ENABLE_VIRTUAL_TERMINAL_INPUT);
                if SetConsoleMode(input, mode) == 0
                    || SetConsoleMode(output, output_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                SetConsoleCP(65001);
                SetConsoleOutputCP(65001);
                SetConsoleCtrlHandler(Some(stop), 1);
                Ok(native)
            }
        }
        pub fn size(&self) -> (usize, usize) {
            // SAFETY: API writes the expected structure to initialized stack storage.
            unsafe {
                let mut info = std::mem::zeroed();
                if GetConsoleScreenBufferInfo(self.output, &mut info) == 0 {
                    return (100, 30);
                }
                (
                    (info.srWindow.Right - info.srWindow.Left + 1).max(1) as usize,
                    (info.srWindow.Bottom - info.srWindow.Top + 1).max(1) as usize,
                )
            }
        }
        pub fn poll(&mut self, timeout: Duration) -> io::Result<Option<Key>> {
            // SAFETY: input is a valid console handle, and ReadConsoleInputW fills one INPUT_RECORD.
            unsafe {
                if WaitForSingleObject(self.input, timeout.as_millis().min(u32::MAX as u128) as u32)
                    != WAIT_OBJECT_0
                {
                    return Ok(None);
                }
                let mut record: INPUT_RECORD = std::mem::zeroed();
                let mut count = 0;
                if ReadConsoleInputW(self.input, &mut record, 1, &mut count) == 0 {
                    return Err(io::Error::last_os_error());
                }
                if count == 0 || record.EventType != KEY_EVENT as u16 {
                    return Ok(None);
                }
                let key = record.Event.KeyEvent;
                if key.bKeyDown == 0 {
                    return Ok(None);
                }
                let code = key.uChar.UnicodeChar;
                let mapped = match key.wVirtualKeyCode {
                    0x26 => Key::Up,
                    0x28 => Key::Down,
                    0x25 => Key::Left,
                    0x27 => Key::Right,
                    0x21 => Key::PageUp,
                    0x22 => Key::PageDown,
                    0x24 => Key::Home,
                    0x23 => Key::End,
                    0x1b => Key::Escape,
                    0x09 => Key::Tab,
                    0x0d => Key::Enter,
                    0x08 => Key::Backspace,
                    0x70..=0x7b => Key::Function((key.wVirtualKeyCode - 0x6f) as u8),
                    _ if code == 3 => Key::Quit,
                    _ if (0xd800..=0xdbff).contains(&code) => {
                        self.surrogate = Some(code);
                        return Ok(None);
                    }
                    _ if (0xdc00..=0xdfff).contains(&code) => {
                        let Some(high) = self.surrogate.take() else {
                            return Ok(None);
                        };
                        let value =
                            0x10000 + (((high as u32 - 0xd800) << 10) | (code as u32 - 0xdc00));
                        let Some(c) = char::from_u32(value) else {
                            return Ok(None);
                        };
                        Key::Char(c)
                    }
                    _ => {
                        self.surrogate = None;
                        if code < 32 {
                            return Ok(None);
                        }
                        Key::Char(char::from_u32(code as u32).unwrap_or('\u{fffd}'))
                    }
                };
                Ok(Some(mapped))
            }
        }
    }
    impl Drop for Native {
        fn drop(&mut self) {
            // SAFETY: restoring original modes/code pages, without closing borrowed standard handles.
            unsafe {
                SetConsoleMode(self.input, self.input_mode);
                SetConsoleMode(self.output, self.output_mode);
                SetConsoleCP(self.input_cp);
                SetConsoleOutputCP(self.output_cp);
                SetConsoleCtrlHandler(Some(stop), 0);
            }
        }
    }
}
