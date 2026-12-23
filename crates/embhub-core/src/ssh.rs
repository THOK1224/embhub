//! SSH / SFTP 远程操作（Phase 4 第一期 / H4）。
//!
//! 契约要点（docs/PLAN.md 第 1 节减法 3 与 第 208–212 行）：
//! - 调用系统 OpenSSH CLI（`ssh` / `scp`，OpenSSH 9+ 默认走 SFTP 协议传输），不新增第三方 crate。
//! - 第一期聚焦「主机配置管理 + 非交互命令执行 + SFTP 上传下载 + 日志落盘绑定指纹」。
//! - **不存储、不传递明文密码**：始终启用 `BatchMode=yes` 并带超时强杀，防止挂起在交互提示上。

use std::fmt;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fingerprint;
use crate::source::mono_now;
use crate::store::{Chunk, LogStore, SessionMeta};

/// 默认 SSH 端口。
pub const DEFAULT_SSH_PORT: u16 = 22;
/// 默认连接超时（秒）。
pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
/// 默认远程命令执行超时（毫秒）。
pub const DEFAULT_EXEC_TIMEOUT_MS: u64 = 30_000;
/// 默认 SFTP 传输超时（毫秒）。
pub const DEFAULT_TRANSFER_TIMEOUT_MS: u64 = 120_000;
/// 单次命令输出最大保留字节数（超出截断，防止撑爆内存或 IPC）。
pub const DEFAULT_SSH_OUTPUT_MAX_BYTES: usize = 256 * 1024;

const STDERR_MAX_BYTES: usize = 64 * 1024;

fn default_ssh_port() -> u16 {
    DEFAULT_SSH_PORT
}

fn default_connect_timeout_secs() -> u64 {
    DEFAULT_CONNECT_TIMEOUT_SECS
}

/// 主机公钥校验策略（对应 OpenSSH `StrictHostKeyChecking`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostKeyPolicy {
    /// TOFU（首次连接自动写入 `known_hosts`，密钥变更拒绝）。
    #[default]
    AcceptNew,
    /// 严格模式（主机必须在 `known_hosts` 中预先存在）。
    Strict,
}

impl HostKeyPolicy {
    fn as_ssh_opt(self) -> &'static str {
        match self {
            HostKeyPolicy::AcceptNew => "accept-new",
            HostKeyPolicy::Strict => "yes",
        }
    }
}

/// SSH 连接配置（绿色便携存储于 JSON，**禁止包含密码字段**）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshProfile {
    #[serde(default)]
    pub name: String,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub known_hosts_file: Option<String>,
    #[serde(default)]
    pub host_key_policy: HostKeyPolicy,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u64,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub bin_path: Option<String>,
}

/// SSH / SFTP 分类错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SshError {
    /// 系统缺少 `ssh` 或 `scp` 可执行文件。
    BinaryNotFound { binary: String, detail: String },
    /// 配置或路径参数非法。
    InvalidConfig(String),
    /// 主机公钥校验失败（TOFU 变更或 strict 未收录）。
    HostKeyRejected(String),
    /// 密钥或身份认证失败。
    AuthFailed(String),
    /// 网络连接、端口或主机名解析失败。
    ConnectionFailed(String),
    /// 子进程超时并已被终止。
    Timeout { command: String, timeout_ms: u64 },
    /// 其它子进程调用失败。
    CommandFailed {
        command: String,
        exit_code: Option<i32>,
        stderr: String,
    },
}

impl fmt::Display for SshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SshError::BinaryNotFound { binary, detail } => {
                write!(f, "未找到 {binary} 可执行文件: {detail}")
            }
            SshError::InvalidConfig(msg) => write!(f, "SSH 配置或参数无效: {msg}"),
            SshError::HostKeyRejected(msg) => write!(f, "主机密钥校验被拒绝: {msg}"),
            SshError::AuthFailed(msg) => write!(
                f,
                "SSH 认证失败（BatchMode 仅使用密钥或 ~/.ssh/config）: {msg}"
            ),
            SshError::ConnectionFailed(msg) => write!(f, "SSH 连接失败: {msg}"),
            SshError::Timeout {
                command,
                timeout_ms,
            } => write!(f, "执行 `{command}` 超时（>{timeout_ms} ms）"),
            SshError::CommandFailed {
                command,
                exit_code,
                stderr,
            } => write!(f, "执行 `{command}` 失败（退出码 {exit_code:?}）: {stderr}"),
        }
    }
}

impl std::error::Error for SshError {}

/// 非交互远程命令执行结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshExecResult {
    pub target: String,
    pub command: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub total_stdout_bytes: usize,
    pub duration_ms: u64,
    pub logged_session_id: Option<String>,
    pub logged_session_dir: Option<String>,
    pub log_note: Option<String>,
}

/// SFTP 文件传输方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferDirection {
    Upload,
    Download,
}

/// SFTP 文件传输结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshTransferResult {
    pub direction: TransferDirection,
    pub target: String,
    pub local_path: String,
    pub remote_path: String,
    pub bytes: Option<u64>,
    pub duration_ms: u64,
    pub detail: String,
}

/// 本机 OpenSSH 工具链探测结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshToolchainStatus {
    pub ssh_available: bool,
    pub ssh_version: Option<String>,
    pub scp_available: bool,
    pub note: Option<String>,
}

#[derive(Debug)]
struct ProcOutput {
    status_code: Option<i32>,
    success: bool,
    stdout: String,
    stderr: String,
    truncated: bool,
    total_stdout_bytes: usize,
}

fn read_pipe_capped<R: Read>(mut reader: R, limit: usize) -> (Vec<u8>, usize, bool) {
    let mut kept = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total = total.saturating_add(n);
                if kept.len() < limit {
                    let take = n.min(limit - kept.len());
                    kept.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (kept, total, truncated)
}

fn safe_utf8_cut_len(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let mut i = bytes.len();
    let mut cont = 0usize;
    while i > 0 && cont < 3 && (bytes[i - 1] & 0xC0) == 0x80 {
        i -= 1;
        cont += 1;
    }
    if i == 0 {
        return bytes.len();
    }
    let lead = bytes[i - 1];
    let expected = if (lead & 0x80) == 0 {
        1
    } else if (lead & 0xE0) == 0xC0 {
        2
    } else if (lead & 0xF0) == 0xE0 {
        3
    } else if (lead & 0xF8) == 0xF0 {
        4
    } else {
        1
    };
    let start = i - 1;
    if expected > 1 && start + expected > bytes.len() {
        start
    } else {
        bytes.len()
    }
}

fn decode_output(bytes: &[u8], truncated: bool) -> String {
    let slice = if truncated {
        &bytes[..safe_utf8_cut_len(bytes)]
    } else {
        bytes
    };
    String::from_utf8_lossy(slice).into_owned()
}

fn run_process_limited(
    program: &str,
    args: &[String],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<ProcOutput, SshError> {
    let display_cmd = if args.is_empty() {
        program.to_string()
    } else {
        format!("{program} {}", args.join(" "))
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: 防止桌面端调起 OpenSSH CLI 时闪烁控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SshError::BinaryNotFound {
                binary: program.to_string(),
                detail: format!("{program} 不在 PATH 中或无法访问 ({e})"),
            }
        } else {
            SshError::CommandFailed {
                command: display_cmd.clone(),
                exit_code: None,
                stderr: e.to_string(),
            }
        }
    })?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let out_handle = thread::spawn(move || match stdout_pipe {
        Some(r) => read_pipe_capped(r, max_stdout_bytes),
        None => (Vec::new(), 0, false),
    });
    let err_handle = thread::spawn(move || match stderr_pipe {
        Some(r) => read_pipe_capped(r, STDERR_MAX_BYTES),
        None => (Vec::new(), 0, false),
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(SshError::Timeout {
                        command: display_cmd,
                        timeout_ms: timeout.as_millis() as u64,
                    });
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Err(SshError::CommandFailed {
                    command: display_cmd,
                    exit_code: None,
                    stderr: e.to_string(),
                });
            }
        }
    };

    let (out_bytes, total_stdout_bytes, truncated) =
        out_handle.join().unwrap_or((Vec::new(), 0, false));
    let (err_bytes, _, err_truncated) = err_handle.join().unwrap_or((Vec::new(), 0, false));

    Ok(ProcOutput {
        status_code: status.code(),
        success: status.success(),
        stdout: decode_output(&out_bytes, truncated),
        stderr: decode_output(&err_bytes, err_truncated).trim().to_string(),
        truncated,
        total_stdout_bytes,
    })
}

fn opt_trimmed(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

/// 校验 SSH 配置参数，防止空字段或 OpenSSH 选项注入。
pub fn validate_profile(profile: &SshProfile) -> Result<(), SshError> {
    let host = profile.host.trim();
    if host.is_empty() {
        return Err(SshError::InvalidConfig(
            "主机地址（host）不能为空".to_string(),
        ));
    }
    if host.starts_with('-') || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SshError::InvalidConfig(format!(
            "主机地址 {host:?} 非法（不能以 '-' 开头或含空白/控制字符）"
        )));
    }
    if profile.port == 0 {
        return Err(SshError::InvalidConfig("端口必须 >= 1".to_string()));
    }
    let user = profile.user.trim();
    if !user.is_empty()
        && (user.starts_with('-')
            || user.contains('@')
            || user.chars().any(|c| c.is_whitespace() || c.is_control()))
    {
        return Err(SshError::InvalidConfig(format!(
            "用户名 {user:?} 非法（不能以 '-' 开头或含 '@' / 空白 / 控制字符）"
        )));
    }
    if let Some(id) = opt_trimmed(profile.identity_file.as_deref()) {
        if id.chars().any(|c| c.is_control()) {
            return Err(SshError::InvalidConfig(
                "私钥路径不能包含控制字符".to_string(),
            ));
        }
    }
    if let Some(kh) = opt_trimmed(profile.known_hosts_file.as_deref()) {
        if kh.chars().any(|c| c.is_control()) {
            return Err(SshError::InvalidConfig(
                "known_hosts 路径不能包含控制字符".to_string(),
            ));
        }
    }
    Ok(())
}

fn target_dest(profile: &SshProfile) -> String {
    let host = profile.host.trim();
    let user = profile.user.trim();
    if user.is_empty() {
        host.to_string()
    } else {
        format!("{user}@{host}")
    }
}

fn target_label(profile: &SshProfile) -> String {
    format!("{}:{}", target_dest(profile), profile.port)
}

fn push_common_ssh_opts(args: &mut Vec<String>, profile: &SshProfile, port_flag: &str) {
    let connect_secs = profile.connect_timeout_secs.clamp(1, 120);
    args.push("-o".to_string());
    args.push("BatchMode=yes".to_string());
    args.push("-o".to_string());
    args.push(format!("ConnectTimeout={connect_secs}"));
    args.push("-o".to_string());
    args.push(format!(
        "StrictHostKeyChecking={}",
        profile.host_key_policy.as_ssh_opt()
    ));
    args.push(port_flag.to_string());
    args.push(profile.port.to_string());

    if let Some(key) = opt_trimmed(profile.identity_file.as_deref()) {
        args.push("-i".to_string());
        args.push(key.to_string());
        args.push("-o".to_string());
        args.push("IdentitiesOnly=yes".to_string());
    }
    if let Some(kh) = opt_trimmed(profile.known_hosts_file.as_deref()) {
        args.push("-o".to_string());
        args.push(format!("UserKnownHostsFile={kh}"));
    }
}

/// 构造非交互 `ssh` CLI 参数列表。
pub fn build_ssh_args(profile: &SshProfile, remote_command: &str) -> Result<Vec<String>, SshError> {
    validate_profile(profile)?;
    let cmd = remote_command.trim();
    if cmd.is_empty() {
        return Err(SshError::InvalidConfig("远端命令不能为空".to_string()));
    }
    if remote_command.contains('\0') {
        return Err(SshError::InvalidConfig(
            "远端命令不能包含 NUL 字符".to_string(),
        ));
    }
    let mut args = Vec::new();
    push_common_ssh_opts(&mut args, profile, "-p");
    args.push("--".to_string());
    args.push(target_dest(profile));
    args.push(cmd.to_string());
    Ok(args)
}

/// 构造非交互 `scp`（OpenSSH 9+ 默认走 SFTP 协议）参数列表。
pub fn build_scp_args(
    profile: &SshProfile,
    direction: TransferDirection,
    local_path: &str,
    remote_path: &str,
) -> Result<Vec<String>, SshError> {
    validate_profile(profile)?;
    let local = local_path.trim();
    let remote = remote_path.trim();
    if local.is_empty() || local.chars().any(|c| c.is_control()) {
        return Err(SshError::InvalidConfig(format!("本地路径 {local:?} 非法")));
    }
    if remote.is_empty()
        || remote.starts_with('-')
        || remote.chars().any(|c| c == '\0' || c == '\r' || c == '\n')
    {
        return Err(SshError::InvalidConfig(format!(
            "远端路径 {remote:?} 非法（不能为空、不能以 '-' 开头或含换行/控制字符）"
        )));
    }

    let remote_spec = format!("{}:{remote}", target_dest(profile));
    let mut args = vec!["-B".to_string()];
    push_common_ssh_opts(&mut args, profile, "-P");
    args.push("--".to_string());
    match direction {
        TransferDirection::Upload => {
            args.push(local.to_string());
            args.push(remote_spec);
        }
        TransferDirection::Download => {
            args.push(remote_spec);
            args.push(local.to_string());
        }
    }
    Ok(args)
}

/// 根据 OpenSSH stderr 输出将故障归类。
pub fn classify_ssh_stderr(command: &str, exit_code: Option<i32>, stderr: &str) -> SshError {
    let clean = if stderr.trim().is_empty() {
        "无 stderr 输出".to_string()
    } else {
        stderr.trim().to_string()
    };
    let lower = clean.to_ascii_lowercase();
    if lower.contains("host key verification failed")
        || lower.contains("remote host identification has changed")
    {
        SshError::HostKeyRejected(clean)
    } else if lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("publickey")
    {
        SshError::AuthFailed(clean)
    } else if lower.contains("could not resolve hostname")
        || lower.contains("connection refused")
        || lower.contains("connection timed out")
        || lower.contains("no route to host")
        || lower.contains("network is unreachable")
        || lower.contains("connection closed")
        || lower.contains("broken pipe")
    {
        SshError::ConnectionFailed(clean)
    } else {
        SshError::CommandFailed {
            command: command.to_string(),
            exit_code,
            stderr: clean,
        }
    }
}

/// 探测本机系统 OpenSSH 工具链（`ssh` / `scp`）。
pub fn probe_toolchain() -> SshToolchainStatus {
    let ssh_res = run_process_limited("ssh", &["-V".to_string()], Duration::from_secs(3), 8 * 1024);
    let (ssh_available, ssh_version, mut notes) = match ssh_res {
        Ok(out) => {
            let ver_src = if !out.stderr.is_empty() {
                out.stderr
            } else {
                out.stdout
            };
            let ver = ver_src
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(ToString::to_string);
            (out.success || ver.is_some(), ver, Vec::new())
        }
        Err(e) => (false, None, vec![e.to_string()]),
    };

    let scp_res = run_process_limited("scp", &[], Duration::from_secs(3), 4 * 1024);
    let scp_available = match scp_res {
        Ok(_) => true,
        Err(SshError::BinaryNotFound { .. }) => {
            notes.push("未找到 scp 可执行文件".to_string());
            false
        }
        Err(e) => {
            notes.push(format!("探测 scp 异常: {e}"));
            false
        }
    };

    SshToolchainStatus {
        ssh_available,
        ssh_version,
        scp_available,
        note: if notes.is_empty() {
            None
        } else {
            Some(notes.join("；"))
        },
    }
}

fn effective_timeout(ms: u64, default_ms: u64) -> Duration {
    Duration::from_millis(if ms == 0 { default_ms } else { ms })
}

fn run_exec_with(
    program: &str,
    args: &[String],
    profile: &SshProfile,
    command: &str,
    timeout_ms: u64,
) -> Result<SshExecResult, SshError> {
    let timeout = effective_timeout(timeout_ms, DEFAULT_EXEC_TIMEOUT_MS);
    let started = Instant::now();
    let out = run_process_limited(program, args, timeout, DEFAULT_SSH_OUTPUT_MAX_BYTES)?;
    let duration_ms = started.elapsed().as_millis() as u64;

    // OpenSSH 自身传输/认证失败固定返回 255；其它退出码来自远端命令，保留输出交给调用方。
    if out.status_code == Some(255) {
        return Err(classify_ssh_stderr(
            &format!("{program} {}", args.join(" ")),
            out.status_code,
            &out.stderr,
        ));
    }

    Ok(SshExecResult {
        target: target_label(profile),
        command: command.trim().to_string(),
        exit_code: out.status_code,
        stdout: out.stdout,
        stderr: out.stderr,
        truncated: out.truncated,
        total_stdout_bytes: out.total_stdout_bytes,
        duration_ms,
        logged_session_id: None,
        logged_session_dir: None,
        log_note: None,
    })
}

/// 在远端执行一条非交互 SSH 命令。
pub fn exec(
    profile: &SshProfile,
    command: &str,
    timeout_ms: u64,
) -> Result<SshExecResult, SshError> {
    let args = build_ssh_args(profile, command)?;
    run_exec_with("ssh", &args, profile, command, timeout_ms)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn run_exec_and_log_with(
    program: &str,
    args: &[String],
    profile: &SshProfile,
    command: &str,
    timeout_ms: u64,
    sessions_root: &Path,
) -> Result<SshExecResult, SshError> {
    let mut res = run_exec_with(program, args, profile, command, timeout_ms)?;

    let source_cfg = format!(
        "ssh:{} cmd={}",
        res.target,
        truncate_chars(command.trim(), 64)
    );
    let meta = match opt_trimmed(profile.repo_path.as_deref()) {
        Some(repo) => {
            let bin = opt_trimmed(profile.bin_path.as_deref()).map(Path::new);
            let fp = fingerprint::collect(Path::new(repo), bin);
            SessionMeta::with_fingerprint(source_cfg, fp)
        }
        None => SessionMeta::new(source_cfg),
    };

    let mut payload = String::new();
    payload.push_str(&format!("# ssh target: {}\n", res.target));
    payload.push_str(&format!("# command: {}\n", res.command));
    payload.push_str(&format!(
        "# exit_code: {}\n",
        res.exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "none".to_string())
    ));
    if !res.stdout.is_empty() {
        payload.push_str(&res.stdout);
        if !res.stdout.ends_with('\n') {
            payload.push('\n');
        }
    }
    if !res.stderr.is_empty() {
        payload.push_str("[stderr]\n");
        payload.push_str(&res.stderr);
        if !res.stderr.ends_with('\n') {
            payload.push('\n');
        }
    }

    if let Err(e) = fs::create_dir_all(sessions_root) {
        res.log_note = Some(format!(
            "命令已执行，但创建日志目录 {} 失败: {e}",
            sessions_root.display()
        ));
        return Ok(res);
    }

    let store = Arc::new(LogStore::new(sessions_root, 8 * 1024 * 1024));
    match store.create_session(&meta) {
        Ok(id) => {
            let chunk = Chunk {
                t_mono: mono_now(),
                payload: payload.as_bytes(),
            };
            if let Err(e) = store.append(&id, &chunk) {
                res.log_note = Some(format!("命令已执行，但写入日志记录失败: {e}"));
                return Ok(res);
            }
            if let Err(e) = store.seal(&id) {
                res.log_note = Some(format!("命令已执行，但 seal 日志失败: {e}"));
                return Ok(res);
            }
            res.logged_session_dir = Some(sessions_root.join(&id.0).display().to_string());
            res.logged_session_id = Some(id.0);
        }
        Err(e) => {
            res.log_note = Some(format!("命令已执行，但创建会话日志失败: {e}"));
        }
    }
    Ok(res)
}

/// 在远端执行非交互 SSH 命令，并将输出写入 v2 `LogStore`（带固件指纹段）。
pub fn exec_and_log(
    profile: &SshProfile,
    command: &str,
    timeout_ms: u64,
    sessions_root: &Path,
) -> Result<SshExecResult, SshError> {
    let args = build_ssh_args(profile, command)?;
    run_exec_and_log_with("ssh", &args, profile, command, timeout_ms, sessions_root)
}

/// 通过 SFTP 协议（OpenSSH `scp`）上传或下载文件。
pub fn transfer(
    profile: &SshProfile,
    direction: TransferDirection,
    local_path: &Path,
    remote_path: &str,
    timeout_ms: u64,
) -> Result<SshTransferResult, SshError> {
    let local_str = local_path.to_string_lossy();
    let args = build_scp_args(profile, direction, local_str.as_ref(), remote_path)?;

    match direction {
        TransferDirection::Upload => {
            let meta = fs::metadata(local_path).map_err(|e| {
                SshError::InvalidConfig(format!(
                    "无法读取本地待上传文件 {}: {e}",
                    local_path.display()
                ))
            })?;
            if !meta.is_file() {
                return Err(SshError::InvalidConfig(format!(
                    "本地上传路径 {} 不是普通文件",
                    local_path.display()
                )));
            }
        }
        TransferDirection::Download => {
            if let Some(parent) = local_path.parent() {
                if !parent.as_os_str().is_empty() && !parent.exists() {
                    fs::create_dir_all(parent).map_err(|e| {
                        SshError::InvalidConfig(format!(
                            "创建本地下载目录 {} 失败: {e}",
                            parent.display()
                        ))
                    })?;
                }
            }
        }
    }

    let timeout = effective_timeout(timeout_ms, DEFAULT_TRANSFER_TIMEOUT_MS);
    let started = Instant::now();
    let out = run_process_limited("scp", &args, timeout, 64 * 1024)?;
    let duration_ms = started.elapsed().as_millis() as u64;

    if !out.success {
        return Err(classify_ssh_stderr(
            &format!("scp {}", args.join(" ")),
            out.status_code,
            &out.stderr,
        ));
    }

    let bytes = fs::metadata(local_path).ok().map(|m| m.len());
    let verb = match direction {
        TransferDirection::Upload => "上传",
        TransferDirection::Download => "下载",
    };
    Ok(SshTransferResult {
        direction,
        target: target_label(profile),
        local_path: local_path.display().to_string(),
        remote_path: remote_path.trim().to_string(),
        bytes,
        duration_ms,
        detail: format!(
            "{verb}完成（{}，耗时 {duration_ms} ms）",
            bytes
                .map(|b| format!("{b} 字节"))
                .unwrap_or_else(|| "大小未知".to_string())
        ),
    })
}

/// 读取绿色便携 SSH 主机配置列表；文件不存在时返回空列表。
pub fn load_profiles(path: &Path) -> Result<Vec<SshProfile>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("读取 SSH 配置文件 {} 失败: {e}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str::<Vec<SshProfile>>(&raw)
        .map_err(|e| format!("解析 SSH 配置文件 {} 失败: {e}", path.display()))
}

/// 校验并保存 SSH 主机配置列表到便携 JSON 文件。
pub fn save_profiles(path: &Path, profiles: &[SshProfile]) -> Result<(), String> {
    for (idx, p) in profiles.iter().enumerate() {
        validate_profile(p).map_err(|e| format!("第 {} 条配置无效: {e}", idx + 1))?;
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建 SSH 配置目录 {} 失败: {e}", parent.display()))?;
        }
    }
    let json =
        serde_json::to_string_pretty(profiles).map_err(|e| format!("序列化 SSH 配置失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("写入 SSH 配置文件 {} 失败: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::ByteSource;
    use crate::store::{list_sessions, read_session_header};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "embhub-ssh-test-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn base_profile() -> SshProfile {
        SshProfile {
            name: "board".to_string(),
            host: "192.168.1.50".to_string(),
            port: 22,
            user: "root".to_string(),
            identity_file: None,
            known_hosts_file: None,
            host_key_policy: HostKeyPolicy::AcceptNew,
            connect_timeout_secs: 10,
            repo_path: None,
            bin_path: None,
        }
    }

    #[test]
    fn profile_validation_rejects_empty_and_flag_injection() {
        let mut p = base_profile();
        p.host = "   ".to_string();
        assert!(matches!(
            validate_profile(&p),
            Err(SshError::InvalidConfig(_))
        ));

        p.host = "-oProxyCommand=calc".to_string();
        assert!(matches!(
            validate_profile(&p),
            Err(SshError::InvalidConfig(_))
        ));

        p.host = "192.168.1.50 extra".to_string();
        assert!(matches!(
            validate_profile(&p),
            Err(SshError::InvalidConfig(_))
        ));

        p = base_profile();
        p.port = 0;
        assert!(matches!(
            validate_profile(&p),
            Err(SshError::InvalidConfig(_))
        ));

        p = base_profile();
        p.user = "bad@user".to_string();
        assert!(matches!(
            validate_profile(&p),
            Err(SshError::InvalidConfig(_))
        ));

        p = base_profile();
        assert!(matches!(
            build_ssh_args(&p, "   "),
            Err(SshError::InvalidConfig(_))
        ));
    }

    #[test]
    fn ssh_and_scp_args_enforce_batch_mode_host_key_policy_and_separator() {
        let mut p = base_profile();
        p.port = 2222;
        p.identity_file = Some("C:\\keys\\id_ed25519".to_string());
        p.known_hosts_file = Some("C:\\keys\\known_hosts".to_string());
        p.host_key_policy = HostKeyPolicy::Strict;

        let ssh_args = build_ssh_args(&p, "uname -a").unwrap();
        assert!(ssh_args.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        assert!(ssh_args
            .windows(2)
            .any(|w| w == ["-o", "StrictHostKeyChecking=yes"]));
        assert!(ssh_args.windows(2).any(|w| w == ["-p", "2222"]));
        assert!(ssh_args
            .windows(2)
            .any(|w| w == ["-o", "IdentitiesOnly=yes"]));
        assert!(ssh_args
            .windows(2)
            .any(|w| w == ["-o", "UserKnownHostsFile=C:\\keys\\known_hosts"]));
        let sep = ssh_args.iter().position(|a| a == "--").unwrap();
        assert_eq!(ssh_args[sep + 1], "root@192.168.1.50");
        assert_eq!(ssh_args[sep + 2], "uname -a");

        let scp_up =
            build_scp_args(&p, TransferDirection::Upload, "out/fw.bin", "/tmp/fw.bin").unwrap();
        assert_eq!(scp_up[0], "-B");
        assert!(scp_up.windows(2).any(|w| w == ["-P", "2222"]));
        let sep_up = scp_up.iter().position(|a| a == "--").unwrap();
        assert_eq!(scp_up[sep_up + 1], "out/fw.bin");
        assert_eq!(scp_up[sep_up + 2], "root@192.168.1.50:/tmp/fw.bin");

        let scp_down = build_scp_args(
            &p,
            TransferDirection::Download,
            "logs/dmesg.log",
            "/var/log/dmesg",
        )
        .unwrap();
        let sep_dn = scp_down.iter().position(|a| a == "--").unwrap();
        assert_eq!(scp_down[sep_dn + 1], "root@192.168.1.50:/var/log/dmesg");
        assert_eq!(scp_down[sep_dn + 2], "logs/dmesg.log");
    }

    #[test]
    fn stderr_classifier_distinguishes_host_key_auth_and_network_errors() {
        assert!(matches!(
            classify_ssh_stderr("ssh", Some(255), "Host key verification failed."),
            SshError::HostKeyRejected(_)
        ));
        assert!(matches!(
            classify_ssh_stderr(
                "ssh",
                Some(255),
                "root@10.0.0.2: Permission denied (publickey)."
            ),
            SshError::AuthFailed(_)
        ));
        assert!(matches!(
            classify_ssh_stderr(
                "ssh",
                Some(255),
                "ssh: connect to host 10.0.0.2 port 22: Connection refused"
            ),
            SshError::ConnectionFailed(_)
        ));
        assert!(matches!(
            classify_ssh_stderr("ssh", Some(1), "unknown error"),
            SshError::CommandFailed { .. }
        ));
    }

    #[test]
    fn missing_binary_and_timeout_are_classified_without_panic() {
        let err = run_process_limited(
            "definitely-no-such-ssh-binary-99999",
            &[],
            Duration::from_secs(2),
            4096,
        )
        .unwrap_err();
        assert!(matches!(err, SshError::BinaryNotFound { .. }), "{err:?}");

        let started = Instant::now();
        #[cfg(windows)]
        let timeout_err = run_process_limited(
            "powershell",
            &[
                "-NoProfile".to_string(),
                "-Command".to_string(),
                "Start-Sleep -Seconds 5".to_string(),
            ],
            Duration::from_millis(80),
            4096,
        )
        .unwrap_err();
        #[cfg(not(windows))]
        let timeout_err =
            run_process_limited("sleep", &["5".to_string()], Duration::from_millis(80), 4096)
                .unwrap_err();
        assert!(
            matches!(timeout_err, SshError::Timeout { .. }),
            "{timeout_err:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn upload_rejects_missing_local_file_before_invoking_scp() {
        let p = base_profile();
        let ghost = temp_dir("missing-upload").join("does-not-exist.bin");
        let err = transfer(
            &p,
            TransferDirection::Upload,
            &ghost,
            "/tmp/does-not-exist.bin",
            5000,
        )
        .unwrap_err();
        assert!(matches!(err, SshError::InvalidConfig(_)), "{err:?}");
    }

    #[test]
    fn probe_toolchain_detects_local_openssh() {
        let st = probe_toolchain();
        assert!(
            st.ssh_available,
            "本机 Windows OpenSSH 必须可被探测到: {st:?}"
        );
        assert!(st.ssh_version.is_some(), "{st:?}");
        assert!(st.scp_available, "{st:?}");
    }

    #[test]
    fn exec_and_log_records_v2_session_with_fingerprint_and_replays_cleanly() {
        let base = temp_dir("exec-log");
        let repo = base.join("repo");
        let sessions_root = base.join("sessions");
        let bin = base.join("fw.bin");
        fs::create_dir_all(&repo).unwrap();
        fs::write(&bin, b"ssh-fw-payload-v1").unwrap();

        let git_ok = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git_ok(&["init"]);
        git_ok(&["config", "user.email", "ssh@embhub.local"]);
        git_ok(&["config", "user.name", "embhub-ssh"]);
        fs::write(repo.join("main.c"), "int x = 1;\n").unwrap();
        git_ok(&["add", "."]);
        git_ok(&["commit", "-m", "ssh log test"]);
        let commit_hash = git_ok(&["rev-parse", "HEAD"]);

        let mut p = base_profile();
        p.repo_path = Some(repo.display().to_string());
        p.bin_path = Some(bin.display().to_string());

        #[cfg(windows)]
        let (prog, prog_args) = (
            "cmd",
            vec!["/c".to_string(), "echo SSH_REMOTE_OK".to_string()],
        );
        #[cfg(not(windows))]
        let (prog, prog_args) = (
            "sh",
            vec!["-c".to_string(), "echo SSH_REMOTE_OK".to_string()],
        );

        let res = run_exec_and_log_with(
            prog,
            &prog_args,
            &p,
            "echo SSH_REMOTE_OK",
            5_000,
            &sessions_root,
        )
        .unwrap();
        assert_eq!(res.exit_code, Some(0));
        assert!(res.stdout.contains("SSH_REMOTE_OK"), "{}", res.stdout);
        assert!(res.log_note.is_none(), "{:?}", res.log_note);
        let sid = res.logged_session_id.expect("必须写入日志会话 id");
        let sdir = PathBuf::from(res.logged_session_dir.expect("必须返回会话目录"));

        let header = read_session_header(&sdir).unwrap();
        assert!(header.source_config.starts_with("ssh:root@192.168.1.50:22"));
        let fp = header.fingerprint.collected.expect("必须采集到固件指纹");
        assert_eq!(
            fp.commit.value().map(String::as_str),
            Some(commit_hash.as_str())
        );
        assert!(fp.bin_hash.value().unwrap().starts_with("sha256:"));

        let list = list_sessions(&sessions_root);
        assert_eq!(list.len(), 1);
        assert_eq!(list.sessions[0].id, sid);

        let store = LogStore::new(&sessions_root, 4096);
        let mut replay = store.open_replay(&crate::store::SessionId(sid)).unwrap();
        let mut replayed = Vec::new();
        let mut buf = [0u8; 256];
        loop {
            let b = replay.read(&mut buf).unwrap();
            if b.len == 0 {
                break;
            }
            replayed.extend_from_slice(&buf[..b.len]);
        }
        let text = String::from_utf8(replayed).unwrap();
        assert!(text.contains("SSH_REMOTE_OK"), "{text}");

        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn profiles_persistence_roundtrips_and_rejects_corrupt_json_or_password_field() {
        let dir = temp_dir("profiles");
        let cfg = dir.join("nested").join("ssh_profiles.json");
        assert!(load_profiles(&cfg).unwrap().is_empty());

        let p = base_profile();
        save_profiles(&cfg, std::slice::from_ref(&p)).unwrap();
        let loaded = load_profiles(&cfg).unwrap();
        assert_eq!(loaded, vec![p]);

        // 不允许包含明文密码字段（deny_unknown_fields）
        fs::write(
            &cfg,
            r#"[{"name":"x","host":"1.2.3.4","password":"secret"}]"#,
        )
        .unwrap();
        assert!(load_profiles(&cfg).is_err());

        fs::write(&cfg, "{bad json").unwrap();
        assert!(load_profiles(&cfg).is_err());

        fs::remove_dir_all(&dir).ok();
    }
}
