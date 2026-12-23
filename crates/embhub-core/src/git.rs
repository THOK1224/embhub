//! 只读 Git 溯源查询（Phase 5 / H3）。
//!
//! 契约要点（docs/PLAN.md 第 1 节与 第 214–217 行）：
//! - 一律调用系统 `git` CLI 子进程，不引入 libgit2 / gitoxide。
//! - **严格只读**：只查询仓库状态、提交列表与单提交 diff，绝不改变用户仓库与工作区状态。
//! - 子进程统一带超时与输出上限控制，绝不 panic；所有错误分类为 [`GitError`]。

use std::fmt;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

/// 默认 git 子进程超时时间（毫秒）。
pub const DEFAULT_GIT_TIMEOUT_MS: u64 = 5_000;
/// 单次 diff 最大保留字节数（超出截断，防止大提交撑爆内存或 IPC）。
pub const DEFAULT_DIFF_MAX_BYTES: usize = 256 * 1024;
/// 默认拉取提交条数。
pub const DEFAULT_LOG_LIMIT: usize = 50;
/// 允许拉取提交条数上限。
pub const MAX_LOG_LIMIT: usize = 500;

const STAT_MAX_BYTES: usize = 64 * 1024;
const META_MAX_BYTES: usize = 128 * 1024;
const STDERR_MAX_BYTES: usize = 32 * 1024;

/// 只读 Git 操作的分类错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum GitError {
    /// 找不到系统 git 可执行文件。
    GitNotFound(String),
    /// 目标路径不存在或不是 git 仓库。
    NotARepo { path: String, detail: String },
    /// 无效的提交标识（含非法格式或不存在的对象）。
    InvalidRevision { rev: String, detail: String },
    /// 子进程执行超时并已被终止。
    Timeout { command: String, timeout_ms: u64 },
    /// 其它子进程执行失败。
    CommandFailed {
        command: String,
        exit_code: Option<i32>,
        stderr: String,
    },
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::GitNotFound(msg) => write!(f, "未找到 git 可执行文件: {msg}"),
            GitError::NotARepo { path, detail } => {
                write!(f, "路径 {path} 不是有效的 Git 仓库: {detail}")
            }
            GitError::InvalidRevision { rev, detail } => {
                write!(f, "无效的提交标识 {rev:?}: {detail}")
            }
            GitError::Timeout {
                command,
                timeout_ms,
            } => write!(f, "执行 `{command}` 超时（>{timeout_ms} ms）"),
            GitError::CommandFailed {
                command,
                exit_code,
                stderr,
            } => write!(f, "执行 `{command}` 失败（退出码 {exit_code:?}）: {stderr}"),
        }
    }
}

impl std::error::Error for GitError {}

/// 工作区变更文件条目（来自 `git status --porcelain`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangedFile {
    pub status: String,
    pub path: String,
}

/// 仓库只读状态总览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoState {
    pub repo_root: String,
    pub branch: Option<String>,
    pub detached: bool,
    pub head: Option<String>,
    pub head_note: Option<String>,
    pub dirty: bool,
    pub changed_files: Vec<ChangedFile>,
}

/// 单条提交摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitEntry {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub timestamp: i64,
    pub date_iso: String,
    pub subject: String,
}

/// 单次提交的元信息、`--stat` 与 unified diff。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitDiff {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub date_iso: String,
    pub subject: String,
    pub body: String,
    pub stat: String,
    pub diff: String,
    pub truncated: bool,
    pub total_diff_bytes: usize,
}

#[derive(Debug)]
struct CmdOutput {
    status_code: Option<i32>,
    success: bool,
    stdout: String,
    stderr: String,
    truncated: bool,
    total_stdout_bytes: usize,
}

/// 完整读取管道，最多保留 `limit` 字节但持续排空剩余输出，避免子进程阻塞在写入管道上。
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

/// 截断字节流时回退到最近一个完整 UTF-8 字符边界，避免末尾出现半截多字节字符。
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

/// 带超时与输出上限的子进程执行引擎。
fn run_command_limited(
    program: &str,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<CmdOutput, GitError> {
    let display_cmd = format!("{program} {}", args.join(" "));
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: 防止桌面端调起 CLI 子进程时闪烁控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            GitError::GitNotFound(format!("{program} 不在 PATH 中或无法访问 ({e})"))
        } else {
            GitError::CommandFailed {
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
                    return Err(GitError::Timeout {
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
                return Err(GitError::CommandFailed {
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

    Ok(CmdOutput {
        status_code: status.code(),
        success: status.success(),
        stdout: decode_output(&out_bytes, truncated),
        stderr: decode_output(&err_bytes, err_truncated).trim().to_string(),
        truncated,
        total_stdout_bytes,
    })
}

fn ensure_repo_dir(repo: &Path) -> Result<String, GitError> {
    let shown = repo.display().to_string();
    if !repo.exists() {
        return Err(GitError::NotARepo {
            path: shown,
            detail: "目录不存在".to_string(),
        });
    }
    if !repo.is_dir() {
        return Err(GitError::NotARepo {
            path: shown,
            detail: "路径不是目录".to_string(),
        });
    }
    Ok(shown)
}

fn classify_git_failure(
    repo: &Path,
    command: String,
    exit_code: Option<i32>,
    stderr: String,
) -> GitError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("not a git repository") || lower.contains("cannot change to") {
        GitError::NotARepo {
            path: repo.display().to_string(),
            detail: if stderr.is_empty() {
                "不是 git 仓库".to_string()
            } else {
                stderr
            },
        }
    } else {
        GitError::CommandFailed {
            command,
            exit_code,
            stderr: if stderr.is_empty() {
                "无 stderr 输出".to_string()
            } else {
                stderr
            },
        }
    }
}

fn run_git_limited(
    git_bin: &str,
    repo: &Path,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<CmdOutput, GitError> {
    ensure_repo_dir(repo)?;
    let repo_lossy = repo.to_string_lossy();
    let mut full_args = Vec::with_capacity(args.len() + 2);
    full_args.push("-C");
    full_args.push(repo_lossy.as_ref());
    full_args.extend_from_slice(args);
    run_command_limited(git_bin, &full_args, timeout, max_stdout_bytes)
}

fn run_git_ok(
    git_bin: &str,
    repo: &Path,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<CmdOutput, GitError> {
    let out = run_git_limited(git_bin, repo, args, timeout, max_stdout_bytes)?;
    if !out.success {
        return Err(classify_git_failure(
            repo,
            format!("{git_bin} {}", args.join(" ")),
            out.status_code,
            out.stderr,
        ));
    }
    Ok(out)
}

fn is_hex40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_unborn_head_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("needed a single revision")
        || lower.contains("does not have any commits yet")
        || lower.contains("ambiguous argument 'head'")
        || lower.contains("unknown revision")
}

fn parse_porcelain_status(stdout: &str) -> Vec<ChangedFile> {
    let mut files = Vec::new();
    for raw_line in stdout.trim_end_matches(['\r', '\n']).split('\n') {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        // `--porcelain` 前两个字符为 XY 状态码（保留第 1 个前导空格），第 3 个字符是空格，后面是路径。
        if line.len() >= 4 && line.as_bytes()[2] == b' ' {
            files.push(ChangedFile {
                status: line[..2].to_string(),
                path: line[3..].to_string(),
            });
        } else {
            files.push(ChangedFile {
                status: "??".to_string(),
                path: line.to_string(),
            });
        }
    }
    files
}

/// 查询仓库只读状态（分支 / HEAD / dirty / 变更文件列表）。
pub fn repo_state(repo: &Path) -> Result<RepoState, GitError> {
    repo_state_with_git("git", repo, Duration::from_millis(DEFAULT_GIT_TIMEOUT_MS))
}

fn repo_state_with_git(
    git_bin: &str,
    repo: &Path,
    timeout: Duration,
) -> Result<RepoState, GitError> {
    let top = run_git_ok(
        git_bin,
        repo,
        &["rev-parse", "--show-toplevel"],
        timeout,
        META_MAX_BYTES,
    )?;
    let repo_root = top.stdout.trim().to_string();

    let sym = run_git_limited(
        git_bin,
        repo,
        &["symbolic-ref", "--short", "HEAD"],
        timeout,
        META_MAX_BYTES,
    )?;
    let (branch, detached) = if sym.success {
        let name = sym.stdout.trim();
        if name.is_empty() {
            (None, true)
        } else {
            (Some(name.to_string()), false)
        }
    } else {
        (None, true)
    };

    let head_out = run_git_limited(
        git_bin,
        repo,
        &["rev-parse", "--verify", "HEAD"],
        timeout,
        META_MAX_BYTES,
    )?;
    let (head, head_note) = if head_out.success {
        let trimmed = head_out.stdout.trim();
        if is_hex40(trimmed) {
            (Some(trimmed.to_string()), None)
        } else {
            (None, Some(format!("HEAD 输出不是 40 位 hex: {trimmed:?}")))
        }
    } else if !detached && is_unborn_head_stderr(&head_out.stderr) {
        (
            None,
            Some("仓库尚无任何提交（HEAD 尚未指向提交）".to_string()),
        )
    } else {
        return Err(classify_git_failure(
            repo,
            format!("{git_bin} rev-parse --verify HEAD"),
            head_out.status_code,
            head_out.stderr,
        ));
    };

    let status_out = run_git_ok(
        git_bin,
        repo,
        &["status", "--porcelain"],
        timeout,
        META_MAX_BYTES,
    )?;
    let changed_files = parse_porcelain_status(&status_out.stdout);
    let dirty = !changed_files.is_empty();

    Ok(RepoState {
        repo_root,
        branch,
        detached,
        head,
        head_note,
        dirty,
        changed_files,
    })
}

/// 查询仓库提交历史（最多 `limit` 条，默认 50、上限 500）。
pub fn commit_log(repo: &Path, limit: usize) -> Result<Vec<CommitEntry>, GitError> {
    commit_log_with_git(
        "git",
        repo,
        limit,
        Duration::from_millis(DEFAULT_GIT_TIMEOUT_MS),
    )
}

fn commit_log_with_git(
    git_bin: &str,
    repo: &Path,
    limit: usize,
    timeout: Duration,
) -> Result<Vec<CommitEntry>, GitError> {
    let _ = run_git_ok(
        git_bin,
        repo,
        &["rev-parse", "--show-toplevel"],
        timeout,
        META_MAX_BYTES,
    )?;

    let effective = if limit == 0 {
        DEFAULT_LOG_LIMIT
    } else {
        limit.min(MAX_LOG_LIMIT)
    };
    let limit_arg = effective.to_string();
    let out = run_git_limited(
        git_bin,
        repo,
        &[
            "log",
            "-n",
            &limit_arg,
            "--no-color",
            "--format=%H%x1f%h%x1f%an%x1f%ct%x1f%cI%x1f%s%x1e",
        ],
        timeout,
        DEFAULT_DIFF_MAX_BYTES,
    )?;
    if !out.success {
        let lower = out.stderr.to_ascii_lowercase();
        if lower.contains("does not have any commits yet")
            || lower.contains("your current branch") && lower.contains("no commits")
        {
            return Ok(Vec::new());
        }
        return Err(classify_git_failure(
            repo,
            format!("{git_bin} log -n {limit_arg}"),
            out.status_code,
            out.stderr,
        ));
    }

    let mut entries = Vec::new();
    for rec in out.stdout.split('\x1e') {
        let trimmed = rec.trim_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let mut fields = trimmed.split('\x1f');
        let Some(hash) = fields.next() else {
            continue;
        };
        let Some(short_hash) = fields.next() else {
            continue;
        };
        let Some(author) = fields.next() else {
            continue;
        };
        let Some(ts_str) = fields.next() else {
            continue;
        };
        let Some(date_iso) = fields.next() else {
            continue;
        };
        let subject = fields.next().unwrap_or_default();
        entries.push(CommitEntry {
            hash: hash.trim().to_string(),
            short_hash: short_hash.trim().to_string(),
            author: author.to_string(),
            timestamp: ts_str.trim().parse::<i64>().unwrap_or(0),
            date_iso: date_iso.trim().to_string(),
            subject: subject.to_string(),
        });
    }
    Ok(entries)
}

fn validate_rev_input(rev: &str) -> Result<&str, GitError> {
    let rev = rev.trim();
    if rev.is_empty()
        || rev.starts_with('-')
        || rev.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(GitError::InvalidRevision {
            rev: rev.to_string(),
            detail: "提交标识不能为空、不能以 '-' 开头且不能包含空白或控制字符".to_string(),
        });
    }
    Ok(rev)
}

/// 读取指定提交的元信息、`--stat` 与 unified diff（超出上限会在 UTF-8 边界截断）。
pub fn commit_diff(repo: &Path, rev: &str) -> Result<CommitDiff, GitError> {
    commit_diff_with_git(
        "git",
        repo,
        rev,
        Duration::from_millis(DEFAULT_GIT_TIMEOUT_MS),
        DEFAULT_DIFF_MAX_BYTES,
    )
}

fn commit_diff_with_git(
    git_bin: &str,
    repo: &Path,
    rev: &str,
    timeout: Duration,
    max_diff_bytes: usize,
) -> Result<CommitDiff, GitError> {
    let clean_rev = validate_rev_input(rev)?;
    let _ = run_git_ok(
        git_bin,
        repo,
        &["rev-parse", "--show-toplevel"],
        timeout,
        META_MAX_BYTES,
    )?;

    let commit_spec = format!("{clean_rev}^{{commit}}");
    let resolved = run_git_limited(
        git_bin,
        repo,
        &["rev-parse", "--verify", &commit_spec],
        timeout,
        META_MAX_BYTES,
    )?;
    if !resolved.success {
        return Err(GitError::InvalidRevision {
            rev: clean_rev.to_string(),
            detail: if resolved.stderr.is_empty() {
                "找不到匹配的提交".to_string()
            } else {
                resolved.stderr
            },
        });
    }
    let hash = resolved.stdout.trim().to_string();
    if !is_hex40(&hash) {
        return Err(GitError::InvalidRevision {
            rev: clean_rev.to_string(),
            detail: format!("解析结果不是 40 位 hex: {hash:?}"),
        });
    }

    let meta_out = run_git_ok(
        git_bin,
        repo,
        &[
            "show",
            "-s",
            "--no-color",
            "--format=%H%x1f%h%x1f%an%x1f%cI%x1f%s%x1f%b",
            &hash,
        ],
        timeout,
        META_MAX_BYTES,
    )?;
    let mut parts = meta_out.stdout.splitn(6, '\x1f');
    let meta_hash = parts.next().unwrap_or(&hash).trim().to_string();
    let short_hash = parts.next().unwrap_or_default().trim().to_string();
    let author = parts.next().unwrap_or_default().to_string();
    let date_iso = parts.next().unwrap_or_default().trim().to_string();
    let subject = parts
        .next()
        .unwrap_or_default()
        .trim_end_matches(['\r', '\n'])
        .to_string();
    let body = parts
        .next()
        .unwrap_or_default()
        .trim_end_matches(['\r', '\n'])
        .to_string();

    let stat_out = run_git_ok(
        git_bin,
        repo,
        &["show", "--stat", "--no-color", "--format=", &hash, "--"],
        timeout,
        STAT_MAX_BYTES,
    )?;
    let diff_out = run_git_ok(
        git_bin,
        repo,
        &["show", "--patch", "--no-color", "--format=", &hash, "--"],
        timeout,
        max_diff_bytes,
    )?;

    Ok(CommitDiff {
        hash: meta_hash,
        short_hash,
        author,
        date_iso,
        subject,
        body,
        stat: stat_out.stdout.trim_end_matches(['\r', '\n']).to_string(),
        diff: diff_out.stdout.trim_end_matches(['\r', '\n']).to_string(),
        truncated: diff_out.truncated,
        total_diff_bytes: diff_out.total_stdout_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "embhub-git-test-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git_ok(repo: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git must run in test");
        assert!(
            out.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn init_repo(tag: &str) -> PathBuf {
        let dir = temp_dir(tag);
        git_ok(&dir, &["init"]);
        git_ok(&dir, &["config", "user.email", "test@embhub.local"]);
        git_ok(&dir, &["config", "user.name", "embhub-test"]);
        dir
    }

    /// 核心只读闸门：git.rs 生产代码不得出现任何会改动仓库状态的子命令。
    #[test]
    fn git_module_is_strictly_read_only() {
        let src = include_str!("git.rs");
        let production = src
            .split("#[cfg(test)]")
            .next()
            .expect("源码里应有生产代码部分");
        assert!(production.contains("pub fn repo_state"), "生产代码切片不对");
        for forbidden in [
            "checkout",
            "switch",
            "reset",
            "--hard",
            "stash",
            "rebase",
            "cherry-pick",
            "\"clean\"",
            "\"push\"",
            "\"pull\"",
            "\"merge\"",
            "\"commit\"",
            "\"branch\"",
            "\"add\"",
            "\"init\"",
        ] {
            assert!(
                !production.contains(forbidden),
                "git.rs 生产代码不允许出现 `{forbidden}`（必须严格只读）"
            );
        }
    }

    #[test]
    fn repo_state_on_temp_repo_tracks_branch_head_and_dirty_files() {
        let repo = init_repo("state");
        fs::write(repo.join("main.c"), "int main(void) { return 0; }\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "initial commit"]);

        let clean = repo_state(&repo).unwrap();
        assert!(!clean.detached);
        assert!(clean.branch.is_some(), "{clean:?}");
        assert_eq!(clean.head.as_ref().map(|h| h.len()), Some(40));
        assert!(clean.head_note.is_none());
        assert!(!clean.dirty);
        assert!(clean.changed_files.is_empty());

        // 修改已跟踪文件（--porcelain 输出以空格开头：" M main.c"），不得吞掉前导空格。
        fs::write(repo.join("main.c"), "int main(void) { return 1; }\n").unwrap();
        fs::write(repo.join("notes.txt"), "untracked\n").unwrap();
        let dirty = repo_state(&repo).unwrap();
        assert!(dirty.dirty);
        assert_eq!(dirty.changed_files.len(), 2);
        let main_entry = dirty
            .changed_files
            .iter()
            .find(|f| f.path == "main.c")
            .expect("必须列出已修改文件 main.c");
        assert_eq!(
            main_entry.status, " M",
            "第一行的前导空格不得被 trim 吞掉: {:?}",
            main_entry
        );
        let untracked_entry = dirty
            .changed_files
            .iter()
            .find(|f| f.path == "notes.txt")
            .expect("必须列出未跟踪文件 notes.txt");
        assert_eq!(untracked_entry.status, "??");

        // detached HEAD 状态
        let head_hash = clean.head.clone().unwrap();
        git_ok(&repo, &["checkout", "--detach", &head_hash]);
        let detached_state = repo_state(&repo).unwrap();
        assert!(detached_state.detached);
        assert!(detached_state.branch.is_none());
        assert_eq!(detached_state.head.as_deref(), Some(head_hash.as_str()));

        fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn empty_repo_without_commits_returns_empty_log_and_none_head() {
        let repo = init_repo("empty");
        let st = repo_state(&repo).unwrap();
        assert!(!st.detached);
        assert!(st.branch.is_some(), "unborn 分支名应可读: {st:?}");
        assert!(st.head.is_none(), "无提交仓库 HEAD 应为 None");
        assert!(st.head_note.is_some(), "应说明无提交原因");
        assert!(!st.dirty);

        let log = commit_log(&repo, 10).unwrap();
        assert!(log.is_empty(), "无提交仓库日志应为空");
        fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn not_a_repo_returns_not_a_repo_error() {
        // 临时目录在工作区 git 仓库内，放一个坏 gitdir 指针以阻止 git 向上回退到本仓库。
        let plain = temp_dir("plain");
        fs::write(plain.join(".git"), b"gitdir: /embhub/definitely/not/here\n").unwrap();
        let err = repo_state(&plain).unwrap_err();
        assert!(
            matches!(err, GitError::NotARepo { .. }),
            "非有效仓库目录应报 NotARepo: {err:?}"
        );
        let err_log = commit_log(&plain, 10).unwrap_err();
        assert!(matches!(err_log, GitError::NotARepo { .. }), "{err_log:?}");
        fs::remove_dir_all(&plain).ok();

        let missing = temp_dir("ghost-parent").join("does-not-exist");
        let err_missing = repo_state(&missing).unwrap_err();
        assert!(
            matches!(err_missing, GitError::NotARepo { .. }),
            "不存在路径应报 NotARepo: {err_missing:?}"
        );
    }

    #[test]
    fn commit_log_and_commit_diff_match_real_two_commit_repo() {
        let repo = init_repo("two-commits");
        fs::write(repo.join("fw.c"), "const char* msg = \"buggy\";\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "feat: first fw"]);
        let hash_a = git_ok(&repo, &["rev-parse", "HEAD"]);

        fs::write(repo.join("fw.c"), "const char* msg = \"fixed\";\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "fix: resolve issue"]);
        let hash_b = git_ok(&repo, &["rev-parse", "HEAD"]);

        let entries = commit_log(&repo, 10).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].hash, hash_b);
        assert_eq!(entries[0].subject, "fix: resolve issue");
        assert_eq!(entries[1].hash, hash_a);
        assert_eq!(entries[1].subject, "feat: first fw");
        assert!(entries[0].timestamp > 0);
        assert!(!entries[0].date_iso.is_empty());

        let diff_b = commit_diff(&repo, &hash_b).unwrap();
        assert_eq!(diff_b.hash, hash_b);
        assert_eq!(diff_b.subject, "fix: resolve issue");
        assert!(diff_b.stat.contains("fw.c"), "{}", diff_b.stat);
        assert!(
            diff_b.diff.contains("-\t") || diff_b.diff.contains("-const char* msg = \"buggy\";"),
            "{}",
            diff_b.diff
        );
        assert!(
            diff_b.diff.contains("+const char* msg = \"fixed\";"),
            "{}",
            diff_b.diff
        );
        assert!(!diff_b.truncated);

        fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn invalid_revision_and_flag_injection_are_rejected() {
        let repo = init_repo("bad-rev");
        fs::write(repo.join("a.txt"), "hello\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "init"]);

        for bad in [
            "",
            "   ",
            "-n1",
            "--help",
            "HEAD;rm",
            "0000000000000000000000000000000000000000",
        ] {
            let err = commit_diff(&repo, bad).unwrap_err();
            assert!(
                matches!(err, GitError::InvalidRevision { .. }),
                "{bad:?} 应返回 InvalidRevision，实际: {err:?}"
            );
        }
        fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn missing_git_binary_returns_git_not_found_without_panic() {
        let repo = temp_dir("missing-git");
        let err = repo_state_with_git(
            "definitely-no-such-git-binary-99999",
            &repo,
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(
            matches!(err, GitError::GitNotFound(_)),
            "找不到 git 应报 GitNotFound: {err:?}"
        );
        fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn timeout_kills_slow_process_and_returns_timeout_error() {
        let started = Instant::now();
        #[cfg(windows)]
        let err = run_command_limited(
            "powershell",
            &["-NoProfile", "-Command", "Start-Sleep -Seconds 5"],
            Duration::from_millis(80),
            4096,
        )
        .unwrap_err();
        #[cfg(not(windows))]
        let err =
            run_command_limited("sleep", &["5"], Duration::from_millis(80), 4096).unwrap_err();

        assert!(
            matches!(err, GitError::Timeout { .. }),
            "慢子进程应返回 Timeout: {err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "超时后必须立刻杀掉进程，不能干等 5 秒（实际 {:?}）",
            started.elapsed()
        );
    }

    #[test]
    fn large_diff_is_truncated_cleanly_on_utf8_boundary() {
        let repo = init_repo("large-diff");
        let content = "你好世界-中文测试内容-".repeat(20);
        fs::write(repo.join("utf8.txt"), &content).unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "utf8 commit"]);
        let hash = git_ok(&repo, &["rev-parse", "HEAD"]);

        let small = commit_diff_with_git(
            "git",
            &repo,
            &hash,
            Duration::from_millis(DEFAULT_GIT_TIMEOUT_MS),
            45,
        )
        .unwrap();
        assert!(small.truncated, "超出 max_diff_bytes 必须标记 truncated");
        assert!(small.total_diff_bytes > 45);
        assert!(small.diff.len() <= 45);
        assert!(
            !small.diff.contains('\u{FFFD}'),
            "UTF-8 边界截断不应产生乱码替换符: {:?}",
            small.diff
        );

        fs::remove_dir_all(&repo).ok();
    }
}
