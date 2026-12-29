use super::{line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const DIRECTORY: &str = ".ltaskmgr-disk-test";
const MARKER: &str = "LTASKMGR-DISK-TEST-v1";
const CHUNK: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    WriteVerify,
    Verify,
    SaveCsv,
}
#[derive(Default)]
pub struct Progress {
    pub phase: String,
    pub round: u64,
    pub done: u64,
    pub total: u64,
    pub speed: f64,
    pub samples: Vec<(u64, f64, f64)>,
}
pub type Shared = Arc<Mutex<Progress>>;
pub fn shared() -> Shared {
    Arc::new(Mutex::new(Progress::default()))
}
pub struct Request {
    pub path: PathBuf,
    pub bytes: u64,
    pub mode: Mode,
}

fn update(progress: &Shared, phase: &str, round: u64, done: u64, total: u64, speed: f64) {
    if let Ok(mut state) = progress.lock() {
        state.phase = phase.into();
        state.round = round;
        state.done = done;
        state.total = total;
        state.speed = speed;
        if phase == "写入" && state.samples.len() < 100_000 {
            state
                .samples
                .push((round, done as f64 / 1_048_576.0, speed));
        }
    }
}
fn pattern(offset: u64, seed: u64, data: &mut [u8]) {
    for (index, byte) in data.iter_mut().enumerate() {
        let mut x = (offset + index as u64) ^ seed ^ 0x9e37_79b9_7f4a_7c15;
        x ^= x >> 30;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
        *byte = (x ^ (x >> 31)) as u8;
    }
}
fn directory(path: &Path, create: bool) -> Result<PathBuf, String> {
    if !path.is_dir() {
        return Err(format!("目标不是目录：{}", path.display()));
    }
    let base = path
        .canonicalize()
        .map_err(|e| format!("无法读取目标目录：{e}"))?;
    let test = base.join(DIRECTORY);
    if test.exists() {
        if test
            .symlink_metadata()
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("测试目录不能是符号链接".into());
        }
        if !test.is_dir() {
            return Err("测试目录名称已被文件占用".into());
        }
    } else if create {
        fs::create_dir(&test).map_err(|e| format!("无法创建测试目录：{e}"))?;
    } else {
        return Err("该路径没有已有测试数据".into());
    }
    Ok(test)
}
fn file_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let path = dir.join(name);
    if path
        .symlink_metadata()
        .is_ok_and(|m| !m.file_type().is_file())
    {
        return Err(format!("测试文件不是普通文件：{}", path.display()));
    }
    Ok(path)
}
fn manifest_info(dir: &Path) -> Result<(u64, u64), String> {
    let marker = file_path(dir, "manifest.txt")?;
    let value = fs::read_to_string(marker).map_err(|e| format!("无法读取测试标识：{e}"))?;
    let mut lines = value.lines();
    let magic = lines.next().ok_or("测试标识格式错误")?;
    let size = lines.next().ok_or("测试容量缺失")?;
    let seed = lines.next().ok_or("测试种子缺失")?;
    if magic != MARKER {
        return Err("目标中不是本工具创建的测试数据".into());
    }
    Ok((
        size.parse::<u64>().map_err(|_| "测试容量格式错误")?,
        seed.parse::<u64>().map_err(|_| "测试种子格式错误")?,
    ))
}
fn verify(dir: &Path, progress: &Shared, stop: &AtomicBool, round: u64) -> Result<(), String> {
    let (expected, seed) = manifest_info(dir)?;
    let path = file_path(dir, "data.bin")?;
    let mut file = File::open(&path).map_err(|e| format!("无法读取测试文件：{e}"))?;
    let actual = file.metadata().map_err(|e| e.to_string())?.len();
    if actual != expected {
        return Err(format!(
            "文件长度不符：预期 {expected} 字节，实际 {actual} 字节"
        ));
    }
    let mut data = vec![0; CHUNK];
    let mut reference = vec![0; CHUNK];
    let mut offset = 0;
    let start = Instant::now();
    while offset < expected {
        if stop.load(Ordering::Relaxed) {
            return Err("测试已停止".into());
        }
        let len = (expected - offset).min(CHUNK as u64) as usize;
        file.read_exact(&mut data[..len])
            .map_err(|e| format!("读取失败：{e}"))?;
        pattern(offset, seed, &mut reference[..len]);
        if let Some(index) = data[..len]
            .iter()
            .zip(&reference[..len])
            .position(|(a, b)| a != b)
        {
            return Err(format!(
                "验证失败：偏移 {} 字节处数据不匹配",
                offset + index as u64
            ));
        }
        offset += len as u64;
        update(
            progress,
            "验证",
            round,
            offset,
            expected,
            offset as f64 / start.elapsed().as_secs_f64().max(0.001) / 1_048_576.0,
        );
    }
    Ok(())
}
fn write_round(
    dir: &Path,
    bytes: u64,
    progress: &Shared,
    stop: &AtomicBool,
    round: u64,
) -> Result<(), String> {
    let manifest = file_path(dir, "manifest.txt")?;
    let data_path = file_path(dir, "data.bin")?;
    if manifest.exists() {
        manifest_info(dir)?;
        if data_path.exists() {
            fs::remove_file(&data_path).map_err(|e| format!("无法移除上一轮测试文件：{e}"))?;
        }
        fs::remove_file(&manifest).map_err(|e| format!("无法更新测试标识：{e}"))?;
    } else if data_path.exists() {
        return Err("已有 data.bin，但没有本工具的测试标识".into());
    }
    let mut data = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&data_path)
        .map_err(|e| format!("无法创建测试文件：{e}"))?;
    let mut metadata = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(manifest)
        .map_err(|e| format!("无法创建测试标识：{e}"))?;
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos() as u64
        ^ round;
    metadata
        .write_all(format!("{MARKER}\n{bytes}\n{seed}\n").as_bytes())
        .map_err(|e| format!("无法写入测试标识：{e}"))?;
    metadata
        .sync_all()
        .map_err(|e| format!("无法同步测试标识：{e}"))?;
    let mut buffer = vec![0; CHUNK];
    let mut offset = 0;
    while offset < bytes {
        if stop.load(Ordering::Relaxed) {
            return Err("测试已停止".into());
        }
        let len = (bytes - offset).min(CHUNK as u64) as usize;
        pattern(offset, seed, &mut buffer[..len]);
        let write_start = Instant::now();
        data.write_all(&buffer[..len])
            .map_err(|e| format!("写入失败：{e}"))?;
        offset += len as u64;
        update(
            progress,
            "写入",
            round,
            offset,
            bytes,
            len as f64 / write_start.elapsed().as_secs_f64().max(0.000_001) / 1_048_576.0,
        );
    }
    data.sync_all()
        .map_err(|e| format!("同步测试文件失败：{e}"))?;
    verify(dir, progress, stop, round)
}
pub fn run(request: &Request, progress: &Shared, stop: &AtomicBool) -> Result<String, String> {
    if request.mode == Mode::SaveCsv {
        let dir = directory(&request.path, false)?;
        manifest_info(&dir)?;
        let csv = file_path(&dir, "speed.csv")?;
        let state = progress.lock().map_err(|e| e.to_string())?;
        if state.samples.is_empty() {
            return Err("尚无写入速度数据".into());
        }
        let samples = state.samples.clone();
        drop(state);
        if csv.exists() {
            fs::remove_file(&csv).map_err(|e| format!("无法替换 CSV：{e}"))?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&csv)
            .map_err(|e| format!("无法保存 CSV：{e}"))?;
        file.write_all(b"round,written_mib,speed_mib_s\n")
            .map_err(|e| e.to_string())?;
        for (round, mib, speed) in &samples {
            writeln!(file, "{round},{mib:.3},{speed:.3}").map_err(|e| e.to_string())?;
        }
        file.sync_all().map_err(|e| e.to_string())?;
        return Ok(format!("速度数据已保存：{}", csv.display()));
    }
    let dir = directory(&request.path, request.mode == Mode::WriteVerify)?;
    if request.mode == Mode::Verify {
        verify(&dir, progress, stop, 0)?;
        return Ok("已有测试数据验证通过".into());
    }
    if !(CHUNK as u64..=64 * 1024 * 1024 * 1024).contains(&request.bytes) {
        return Err("每轮容量须在 1 MiB 到 64 GiB 之间".into());
    }
    let mut round = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(format!("已停止，完成 {round} 轮写入与验证"));
        }
        round += 1;
        write_round(&dir, request.bytes, progress, stop, round)?;
    }
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Start(Mode),
    Stop,
}
pub struct Form {
    pub path: String,
    pub mib: String,
    selected: usize,
    editing: Option<String>,
    confirming: bool,
    pub progress: Shared,
    message: String,
    scroll: usize,
}
impl Form {
    pub fn new() -> Self {
        Self {
            path: String::new(),
            mib: "256".into(),
            selected: 0,
            editing: None,
            confirming: false,
            progress: shared(),
            message: String::new(),
            scroll: 0,
        }
    }
    pub fn request(&self, mode: Mode) -> Result<Request, String> {
        if self.path.is_empty() {
            return Err("请先填写目标目录".into());
        }
        let bytes = if mode == Mode::WriteVerify {
            let mib = self.mib.parse::<u64>().map_err(|_| "容量请输入整数 MiB")?;
            mib.checked_mul(1_048_576).ok_or("容量过大")?
        } else {
            0
        };
        Ok(Request {
            path: PathBuf::from(&self.path),
            bytes,
            mode,
        })
    }
    pub fn finish(&mut self, result: Result<String, String>) {
        self.message = result.unwrap_or_else(|e| e);
    }
    pub fn error(&mut self, error: String) {
        self.message = error;
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if let Some(draft) = &mut self.editing {
            match key {
                Key::Escape => self.editing = None,
                Key::Enter => {
                    if self.selected == 0 {
                        self.path = draft.trim().into();
                    } else {
                        self.mib = draft.trim().into();
                    }
                    self.editing = None;
                }
                Key::Backspace => {
                    draft.pop();
                }
                Key::Char(c) if !c.is_control() && draft.len() < 1024 => draft.push(c),
                _ => {}
            }
            return Input::Handled;
        }
        if self.confirming {
            match key {
                Key::Char('y' | 'Y') if !busy => {
                    self.confirming = false;
                    return Input::Start(Mode::WriteVerify);
                }
                Key::Enter | Key::Escape | Key::Char('n' | 'N') => self.confirming = false,
                Key::Tab | Key::Quit | Key::Function(1..=8) | Key::Char('q' | '1'..='8') => {
                    self.confirming = false;
                    return Input::Unhandled;
                }
                _ => {}
            }
            return Input::Handled;
        }
        match key {
            Key::Escape if !busy => Input::Back,
            Key::Char('x' | 'X') if busy => Input::Stop,
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                Input::Handled
            }
            Key::Down => {
                self.selected = (self.selected + 1).min(1);
                Input::Handled
            }
            Key::PageUp => {
                self.scroll = self.scroll.saturating_sub(8);
                Input::Handled
            }
            Key::PageDown => {
                self.scroll = self.scroll.saturating_add(8);
                Input::Handled
            }
            Key::Enter if !busy => {
                self.editing = Some(if self.selected == 0 {
                    self.path.clone()
                } else {
                    self.mib.clone()
                });
                Input::Handled
            }
            Key::Char('w' | 'W') if !busy => {
                self.confirming = true;
                Input::Handled
            }
            Key::Char('v' | 'V') if !busy => Input::Start(Mode::Verify),
            Key::Char('g' | 'G') if !busy => Input::Start(Mode::SaveCsv),
            Key::Enter | Key::Escape | Key::Char('w' | 'W' | 'v' | 'V' | 'g' | 'G' | 'x' | 'X') => {
                Input::Handled
            }
            _ => Input::Unhandled,
        }
    }
    pub fn footer(&self) -> &'static str {
        if self.editing.is_some() {
            "输入内容 Enter保存 Esc取消"
        } else if self.confirming {
            "y开始循环写入 Enter/n/Esc取消"
        } else {
            "Enter编辑 w写入+验证 v验证已有 g保存CSV x停止 Esc返回"
        }
    }
    pub fn rows(&mut self, width: usize, height: usize, busy: bool) -> Vec<Line> {
        let mut rows = vec![line("磁盘循环写入测试", Style::Header)];
        let values = [
            format!(
                "目标目录：{}",
                self.editing
                    .as_ref()
                    .filter(|_| self.selected == 0)
                    .unwrap_or(&self.path)
            ),
            format!(
                "每轮容量：{} MiB",
                self.editing
                    .as_ref()
                    .filter(|_| self.selected == 1)
                    .unwrap_or(&self.mib)
            ),
        ];
        for (i, value) in values.iter().enumerate() {
            wrapped_rows(
                &format!("{} {value}", if i == self.selected { "›" } else { " " }),
                width,
                if i == self.selected {
                    Style::Selected
                } else {
                    Style::Normal
                },
                &mut rows,
            );
        }
        rows.push(line(
            "测试数据保存在目标目录的 .ltaskmgr-disk-test 内",
            Style::Muted,
        ));
        if self.confirming {
            wrapped_rows(
                &format!(
                    "将反复写入并验证 {} 中的 {} MiB 测试文件，直到按 x 停止。按 y 开始。",
                    self.path, self.mib
                ),
                width,
                Style::Warning,
                &mut rows,
            );
        }
        if let Ok(state) = self.progress.lock()
            && !state.phase.is_empty()
        {
            rows.push(line(
                format!(
                    "第 {} 轮 {}：{} / {} MiB，{:.1} MiB/s",
                    state.round,
                    state.phase,
                    state.done / 1_048_576,
                    state.total / 1_048_576,
                    state.speed
                ),
                Style::Accent,
            ));
        }
        if busy {
            rows.push(line("测试正在后台运行；按 x 停止", Style::Accent));
        }
        if !self.message.is_empty() {
            wrapped_rows(&self.message, width, Style::Warning, &mut rows);
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(height));
        rows.into_iter().skip(self.scroll).take(height).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    #[test]
    fn pattern_is_repeatable_and_offset_sensitive() {
        let mut a = [0; 16];
        let mut b = [0; 16];
        pattern(0, 1, &mut a);
        pattern(0, 1, &mut b);
        assert_eq!(a, b);
        pattern(1, 1, &mut b);
        assert_ne!(a, b);
    }
    #[test]
    fn writes_verifies_and_detects_corruption() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("ltaskmgr-disk-test-{}-{nonce}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let dir = directory(&base, true).unwrap();
        let stop = AtomicBool::new(false);
        let progress = shared();
        write_round(&dir, CHUNK as u64, &progress, &stop, 1).unwrap();
        verify(&dir, &progress, &stop, 1).unwrap();
        let data_path = dir.join("data.bin");
        let mut data = OpenOptions::new().write(true).open(&data_path).unwrap();
        let mut first = [0];
        pattern(0, manifest_info(&dir).unwrap().1, &mut first);
        data.write_all(&[first[0] ^ 0xff]).unwrap();
        drop(data);
        assert!(
            verify(&dir, &progress, &stop, 1)
                .unwrap_err()
                .contains("偏移 0")
        );
        fs::remove_file(data_path).unwrap();
        fs::remove_file(dir.join("manifest.txt")).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(base).unwrap();
    }
}
