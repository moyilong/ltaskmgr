use super::{line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::sync::atomic::AtomicBool;

const APPS: [(&str, &str); 7] = [
    ("Copilot", "Microsoft.Copilot"),
    ("微软电脑管家", "Microsoft.MicrosoftPCManager"),
    ("Clipchamp", "Clipchamp.Clipchamp"),
    ("资讯", "Microsoft.BingNews"),
    ("天气", "Microsoft.BingWeather"),
    ("微软纸牌合集", "Microsoft.MicrosoftSolitaireCollection"),
    // ("Xbox Game Bar", "Microsoft.XboxGamingOverlay"),
    ("Microsoft 365 / Office Hub", "Microsoft.MicrosoftOfficeHub"),
];
const APP_ACTION_START: usize = 7;
const LAST_ACTION: usize = APP_ACTION_START + APPS.len() - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    EnableWsl,
    InstallWsl,
    DefaultWsl2,
    InstallUbuntu,
    EnableRdp,
    DisableRdp,
    RemoveAllApps,
    RemoveApp(usize),
}
impl Action {
    fn at(index: usize) -> Self {
        match index {
            0 => Self::EnableWsl,
            1 => Self::InstallWsl,
            2 => Self::DefaultWsl2,
            3 => Self::InstallUbuntu,
            4 => Self::EnableRdp,
            5 => Self::DisableRdp,
            6 => Self::RemoveAllApps,
            n => Self::RemoveApp(n - APP_ACTION_START),
        }
    }
    fn label(self) -> String {
        match self {
            Self::EnableWsl => "启用 WSL2 组件".into(),
            Self::InstallWsl => "安装 WSL（不附带发行版）".into(),
            Self::DefaultWsl2 => "设置默认 WSL 版本为 2".into(),
            Self::InstallUbuntu => "安装 Ubuntu（WSL2，不自动启动）".into(),
            Self::EnableRdp => "开启远程桌面".into(),
            Self::DisableRdp => "关闭远程桌面".into(),
            Self::RemoveAllApps => "删除所有垃圾应用".into(),
            Self::RemoveApp(i) => format!("卸载 {}", APPS.get(i).map_or("未知应用", |a| a.0)),
        }
    }
    fn details(self) -> String {
        match self {
            Self::EnableWsl => "启用 WSL 和 Virtual Machine Platform，可能需要手动重启；不会自动重启。".into(),
            Self::InstallWsl => "通过系统 wsl.exe 下载并安装 WSL；不安装 Linux 发行版。可能需手动重启。".into(),
            Self::DefaultWsl2 => "将以后新建发行版的默认版本设为 WSL2，不转换已有发行版。".into(),
            Self::InstallUbuntu => "需先启用组件并重启；下载 Ubuntu，设置默认 WSL2，不自动启动发行版。".into(),
            Self::EnableRdp => "需管理员和支持远程桌面主机的 Windows 版本。启用 NLA；内置防火墙规则限制为域/专用网络、本地子网。".into(),
            Self::DisableRdp => "关闭远程桌面入站连接及内置防火墙规则，可能断开当前远程会话。".into(),
            Self::RemoveAllApps => format!(
                "按固定白名单逐项卸载当前 Windows 用户的 Appx 应用：{}。应用数据可能丢失，可从 Microsoft Store 重新安装。不处理其他用户、系统预配包或 Win32 安装版。",
                APPS.iter().map(|a| a.0).collect::<Vec<_>>().join("、")
            ),
            Self::RemoveApp(i) => format!("仅卸载当前 Windows 用户的 {}；应用数据可能丢失，可从 Microsoft Store 重新安装。不处理其他用户、系统预配包或 Win32 安装版。", APPS.get(i).map_or("未知应用", |a| a.1)),
        }
    }
    #[allow(dead_code)]
    fn requires_admin(self) -> bool {
        matches!(
            self,
            Self::EnableWsl
                | Self::InstallWsl
                | Self::DefaultWsl2
                | Self::InstallUbuntu
                | Self::EnableRdp
                | Self::DisableRdp
        )
    }
    fn id(self) -> Result<String, String> {
        Ok(match self {
            Self::EnableWsl => "wsl-enable".into(),
            Self::InstallWsl => "wsl-install".into(),
            Self::DefaultWsl2 => "wsl-default".into(),
            Self::InstallUbuntu => "wsl-ubuntu".into(),
            Self::EnableRdp => "rdp-enable".into(),
            Self::DisableRdp => "rdp-disable".into(),
            Self::RemoveAllApps => "remove-all".into(),
            Self::RemoveApp(i) => format!("remove:{}", APPS.get(i).ok_or("应用不在允许列表中")?.1),
        })
    }
}

pub struct Report {
    fields: Vec<(String, String)>,
    apps: Vec<(String, String)>,
}
pub struct Outcome {
    report: Report,
    message: String,
}
#[cfg(any(windows, test))]
fn parse(text: &str) -> Result<Outcome, String> {
    let value: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}').trim())
        .map_err(|e| format!("Windows 工具响应不是有效 JSON：{e}"))?;
    let message = value["message"]
        .as_str()
        .unwrap_or("未返回操作结果")
        .to_string();
    if value["ok"].as_bool() != Some(true) {
        return Err(message);
    }
    let report = value["report"]
        .as_object()
        .ok_or("Windows 工具未返回状态")?;
    let mut fields: Vec<_> = [
        ("user", "当前用户"),
        ("edition", "Windows 版本"),
        ("wslFeature", "WSL 组件"),
        ("vmFeature", "虚拟机平台"),
        ("wslPackage", "WSL 应用包"),
        ("rdp", "远程桌面"),
    ]
    .into_iter()
    .map(|(key, title)| {
        (
            title.to_string(),
            report
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("未读取")
                .to_string(),
        )
    })
    .collect();
    fields.insert(
        1,
        (
            "管理员权限".into(),
            match report.get("admin").and_then(|v| v.as_bool()) {
                Some(true) => "是",
                Some(false) => "否",
                None => "未读取",
            }
            .into(),
        ),
    );
    let mut apps = Vec::new();
    if let Some(items) = report.get("apps").and_then(|v| v.as_array()) {
        for item in items {
            if let (Some(id), Some(state)) = (item["id"].as_str(), item["state"].as_str())
                && APPS.iter().any(|a| a.1 == id)
            {
                apps.push((id.into(), state.into()));
            }
        }
    }
    Ok(Outcome {
        report: Report { fields, apps },
        message,
    })
}

#[cfg(windows)]
fn powershell() -> Option<std::path::PathBuf> {
    // Prefer the OS copy, not an executable supplied by the current directory/PATH.
    let path = std::path::PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    path.is_file().then_some(path)
}
pub fn available() -> bool {
    #[cfg(windows)]
    {
        powershell().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn run(action: Option<Action>, stop: &AtomicBool) -> Result<Outcome, String> {
    // Resolve the enum before starting a process. There is no free-form command input.
    let id = action
        .map(Action::id)
        .transpose()?
        .unwrap_or_else(|| "query".into());
    #[cfg(windows)]
    {
        let result = run_direct(&id, action.is_some(), stop);
        if let (Some(action), Err(error)) = (action, &result)
            && action.requires_admin()
            && error.contains("请以管理员身份")
        {
            return run_elevated(&id);
        }
        result
    }
    #[cfg(not(windows))]
    {
        let _ = (id, stop);
        Err("此工具仅支持 Windows".into())
    }
}

#[cfg(windows)]
fn run_direct(id: &str, changing: bool, stop: &AtomicBool) -> Result<Outcome, String> {
    let path = powershell().ok_or("未找到系统 Windows PowerShell")?;
    let script = format!(
        "& {{\n{}\n}} -Action '{}'",
        include_str!("windows_tools.ps1"),
        id
    );
    // A confirmed OS change must not be killed just because the page is closed.
    let never_cancel = AtomicBool::new(false);
    let output = super::command::command_with_timeout(
        &path,
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ],
        if changing { &never_cancel } else { stop },
        std::time::Duration::from_secs(if changing { 1800 } else { 60 }),
    )?;
    if !output.success {
        return Err(format!("Windows 工具执行失败：{}", output.stderr.trim()));
    }
    parse(&output.stdout)
}

#[cfg(windows)]
fn run_elevated(id: &str) -> Result<Outcome, String> {
    let path = powershell().ok_or("未找到系统 Windows PowerShell")?;
    let output_path =
        std::env::temp_dir().join(format!("ltaskmgr-windows-tool-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&output_path);
    let action = ps_quote(id);
    let output = ps_quote(
        output_path
            .to_str()
            .ok_or("Windows 临时目录路径不是有效 Unicode")?,
    );
    let elevated = format!(
        "$ErrorActionPreference = 'Stop'\n\
         try {{\n\
         & {{\n{}\n}} -Action {} | Set-Content -LiteralPath {} -Encoding UTF8\n\
         }} catch {{\n\
         @{{ ok = $false; message = $_.Exception.Message }} | ConvertTo-Json -Compress | Set-Content -LiteralPath {} -Encoding UTF8\n\
         }}",
        include_str!("windows_tools.ps1"),
        action,
        output,
        output
    );
    let encoded = encoded_powershell(&elevated);
    let path_arg = ps_quote(
        path.to_str()
            .ok_or("Windows PowerShell 路径不是有效 Unicode")?,
    );
    let encoded_arg = ps_quote(&encoded);
    let launcher = format!(
        "$ErrorActionPreference = 'Stop'\n\
         $p = Start-Process -FilePath {} -ArgumentList @('-NoLogo','-NoProfile','-NonInteractive','-EncodedCommand',{}) -Verb RunAs -WindowStyle Hidden -Wait -PassThru\n\
         if ($p.ExitCode -ne 0) {{ throw \"管理员操作进程退出码 $($p.ExitCode)\" }}\n\
         if (!(Test-Path -LiteralPath {} -PathType Leaf)) {{ throw '管理员操作未返回结果；可能取消了 UAC。' }}\n\
         Get-Content -LiteralPath {} -Raw -Encoding UTF8",
        path_arg, encoded_arg, output, output
    );
    let stop = AtomicBool::new(false);
    let output = super::command::command_with_timeout(
        &path,
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &launcher,
        ],
        &stop,
        std::time::Duration::from_secs(1800),
    )?;
    let _ = std::fs::remove_file(&output_path);
    if !output.success {
        return Err(format!("管理员权限请求失败：{}", output.stderr.trim()));
    }
    parse(&output.stdout)
}

#[cfg(windows)]
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(windows)]
pub(super) fn encoded_powershell(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0b0000_0011) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0b0000_1111) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0b0011_1111) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Refresh,
    Apply(Action),
}
pub struct Form {
    selected: usize,
    confirming: Option<Action>,
    report: Option<Report>,
    message: String,
    scroll: usize,
    details: bool,
}
impl Form {
    pub fn new() -> Self {
        Self {
            selected: 0,
            confirming: None,
            report: None,
            message: String::new(),
            scroll: 0,
            details: false,
        }
    }
    pub fn finish(&mut self, result: Result<Outcome, String>) {
        match result {
            Ok(outcome) => {
                self.report = Some(outcome.report);
                self.message = outcome.message;
            }
            Err(error) => {
                self.report = None;
                self.message = format!("{error}\n请刷新状态；失败的系统操作可能已完成其中一部分。");
            }
        }
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if self.details {
            match key {
                Key::Escape | Key::Char('d' | 'D') => {
                    self.details = false;
                    self.scroll = 0;
                }
                Key::Up => self.scroll = self.scroll.saturating_sub(1),
                Key::Down => self.scroll = self.scroll.saturating_add(1),
                Key::PageUp => self.scroll = self.scroll.saturating_sub(8),
                Key::PageDown => self.scroll = self.scroll.saturating_add(8),
                Key::Home => self.scroll = 0,
                Key::End => self.scroll = usize::MAX,
                Key::Enter | Key::Char('y' | 'Y') => {}
                _ => return Input::Unhandled,
            }
            return Input::Handled;
        }
        if let Some(action) = self.confirming {
            return match key {
                Key::Char('y' | 'Y') if !busy => {
                    self.confirming = None;
                    self.report = None;
                    self.message.clear();
                    Input::Apply(action)
                }
                Key::Enter | Key::Escape | Key::Char('n' | 'N') => {
                    self.confirming = None;
                    self.message = "已取消操作".into();
                    Input::Handled
                }
                Key::Up | Key::PageUp => {
                    self.scroll = self
                        .scroll
                        .saturating_sub(if key == Key::Up { 1 } else { 8 });
                    Input::Handled
                }
                Key::Down | Key::PageDown => {
                    self.scroll = self
                        .scroll
                        .saturating_add(if key == Key::Down { 1 } else { 8 });
                    Input::Handled
                }
                // Leaving via a global key invalidates a pending confirmation.
                Key::Tab | Key::Quit | Key::Function(1..=8) | Key::Char('q' | '1'..='8') => {
                    self.confirming = None;
                    Input::Unhandled
                }
                _ => Input::Handled,
            };
        }
        match key {
            Key::Char('d' | 'D') => {
                self.details = true;
                self.scroll = 0;
            }
            Key::Up => self.selected = self.selected.saturating_sub(1),
            Key::Down => self.selected = (self.selected + 1).min(LAST_ACTION),
            Key::Home => self.selected = 0,
            Key::End => self.selected = LAST_ACTION,
            Key::PageUp => self.selected = self.selected.saturating_sub(5),
            Key::PageDown => self.selected = (self.selected + 5).min(LAST_ACTION),
            Key::Escape if !busy => return Input::Back,
            Key::Char('r' | 'R') if !busy => return Input::Refresh,
            Key::Enter if !busy => {
                if self.report.is_some() {
                    self.confirming = Some(Action::at(self.selected));
                    self.scroll = 0;
                } else {
                    self.message = "请先按 r 读取系统状态".into();
                }
            }
            Key::Enter | Key::Escape | Key::Char('r' | 'R' | 'y' | 'Y') => {}
            _ => return Input::Unhandled,
        }
        Input::Handled
    }
    pub fn footer(&self) -> &'static str {
        if self.details {
            "↑↓/PgUp/PgDn滚动 Home/End首尾 Esc返回操作列表"
        } else if self.confirming.is_some() {
            "y执行 | Enter/n/Esc取消 | ↑↓/PgUp/PgDn滚动"
        } else {
            "↑↓选择 Enter预览 r刷新 d详情 PgUp/PgDn翻页 Esc返回 | q退出"
        }
    }
    pub fn rows(&mut self, width: usize, height: usize, busy: bool) -> Vec<Line> {
        let mut rows = vec![line("Windows 系统工具", Style::Header)];
        if let Some(action) = self.confirming {
            wrapped_rows(
                &format!("确认：{}", action.label()),
                width,
                Style::Warning,
                &mut rows,
            );
            wrapped_rows(&action.details(), width, Style::Normal, &mut rows);
            if let Some(report) = &self.report {
                wrapped_rows(
                    &format!("目标用户：{}", report.fields[0].1),
                    width,
                    Style::Accent,
                    &mut rows,
                );
            }
            wrapped_rows(
                "按 y 执行；Enter / n / Esc 取消",
                width,
                Style::Warning,
                &mut rows,
            );
            self.scroll = self.scroll.min(rows.len().saturating_sub(height));
            return rows.into_iter().skip(self.scroll).take(height).collect();
        }
        if let Some(report) = &self.report {
            for (label, value) in &report.fields {
                wrapped_rows(&format!("{label}：{value}"), width, Style::Muted, &mut rows);
            }
        }
        if self.details {
            let action = Action::at(self.selected);
            wrapped_rows(&action.label(), width, Style::Header, &mut rows);
            wrapped_rows(&action.details(), width, Style::Normal, &mut rows);
            if let Action::RemoveApp(index) = action
                && let Some(report) = &self.report
            {
                let state = report
                    .apps
                    .iter()
                    .find(|a| a.0 == APPS[index].1)
                    .map_or("未读取", |a| a.1.as_str());
                wrapped_rows(state, width, Style::Accent, &mut rows);
            }
            if action == Action::RemoveAllApps
                && let Some(report) = &self.report
            {
                for (name, id) in APPS {
                    let state = report
                        .apps
                        .iter()
                        .find(|a| a.0 == id)
                        .map_or("未读取", |a| a.1.as_str());
                    wrapped_rows(&format!("{name}：{state}"), width, Style::Accent, &mut rows);
                }
            }
            if busy {
                wrapped_rows(
                    "正在处理，请等待完成后退出…",
                    width,
                    Style::Accent,
                    &mut rows,
                );
            }
            wrapped_rows(&self.message, width, Style::Warning, &mut rows);
            self.scroll = self.scroll.min(rows.len().saturating_sub(height));
            return rows.into_iter().skip(self.scroll).take(height).collect();
        }
        let first_action = rows.len();
        for index in 0..=LAST_ACTION {
            let action = Action::at(index);
            rows.push(line(
                format!(
                    "{} {}",
                    if index == self.selected { "›" } else { " " },
                    action.label()
                ),
                if index == self.selected {
                    Style::Selected
                } else {
                    Style::Normal
                },
            ));
        }
        let action = Action::at(self.selected);
        if let Action::RemoveApp(index) = action
            && let Some(report) = &self.report
        {
            let state = report
                .apps
                .iter()
                .find(|a| a.0 == APPS[index].1)
                .map_or("未读取", |a| a.1.as_str());
            wrapped_rows(
                &format!("所选应用：{state}"),
                width,
                Style::Accent,
                &mut rows,
            );
        }
        if action == Action::RemoveAllApps
            && let Some(report) = &self.report
        {
            let installed = report
                .apps
                .iter()
                .filter(|(_, state)| !state.starts_with("当前用户未安装"))
                .count();
            wrapped_rows(
                &format!(
                    "将检查 {} 个白名单应用；当前状态中有 {installed} 项已安装或未读取",
                    APPS.len()
                ),
                width,
                Style::Accent,
                &mut rows,
            );
        }
        // Keep operation results visible above the scrollable action list.
        if busy {
            rows.insert(1, line("正在处理，请等待完成后退出…", Style::Accent));
        }
        let mut messages = Vec::new();
        if !self.message.is_empty() {
            wrapped_rows(&self.message, width, Style::Warning, &mut messages);
        }
        let message_count = messages.len().min(height.saturating_sub(2));
        let available = height.saturating_sub(message_count);
        let selected_row = first_action + self.selected + usize::from(busy);
        self.scroll = self.scroll.min(selected_row);
        if selected_row >= self.scroll + available.max(1) {
            self.scroll = selected_row + 1 - available.max(1);
        }
        messages.truncate(message_count);
        messages.extend(rows.into_iter().skip(self.scroll).take(available));
        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn native_backend_query_is_read_only_and_returns_a_report() {
        if !available() {
            return;
        }
        let outcome = run(None, &AtomicBool::new(false))
            .unwrap_or_else(|e| panic!("Read-only Windows query failed: {e}"));
        assert!(!outcome.report.fields[0].1.is_empty());
        assert!(
            outcome
                .report
                .fields
                .iter()
                .any(|field| field.0 == "WSL 组件")
        );
    }
    fn report() -> Outcome {
        parse(r#"{"ok":true,"message":"","report":{"user":"fixture","admin":false,"apps":[]}}"#)
            .unwrap()
    }
    #[test]
    fn confirmation_is_explicit_and_cancellation_never_applies() {
        let mut form = Form::new();
        form.finish(Ok(report()));
        assert!(matches!(form.input(Key::Enter, false), Input::Handled));
        assert!(form.confirming.is_some());
        assert!(matches!(form.input(Key::Enter, false), Input::Handled));
        assert!(form.confirming.is_none());
        form.input(Key::End, false);
        form.input(Key::Enter, false);
        assert!(matches!(
            form.input(Key::Char('y'), false),
            Input::Apply(Action::RemoveApp(index)) if index == APPS.len() - 1
        ));
        assert!(matches!(form.input(Key::Char('y'), true), Input::Handled));
        assert!(form.report.is_none());
    }
    #[test]
    fn unknown_status_and_errors_are_not_success_and_app_ids_are_bounded() {
        let outcome = report();
        assert_eq!(outcome.report.fields[2].1, "未读取");
        assert!(
            parse(r#"{"ok":false,"message":"Access denied"}"#)
                .err()
                .unwrap()
                .contains("Access denied")
        );
        assert!(Action::RemoveApp(APPS.len()).id().is_err());
        for index in 0..=LAST_ACTION {
            assert!(!Action::at(index).id().unwrap().contains('\''));
        }
    }
    #[test]
    fn busy_or_global_navigation_cannot_dispatch_a_change() {
        let mut form = Form::new();
        form.finish(Ok(report()));
        form.input(Key::Enter, true);
        assert!(form.confirming.is_none());
        form.input(Key::Enter, false);
        assert!(matches!(form.input(Key::Tab, false), Input::Unhandled));
        assert!(form.confirming.is_none());
        form.input(Key::End, false);
        assert!(
            form.rows(40, 3, false)
                .iter()
                .any(|r| r.text.starts_with("› 卸载"))
        );
    }
    #[test]
    fn remove_all_apps_is_a_confirmed_whitelisted_action() {
        let mut form = Form::new();
        form.finish(Ok(report()));
        for _ in 0..6 {
            form.input(Key::Down, false);
        }
        form.input(Key::Enter, false);
        assert!(matches!(
            form.input(Key::Char('y'), false),
            Input::Apply(Action::RemoveAllApps)
        ));
        assert_eq!(Action::RemoveAllApps.id().unwrap(), "remove-all");
    }
}
