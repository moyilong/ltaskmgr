use crate::{
    terminal::Key,
    ui::{Line, Style, fit},
};
use aws_sdk_s3::{Client, primitives::ByteStream};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub prefix: String,
    pub size: Option<u64>,
}

#[derive(Default)]
pub struct Browser {
    pub endpoint: String,
    pub access_key: String,
    secret_key: String,
    pub region: String,
    field: usize,
    pub connected: bool,
    pub bucket: String,
    pub prefix: String,
    pub items: Vec<Item>,
    pub selected: usize,
    pub offset: usize,
    pub token: Option<String>,
    pub page_token: Option<String>,
    pub message: String,
}

pub enum Input {
    Handled,
    Back,
    Refresh,
    Unhandled,
}

#[derive(Clone)]
pub struct Connection {
    endpoint: String,
    access_key: String,
    secret_key: String,
    region: String,
}

pub fn copy(
    source: &str,
    target: &str,
    recursive: bool,
    region: Option<&str>,
    profile: Option<&str>,
    endpoint: Option<&str>,
) -> Result<(), String> {
    let request = CopyRequest::new(source, target, recursive, region, profile, endpoint)?;
    runtime()?.block_on(async {
        let client = client(
            request.region.as_deref(),
            request.profile.as_deref(),
            request.endpoint.as_deref(),
        )
        .await;
        if request.recursive {
            copy_recursive(&client, &request.source, &request.target).await
        } else {
            copy_one(&client, &request.source, &request.target).await
        }
    })
}

struct CopyRequest {
    source: String,
    target: String,
    region: Option<String>,
    profile: Option<String>,
    endpoint: Option<String>,
    recursive: bool,
}
impl CopyRequest {
    fn new(
        source: &str,
        target: &str,
        recursive: bool,
        region: Option<&str>,
        profile: Option<&str>,
        endpoint: Option<&str>,
    ) -> Result<Self, String> {
        if ![source, target].iter().any(|s| s.starts_with("s3://")) {
            return Err("源或目标必须是 s3:// 地址".into());
        }
        Ok(Self {
            source: source.into(),
            target: target.into(),
            region: region.map(str::to_owned),
            profile: profile.map(str::to_owned),
            endpoint: endpoint.map(str::to_owned),
            recursive,
        })
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("无法初始化 S3 运行时: {e}"))
}

async fn client(region: Option<&str>, profile: Option<&str>, endpoint: Option<&str>) -> Client {
    let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());
    if let Some(region) = region {
        loader = loader.region(aws_sdk_s3::config::Region::new(region.to_owned()));
    }
    if let Some(profile) = profile {
        loader = loader.profile_name(profile);
    }
    let shared = loader.load().await;
    if let Some(endpoint) = endpoint {
        let config = aws_sdk_s3::config::Builder::from(&shared)
            .endpoint_url(endpoint)
            .force_path_style(true)
            .build();
        Client::from_conf(config)
    } else {
        Client::new(&shared)
    }
}

fn s3_uri(text: &str) -> Result<Option<(&str, &str)>, String> {
    let Some(rest) = text.strip_prefix("s3://") else {
        return Ok(None);
    };
    let (bucket, key) = rest
        .split_once('/')
        .ok_or("S3 地址必须包含存储桶和对象键")?;
    if bucket.is_empty() {
        return Err("S3 地址必须包含存储桶和对象键".into());
    }
    Ok(Some((bucket, key)))
}

async fn copy_one(client: &Client, source: &str, target: &str) -> Result<(), String> {
    match (s3_uri(source)?, s3_uri(target)?) {
        (None, Some((bucket, key))) => {
            if key.is_empty() {
                return Err("目标 S3 对象键不能为空".into());
            }
            let path = Path::new(source);
            if !path.is_file() {
                return Err(format!("源文件不存在或不是普通文件: {}", path.display()));
            }
            let length = path
                .metadata()
                .map_err(|e| format!("无法读取源文件信息: {e}"))?
                .len();
            if length > 5_000_000_000 {
                return Err("文件超过单次上传上限；当前不支持分段上传".into());
            }
            let body = ByteStream::from_path(path)
                .await
                .map_err(|e| format!("无法读取源文件: {e}"))?;
            client
                .put_object()
                .bucket(bucket)
                .key(key)
                .body(body)
                .send()
                .await
                .map_err(|e| format!("S3 上传失败: {e}"))?;
            Ok(())
        }
        (Some((bucket, key)), None) => {
            if key.is_empty() {
                return Err("源 S3 对象键不能为空".into());
            }
            let output = client
                .get_object()
                .bucket(bucket)
                .key(key)
                .send()
                .await
                .map_err(|e| format!("S3 下载失败: {e}"))?;
            let path = PathBuf::from(target);
            let path = if path.is_dir() {
                path.join(key.rsplit('/').next().unwrap_or(key))
            } else {
                path
            };
            let temporary = path.with_extension(format!(
                "{}.ltaskmgr-part",
                path.extension().and_then(|s| s.to_str()).unwrap_or("")
            ));
            let mut file = tokio::fs::File::create(&temporary)
                .await
                .map_err(|e| format!("无法创建下载文件: {e}"))?;
            let result = tokio::io::copy(&mut output.body.into_async_read(), &mut file).await;
            drop(file);
            if let Err(error) = result {
                let _ = tokio::fs::remove_file(&temporary).await;
                return Err(format!("下载中断: {error}"));
            }
            tokio::fs::rename(&temporary, &path)
                .await
                .map_err(|e| format!("无法保存下载文件: {e}"))?;
            Ok(())
        }
        (Some((source_bucket, source_key)), Some((target_bucket, target_key))) => {
            if source_key.is_empty() || target_key.is_empty() {
                return Err("S3 对象键不能为空".into());
            }
            let source_meta = client
                .head_object()
                .bucket(source_bucket)
                .key(source_key)
                .send()
                .await
                .map_err(|e| format!("无法读取源对象信息: {e}"))?;
            if source_meta
                .content_length()
                .is_some_and(|size| size > 5_000_000_000)
            {
                return Err("对象超过单次复制上限；当前不支持分段复制".into());
            }
            let encoded = format!(
                "{}/{}",
                source_bucket,
                source_key
                    .split('/')
                    .map(percent_encode)
                    .collect::<Vec<_>>()
                    .join("/")
            );
            client
                .copy_object()
                .copy_source(encoded)
                .bucket(target_bucket)
                .key(target_key)
                .send()
                .await
                .map_err(|e| format!("S3 复制失败: {e}"))?;
            Ok(())
        }
        (None, None) => Err("源或目标必须是 s3:// 地址".into()),
    }
}

async fn copy_recursive(client: &Client, source: &str, target: &str) -> Result<(), String> {
    match (s3_uri(source)?, s3_uri(target)?) {
        (None, Some((bucket, target_prefix))) => {
            let root = Path::new(source);
            if !root.is_dir() {
                return Err("--recursive 上传要求源为目录".into());
            }
            let mut stack = vec![root.to_path_buf()];
            while let Some(directory) = stack.pop() {
                for entry in
                    std::fs::read_dir(&directory).map_err(|e| format!("无法读取目录: {e}"))?
                {
                    let entry = entry.map_err(|e| format!("无法读取目录项: {e}"))?;
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                        continue;
                    }
                    if !path.is_file() {
                        continue;
                    }
                    let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
                    let key = format!(
                        "{}{}",
                        target_prefix.trim_end_matches('/'),
                        if target_prefix.is_empty() { "" } else { "/" }
                    );
                    let key = format!(
                        "{key}{}",
                        relative
                            .iter()
                            .map(|part| part.to_string_lossy())
                            .collect::<Vec<_>>()
                            .join("/")
                    );
                    copy_one(
                        client,
                        &path.to_string_lossy(),
                        &format!("s3://{bucket}/{key}"),
                    )
                    .await?;
                }
            }
            Ok(())
        }
        (Some((bucket, source_prefix)), _) => {
            let source_prefix = if source_prefix.is_empty() {
                String::new()
            } else {
                format!("{}/", source_prefix.trim_end_matches('/'))
            };
            let mut token = None;
            loop {
                let mut request = client
                    .list_objects_v2()
                    .bucket(bucket)
                    .prefix(&source_prefix);
                if let Some(value) = token {
                    request = request.continuation_token(value);
                }
                let page = request
                    .send()
                    .await
                    .map_err(|e| format!("S3 对象列表查询失败: {e}"))?;
                for object in page.contents() {
                    let Some(key) = object.key() else {
                        continue;
                    };
                    let Some(relative) = key.strip_prefix(&source_prefix) else {
                        continue;
                    };
                    if relative.is_empty() || relative.ends_with('/') {
                        continue;
                    }
                    let destination = if let Some((target_bucket, target_prefix)) = s3_uri(target)?
                    {
                        format!(
                            "s3://{target_bucket}/{}{}{}",
                            target_prefix.trim_end_matches('/'),
                            if target_prefix.is_empty() { "" } else { "/" },
                            relative
                        )
                    } else {
                        let mut path = PathBuf::from(target);
                        for part in relative.split('/') {
                            if part.is_empty() || part == "." || part == ".." || part.contains('\\')
                            {
                                return Err(format!("不安全的 S3 对象路径: {key}"));
                            }
                            path.push(part);
                        }
                        if let Some(parent) = path.parent() {
                            std::fs::create_dir_all(parent)
                                .map_err(|e| format!("无法创建目标目录: {e}"))?;
                        }
                        path.to_string_lossy().into_owned()
                    };
                    copy_one(client, &format!("s3://{bucket}/{key}"), &destination).await?;
                }
                token = page.next_continuation_token().map(str::to_owned);
                if token.is_none() {
                    break;
                }
            }
            Ok(())
        }
        (None, None) => Err("源或目标必须是 s3:// 地址".into()),
    }
}

fn percent_encode(value: &str) -> String {
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            result.push(byte as char);
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

pub fn list(
    connection: Connection,
    bucket: &str,
    prefix: &str,
    token: Option<&str>,
    stop: &AtomicBool,
) -> Result<(Vec<Item>, Option<String>), String> {
    runtime()?.block_on(async {
        let query = async {
            let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());
            if !connection.region.is_empty() {
                loader = loader.region(aws_sdk_s3::config::Region::new(connection.region.clone()));
            } else if !connection.endpoint.is_empty() {
                loader = loader.region(aws_sdk_s3::config::Region::new("us-east-1"));
            }
            let shared = loader.load().await;
            let mut config = aws_sdk_s3::config::Builder::from(&shared);
            if !connection.endpoint.is_empty() {
                config = config
                    .endpoint_url(&connection.endpoint)
                    .force_path_style(true);
            }
            if !connection.access_key.is_empty() {
                config = config.credentials_provider(aws_sdk_s3::config::Credentials::new(
                    &connection.access_key,
                    &connection.secret_key,
                    None,
                    None,
                    "ltaskmgr-s3-browser",
                ));
            }
            let client = Client::from_conf(config.build());
            let mut items = Vec::new();
            let next = if bucket.is_empty() {
                let response = client
                    .list_buckets()
                    .send()
                    .await
                    .map_err(|e| format!("S3 存储桶查询失败: {e}"))?;
                for entry in response.buckets() {
                    if let Some(name) = entry.name() {
                        items.push(Item {
                            name: format!("{name}/"),
                            prefix: name.into(),
                            size: None,
                        });
                    }
                }
                None
            } else {
                let mut request = client
                    .list_objects_v2()
                    .bucket(bucket)
                    .prefix(prefix)
                    .delimiter("/")
                    .max_keys(1000);
                if let Some(token) = token {
                    request = request.continuation_token(token);
                }
                let response = request
                    .send()
                    .await
                    .map_err(|e| format!("S3 对象查询失败: {e}"))?;
                for entry in response.common_prefixes() {
                    if let Some(key) = entry.prefix()
                        && let Some(name) = key.strip_prefix(prefix)
                    {
                        items.push(Item {
                            name: name.into(),
                            prefix: key.into(),
                            size: None,
                        });
                    }
                }
                for entry in response.contents() {
                    if let Some(key) = entry.key()
                        && key != prefix
                        && let Some(name) = key.strip_prefix(prefix)
                    {
                        let size = entry
                            .size()
                            .and_then(|value| u64::try_from(value).ok())
                            .ok_or_else(|| format!("S3 对象缺少有效大小: {key}"))?;
                        items.push(Item {
                            name: name.into(),
                            prefix: key.into(),
                            size: Some(size),
                        });
                    }
                }
                response.next_continuation_token().map(str::to_owned)
            };
            items.sort_by(|a, b| {
                a.size
                    .is_some()
                    .cmp(&b.size.is_some())
                    .then_with(|| a.name.cmp(&b.name))
            });
            Ok((items, next))
        };
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("已取消 S3 查询".into());
        }
        tokio::time::timeout(std::time::Duration::from_secs(20), query)
            .await
            .map_err(|_| "S3 查询超时（20 秒）".to_string())?
    })
}

impl Browser {
    pub fn connection(&self) -> Connection {
        Connection {
            endpoint: self.endpoint.clone(),
            access_key: self.access_key.clone(),
            secret_key: self.secret_key.clone(),
            region: self.region.clone(),
        }
    }

    pub fn close(&mut self) {
        self.secret_key.clear();
        self.connected = false;
        self.items.clear();
        self.bucket.clear();
        self.prefix.clear();
        self.message.clear();
    }

    fn connect(&mut self) -> Input {
        if !self.endpoint.is_empty()
            && !(self.endpoint.starts_with("https://") || self.endpoint.starts_with("http://"))
        {
            self.message = "EP 必须以 https:// 或 http:// 开头".into();
            return Input::Handled;
        }
        if self.access_key.is_empty() != self.secret_key.is_empty() {
            self.message = "AK 与 SK 请同时填写；都留空则使用本机 AWS 凭据配置".into();
            return Input::Handled;
        }
        self.connected = true;
        self.bucket.clear();
        self.prefix.clear();
        self.token = None;
        self.page_token = None;
        self.message.clear();
        Input::Refresh
    }

    pub fn finish(&mut self, result: Result<(Vec<Item>, Option<String>), String>) {
        match result {
            Ok((items, token)) => {
                self.items = items;
                self.token = token;
                self.selected = 0;
                self.offset = 0;
                self.message.clear();
            }
            Err(error) => {
                self.items.clear();
                self.token = None;
                self.message = error;
            }
        }
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if !self.connected {
            let draft = match self.field {
                0 => &mut self.endpoint,
                1 => &mut self.access_key,
                2 => &mut self.secret_key,
                _ => &mut self.region,
            };
            return match key {
                Key::Escape => Input::Back,
                Key::Up => {
                    self.field = self.field.saturating_sub(1);
                    Input::Handled
                }
                Key::Down | Key::Tab => {
                    self.field = (self.field + 1).min(3);
                    Input::Handled
                }
                Key::Enter if self.field < 3 => {
                    self.field += 1;
                    Input::Handled
                }
                Key::Enter => self.connect(),
                Key::Backspace => {
                    draft.pop();
                    Input::Handled
                }
                Key::Char(c) if !c.is_control() && draft.len() < 1024 => {
                    draft.push(c);
                    Input::Handled
                }
                _ => Input::Handled,
            };
        }
        match key {
            Key::Char('e' | 'E') if !busy => {
                self.connected = false;
                self.field = 0;
                Input::Handled
            }
            Key::Escape | Key::Left | Key::Backspace => {
                if busy {
                    return Input::Handled;
                }
                if self.bucket.is_empty() {
                    return Input::Back;
                }
                if self.prefix.is_empty() {
                    self.bucket.clear();
                } else {
                    self.prefix = self
                        .prefix
                        .trim_end_matches('/')
                        .rsplit_once('/')
                        .map_or(String::new(), |(parent, _)| format!("{parent}/"));
                }
                self.token = None;
                self.page_token = None;
                Input::Refresh
            }
            Key::Enter | Key::Right if !busy => {
                let Some(item) = self.items.get(self.selected) else {
                    return Input::Handled;
                };
                if item.size.is_some() {
                    self.message = format!(
                        "对象：s3://{}/{}（可用 s3-cp 命令复制）",
                        self.bucket, item.prefix
                    );
                    return Input::Handled;
                }
                if self.bucket.is_empty() {
                    self.bucket = item.prefix.clone();
                } else {
                    self.prefix = item.prefix.clone();
                }
                self.token = None;
                self.page_token = None;
                Input::Refresh
            }
            Key::Char('r' | 'R') if !busy => {
                self.token = None;
                self.page_token = None;
                Input::Refresh
            }
            Key::Char('n' | 'N') if !busy && self.token.is_some() => {
                self.page_token = self.token.take();
                Input::Refresh
            }
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                Input::Handled
            }
            Key::Down => {
                self.selected = (self.selected + 1).min(self.items.len().saturating_sub(1));
                Input::Handled
            }
            Key::PageUp => {
                self.selected = self.selected.saturating_sub(10);
                Input::Handled
            }
            Key::PageDown => {
                self.selected = (self.selected + 10).min(self.items.len().saturating_sub(1));
                Input::Handled
            }
            _ => Input::Unhandled,
        }
    }
    pub fn rows(&mut self, width: usize, height: usize, busy: bool) -> Vec<Line> {
        if !self.connected {
            let fields = [
                ("EP（可选）", self.endpoint.as_str()),
                ("AK（可选）", self.access_key.as_str()),
                (
                    "SK（可选）",
                    if self.secret_key.is_empty() {
                        ""
                    } else {
                        "••••••••"
                    },
                ),
                ("区域（可选）", self.region.as_str()),
            ];
            let mut rows = vec![Line {
                text: "S3 连接设置".into(),
                style: Style::Header,
            }];
            rows.push(Line {
                text: "请填写 EP、AK、SK；留空则使用本机 AWS 配置。SK 输入已遮盖。".into(),
                style: Style::Muted,
            });
            for (index, (label, value)) in fields.iter().enumerate() {
                rows.push(Line {
                    text: fit(
                        &format!(
                            "{} {label}: {value}{}",
                            if index == self.field { "›" } else { " " },
                            if index == self.field { "▏" } else { "" }
                        ),
                        width,
                    ),
                    style: if index == self.field {
                        Style::Selected
                    } else {
                        Style::Normal
                    },
                });
            }
            rows.push(Line {
                text: "↑↓切换字段，Enter 进入下一项；在区域项按 Enter 连接".into(),
                style: Style::Muted,
            });
            if !self.message.is_empty() {
                rows.push(Line {
                    text: fit(&self.message, width),
                    style: Style::Warning,
                });
            }
            rows.truncate(height);
            return rows;
        }
        let mut rows = vec![Line {
            text: if self.bucket.is_empty() {
                "S3 存储桶".into()
            } else {
                format!("s3://{}/{}", self.bucket, self.prefix)
            },
            style: Style::Header,
        }];
        rows.push(Line {
            text: if busy {
                "正在查询 S3…".into()
            } else {
                format!(
                    "{} 项{}",
                    self.items.len(),
                    if self.token.is_some() {
                        " · n 下一页"
                    } else {
                        ""
                    }
                )
            },
            style: Style::Muted,
        });
        let available = height.saturating_sub(3);
        if self.selected < self.offset {
            self.offset = self.selected;
        }
        if available > 0 && self.selected >= self.offset + available {
            self.offset = self.selected + 1 - available;
        }
        for (index, item) in self
            .items
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(available)
        {
            let size = item.size.map_or(String::new(), |n| format!("  {n} B"));
            rows.push(Line {
                text: fit(
                    &format!(
                        "{} {}{size}",
                        if index == self.selected { "›" } else { " " },
                        item.name
                    ),
                    width,
                ),
                style: if index == self.selected {
                    Style::Selected
                } else {
                    Style::Normal
                },
            });
        }
        if !self.message.is_empty() {
            rows.push(Line {
                text: fit(&self.message, width),
                style: Style::Warning,
            });
        }
        rows.truncate(height);
        rows
    }
    pub fn footer(&self) -> &'static str {
        if self.connected {
            "↑↓选择 Enter进入 ←/Esc返回 r刷新 n下一页 e编辑连接 | q退出"
        } else {
            "输入 EP/AK/SK/区域 · ↑↓切换 Enter继续/连接 Esc返回"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_arguments_and_paths_are_validated() {
        let request =
            CopyRequest::new("./file", "s3://bucket/dir/file", false, None, None, None).unwrap();
        assert_eq!(
            s3_uri(&request.target).unwrap(),
            Some(("bucket", "dir/file"))
        );
        assert!(CopyRequest::new("a", "b", false, None, None, None).is_err());
        assert!(s3_uri("s3://bucket").is_err());
        assert_eq!(percent_encode("空 格"), "%E7%A9%BA%20%E6%A0%BC");
    }

    #[test]
    fn browser_prompts_for_connection_and_masks_secret() {
        let mut browser = Browser::default();
        assert!(!browser.connected);
        browser.endpoint = "https://s3.example.test".into();
        browser.access_key = "access".into();
        browser.secret_key = "top-secret".into();
        browser.field = 3;
        let text = browser
            .rows(80, 12, false)
            .into_iter()
            .map(|row| row.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("EP") && text.contains("AK") && text.contains("SK"));
        assert!(!text.contains("top-secret"));
        assert!(matches!(browser.input(Key::Enter, false), Input::Refresh));
        assert!(browser.connected);
        browser.close();
        assert!(browser.secret_key.is_empty());
        assert!(!browser.connected);
    }
}
