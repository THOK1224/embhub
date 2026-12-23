//! SPEC 3.2 / A4 / A6 —— 协议解析器与离线日志回放管线。
//!
//! 设计原则：
//! - 实时解析与离线回放共享同一台确定性状态机 [`StreamParser`]；同一串 `(t_mono, bytes)`
//!   不管走实时管线还是回放管线，产出的 [`Frame`] 序列字节级一致（验证 SPEC A4）。
//! - 支持四种开箱即用的解析器：[`ParserConfig::LineKv`]、[`ParserConfig::DelimitedHex`]、
//!   [`ParserConfig::FixedLength`] 与 [`ParserConfig::RawHex`]。
//! - 所有帧切分异常（帧头前杂散字节、超长未闭合、校验和失败、非 UTF-8、定长残尾）均生成
//!   `ok = false` 且带可读 `error` 的帧，不在管线内部静默丢弃问题字节。

use std::fmt;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::source::{ByteSource, MonoMicros};
use crate::store::{FingerprintSection, LogStore, ReplaySource, SessionId};

/* ============================================================================
 *
 * 【第 1 层】数据结构、错误类型与工具函数
 *
 * ==========================================================================*/

/// `RawHex` 单帧默认切片字节数。
pub const DEFAULT_RAW_HEX_CHUNK_BYTES: usize = 32;
/// `DelimitedHex` 等待帧尾的最大缓冲长度（防止损坏流无限涨内存）。
pub const MAX_FRAME_BYTES: usize = 4096;
/// 回放一次默认返回给 UI/CLI 的最大帧数（汇总统计始终覆盖全量数据）。
pub const DEFAULT_REPLAY_FRAME_LIMIT: usize = 5000;
/// 协议解析内部读取 `ReplaySource` 的缓冲大小。
const REPLAY_READ_BUF_BYTES: usize = 4096;

fn default_raw_chunk() -> usize {
    DEFAULT_RAW_HEX_CHUNK_BYTES
}

/// 协议帧校验和类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecksumKind {
    /// 不校验。
    #[default]
    None,
    /// 8 位累加和（低 8 位），位于帧尾之前或帧末 1 字节。
    Sum8,
    /// 8 位异或和，位于帧尾之前或帧末 1 字节。
    Xor8,
    /// CRC-16/MODBUS（小端 2 字节），位于帧尾之前或帧末 2 字节。
    Crc16Modbus,
}

impl ChecksumKind {
    /// 校验字段本身占用的字节数。
    pub fn byte_len(self) -> usize {
        match self {
            ChecksumKind::None => 0,
            ChecksumKind::Sum8 | ChecksumKind::Xor8 => 1,
            ChecksumKind::Crc16Modbus => 2,
        }
    }

    /// 供 CLI/UI 使用的短名称。
    pub fn as_str(self) -> &'static str {
        match self {
            ChecksumKind::None => "none",
            ChecksumKind::Sum8 => "sum8",
            ChecksumKind::Xor8 => "xor8",
            ChecksumKind::Crc16Modbus => "crc16_modbus",
        }
    }

    /// 从字符串解析校验方式。
    pub fn parse_name(s: &str) -> Result<Self, ParseError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Ok(ChecksumKind::None),
            "sum8" => Ok(ChecksumKind::Sum8),
            "xor8" => Ok(ChecksumKind::Xor8),
            "crc16" | "crc16_modbus" | "modbus" => Ok(ChecksumKind::Crc16Modbus),
            other => Err(ParseError::InvalidConfig(format!(
                "不支持的校验类型 `{other}`（可用: none | sum8 | xor8 | crc16_modbus）"
            ))),
        }
    }
}

/// 解析器配置（实时与回放共用）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ParserConfig {
    /// 文本行协议（`\n` 分行），自动提取 `key=value`、单位与波形数值。
    #[default]
    LineKv,
    /// 十六进制定界协议（支持帧头、帧尾、固定帧长与校验和）。
    DelimitedHex {
        #[serde(default)]
        header: Vec<u8>,
        #[serde(default)]
        trailer: Vec<u8>,
        #[serde(default)]
        frame_len: Option<usize>,
        #[serde(default)]
        checksum: ChecksumKind,
    },
    /// 纯定长二进制帧（每 `frame_len` 字节一帧）。
    FixedLength {
        frame_len: usize,
        #[serde(default)]
        checksum: ChecksumKind,
    },
    /// 原始十六进制视图（按最大块长直接输出原始字节）。
    RawHex {
        #[serde(default = "default_raw_chunk")]
        max_bytes: usize,
    },
}

impl ParserConfig {
    /// 从字符串参数构造解析器配置（CLI 与 Tauri 命令共用）。
    pub fn from_parts(
        kind: &str,
        header_hex: Option<&str>,
        trailer_hex: Option<&str>,
        frame_len: Option<usize>,
        checksum: Option<&str>,
    ) -> Result<Self, ParseError> {
        let csum = match checksum {
            Some(raw) => ChecksumKind::parse_name(raw)?,
            None => ChecksumKind::None,
        };
        let cfg = match kind.trim().to_ascii_lowercase().as_str() {
            "" | "line_kv" | "line" => ParserConfig::LineKv,
            "delimited_hex" | "delimited" => ParserConfig::DelimitedHex {
                header: parse_hex_bytes(header_hex.unwrap_or_default())?,
                trailer: parse_hex_bytes(trailer_hex.unwrap_or_default())?,
                frame_len,
                checksum: csum,
            },
            "fixed_length" | "fixed" => ParserConfig::FixedLength {
                frame_len: frame_len.ok_or_else(|| {
                    ParseError::InvalidConfig(
                        "fixed_length 必须指定大于 0 的 frame_len".to_string(),
                    )
                })?,
                checksum: csum,
            },
            "raw_hex" | "raw" => ParserConfig::RawHex {
                max_bytes: frame_len.unwrap_or(DEFAULT_RAW_HEX_CHUNK_BYTES),
            },
            other => {
                return Err(ParseError::InvalidConfig(format!(
                    "不支持的解析器 `{other}`（可用: line_kv | delimited_hex | fixed_length | raw_hex）"
                )));
            }
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// 校验配置合法性，避免零长度死循环或帧长小于定界+校验字节。
    pub fn validate(&self) -> Result<(), ParseError> {
        match self {
            ParserConfig::LineKv => Ok(()),
            ParserConfig::DelimitedHex {
                header,
                trailer,
                frame_len,
                checksum,
            } => {
                if header.is_empty() && trailer.is_empty() {
                    return Err(ParseError::InvalidConfig(
                        "delimited_hex 至少需要 header 或 trailer 之一非空".to_string(),
                    ));
                }
                if let Some(len) = *frame_len {
                    let min_len = header.len() + trailer.len() + checksum.byte_len();
                    if len == 0 || len < min_len || len > MAX_FRAME_BYTES {
                        return Err(ParseError::InvalidConfig(format!(
                            "delimited_hex 的 frame_len ({len}) 必须位于 {}..={MAX_FRAME_BYTES}",
                            min_len.max(1)
                        )));
                    }
                }
                Ok(())
            }
            ParserConfig::FixedLength {
                frame_len,
                checksum,
            } => {
                let min_len = checksum.byte_len().max(1);
                if *frame_len < min_len || *frame_len > MAX_FRAME_BYTES {
                    return Err(ParseError::InvalidConfig(format!(
                        "fixed_length 的 frame_len ({frame_len}) 必须位于 {min_len}..={MAX_FRAME_BYTES}"
                    )));
                }
                Ok(())
            }
            ParserConfig::RawHex { max_bytes } => {
                if *max_bytes == 0 || *max_bytes > MAX_FRAME_BYTES {
                    return Err(ParseError::InvalidConfig(format!(
                        "raw_hex 的 max_bytes ({max_bytes}) 必须位于 1..={MAX_FRAME_BYTES}"
                    )));
                }
                Ok(())
            }
        }
    }

    /// 供汇总报告、CLI 与 UI 展示的简短标签。
    pub fn label(&self) -> String {
        match self {
            ParserConfig::LineKv => "line_kv".to_string(),
            ParserConfig::DelimitedHex {
                header,
                trailer,
                frame_len,
                checksum,
            } => format!(
                "delimited_hex(hdr={},tail={},len={},csum={})",
                format_hex_compact(header),
                format_hex_compact(trailer),
                frame_len
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "var".to_string()),
                checksum.as_str()
            ),
            ParserConfig::FixedLength {
                frame_len,
                checksum,
            } => format!("fixed_length(len={frame_len},csum={})", checksum.as_str()),
            ParserConfig::RawHex { max_bytes } => format!("raw_hex(max={max_bytes})"),
        }
    }
}

/// 字段强类型值。数值字段可直接绘制波形。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum FieldValue {
    Num(f64),
    Bool(bool),
    Text(String),
}

/// 帧内解析出的单个字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedField {
    pub name: String,
    pub value: FieldValue,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// 单帧解析输出（SPEC 3.2 `Frame`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// 帧序号（从 0 起连续递增）。
    pub seq: u64,
    /// 到达时刻（首字节进入当前帧时的单调时钟微秒）。
    pub t_mono: MonoMicros,
    /// 使用的解析器标签。
    pub parser: String,
    /// 原始字节的十六进制表示。
    pub raw_hex: String,
    /// 文本可读表示（当输入为文本或含有效 ASCII/UTF-8 时填充）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_text: Option<String>,
    /// 提取出的结构化字段。
    pub fields: Vec<ParsedField>,
    /// 是否通过帧定界、编码与校验检查。
    pub ok: bool,
    /// `ok == false` 时的明确错误原因。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 回放会话头摘要（让离线分析立即可回答"什么固件、什么来源、何时录制"）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayHeaderSummary {
    pub format_version: u32,
    pub start_wall_ms: u64,
    pub source_config: String,
    pub fingerprint: FingerprintSection,
}

/// 解析与回放汇总统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseSummary {
    pub parser: String,
    pub total_bytes: u64,
    pub total_frames: usize,
    pub ok_frames: usize,
    pub error_frames: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_t_mono: Option<MonoMicros>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_t_mono: Option<MonoMicros>,
    /// 首尾帧间隔（毫秒），用于衡量异常或会话持续时长。
    pub duration_ms: u64,
}

/// 完整离线回放报告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayParseReport {
    pub session_id: String,
    pub header: ReplayHeaderSummary,
    pub summary: ParseSummary,
    /// 是否因 `frame_limit` 对返回的 `frames` 做了截断（`summary` 仍为全量统计）。
    pub truncated: bool,
    pub frames: Vec<Frame>,
}

impl ReplayParseReport {
    /// 把某帧的 `t_mono` 换算为回放近似墙上时钟（Unix epoch 毫秒）。
    pub fn frame_wall_ms(&self, frame: &Frame) -> u64 {
        let base = self.summary.first_t_mono.unwrap_or(frame.t_mono);
        self.header.start_wall_ms + frame.t_mono.saturating_sub(base) / 1000
    }
}

/// 支持的离线导出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Bin,
    Txt,
    Csv,
}

impl ExportFormat {
    /// 从字符串或文件扩展名解析导出格式。
    pub fn parse_name(s: &str) -> Result<Self, ParseError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bin" | "raw" => Ok(ExportFormat::Bin),
            "txt" | "log" | "text" => Ok(ExportFormat::Txt),
            "csv" => Ok(ExportFormat::Csv),
            other => Err(ParseError::InvalidConfig(format!(
                "不支持的导出格式 `{other}`（可用: bin | txt | csv）"
            ))),
        }
    }
}

/// 协议解析与回放错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    InvalidConfig(String),
    Store(String),
    Io(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::InvalidConfig(msg) => write!(f, "解析配置非法: {msg}"),
            ParseError::Store(msg) => write!(f, "日志读取失败: {msg}"),
            ParseError::Io(msg) => write!(f, "导出 I/O 失败: {msg}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// 把十六进制文本（允许空格、逗号、`0x` 前缀）解码为字节数组。
pub fn parse_hex_bytes(input: &str) -> Result<Vec<u8>, ParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut hex_chars = String::with_capacity(trimmed.len());
    for token in trimmed.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        if token.is_empty() {
            continue;
        }
        let body = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .unwrap_or(token);
        if body.is_empty() {
            return Err(ParseError::InvalidConfig(format!(
                "十六进制序列 `{token}` 缺少数字"
            )));
        }
        hex_chars.push_str(body);
    }
    if !hex_chars.len().is_multiple_of(2) {
        return Err(ParseError::InvalidConfig(format!(
            "十六进制序列 `{trimmed}` 长度必须是偶数"
        )));
    }
    let mut out = Vec::with_capacity(hex_chars.len() / 2);
    for pair in hex_chars.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).map_err(|_| {
            ParseError::InvalidConfig(format!("十六进制序列 `{trimmed}` 包含非 ASCII 字符"))
        })?;
        let byte = u8::from_str_radix(s, 16)
            .map_err(|_| ParseError::InvalidConfig(format!("非法十六进制字节 `{s}`")))?;
        out.push(byte);
    }
    Ok(out)
}

/// 格式化字节切片为空格分隔的大写十六进制字符串。
pub fn format_hex_spaced(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(bytes.len() * 3 - 1);
    for (idx, b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn format_hex_compact(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    if out.is_empty() {
        "-".to_string()
    } else {
        out
    }
}

/* ============================================================================
 *
 * 【第 2 层】StreamParser —— 确定性流式状态机
 *
 * ==========================================================================*/

/// 确定性协议解析器（实时字节流与离线回放共享）。
///
/// 无论输入字节流如何被分片，只要喂入的字节与到达时间戳序列不变，
/// 产出的 [`Frame`]（字段、错误标记、时间顺序）始终一致。
pub struct StreamParser {
    config: ParserConfig,
    label: String,
    buf: Vec<u8>,
    /// 与 `buf` 等长，记录每个字节进入缓冲时的到达时刻 `t_mono`。
    buf_times: Vec<MonoMicros>,
    /// 在等待帧头同步期间暂存的前导杂散字节，保证不同分片大小产出一致的异常帧边界。
    pending_junk: Vec<u8>,
    pending_junk_t: Option<MonoMicros>,
    next_seq: u64,
    total_bytes: u64,
    ok_frames: usize,
    error_frames: usize,
    first_t_mono: Option<MonoMicros>,
    last_t_mono: Option<MonoMicros>,
}

impl StreamParser {
    /// 按给定配置构造新的流式解析器。
    pub fn new(config: ParserConfig) -> Result<Self, ParseError> {
        config.validate()?;
        let label = config.label();
        Ok(Self {
            config,
            label,
            buf: Vec::with_capacity(512),
            buf_times: Vec::with_capacity(512),
            pending_junk: Vec::new(),
            pending_junk_t: None,
            next_seq: 0,
            total_bytes: 0,
            ok_frames: 0,
            error_frames: 0,
            first_t_mono: None,
            last_t_mono: None,
        })
    }

    /// 返回规范化后的解析器标签。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 喂入一块原始字节与其到达时间戳，返回本轮切出的完整帧。
    pub fn push(&mut self, t_mono: MonoMicros, chunk: &[u8]) -> Vec<Frame> {
        if chunk.is_empty() {
            return Vec::new();
        }
        self.total_bytes += chunk.len() as u64;
        self.buf.extend_from_slice(chunk);
        self.buf_times.resize(self.buf.len(), t_mono);

        let mut out = Vec::new();
        match &self.config {
            ParserConfig::LineKv => self.drain_line_kv(&mut out),
            ParserConfig::DelimitedHex { .. } => self.drain_delimited(&mut out),
            ParserConfig::FixedLength { .. } => self.drain_fixed(&mut out),
            ParserConfig::RawHex { max_bytes } => {
                let limit = *max_bytes;
                while self.buf.len() >= limit {
                    let (raw, t) = self.take_front(limit);
                    out.push(self.build_raw_hex_frame(&raw, t));
                }
            }
        }
        out
    }

    /// 在字节流结束时冲刷缓冲内尚未终结的尾部数据。
    pub fn flush(&mut self) -> Vec<Frame> {
        let mut out = Vec::new();
        if self.buf.is_empty() && self.pending_junk.is_empty() {
            return out;
        }
        if self.buf.is_empty() {
            self.flush_pending_junk(&mut out, "流结束时存在未匹配帧头的残留字节");
            return out;
        }
        let n = self.buf.len();
        let (raw, t) = self.take_front(n);
        if !self.pending_junk.is_empty() {
            self.pending_junk.extend_from_slice(&raw);
            self.flush_pending_junk(&mut out, "流结束时存在未匹配帧头的残留字节");
            return out;
        }
        match self.config.clone() {
            ParserConfig::LineKv => {
                let trimmed = trim_trailing_cr(&raw);
                if !trimmed.is_empty() {
                    out.push(self.build_line_kv_frame(trimmed, t));
                }
            }
            ParserConfig::DelimitedHex {
                header,
                trailer,
                frame_len,
                checksum,
            } => {
                // 仅有帧头、无帧尾也无固定帧长时，到达流尽头视作最后一帧。
                if trailer.is_empty() && frame_len.is_none() && raw.starts_with(&header) {
                    out.push(self.build_binary_frame(&raw, t, header.len(), 0, checksum));
                } else {
                    out.push(self.make_error_frame(
                        t,
                        &raw,
                        format!("流结束时存在未闭合的残留字节（{} B）", raw.len()),
                    ));
                }
            }
            ParserConfig::FixedLength { frame_len, .. } => {
                out.push(self.make_error_frame(
                    t,
                    &raw,
                    format!(
                        "定长帧尾部不足：期待 {frame_len} 字节，实得 {} 字节",
                        raw.len()
                    ),
                ));
            }
            ParserConfig::RawHex { .. } => {
                out.push(self.build_raw_hex_frame(&raw, t));
            }
        }
        out
    }

    /// 导出截至目前的统计摘要。
    pub fn summary(&self) -> ParseSummary {
        let duration_ms = match (self.first_t_mono, self.last_t_mono) {
            (Some(a), Some(b)) => b.saturating_sub(a) / 1000,
            _ => 0,
        };
        ParseSummary {
            parser: self.label.clone(),
            total_bytes: self.total_bytes,
            total_frames: self.ok_frames + self.error_frames,
            ok_frames: self.ok_frames,
            error_frames: self.error_frames,
            first_t_mono: self.first_t_mono,
            last_t_mono: self.last_t_mono,
            duration_ms,
        }
    }

    fn take_front(&mut self, n: usize) -> (Vec<u8>, MonoMicros) {
        let t = self.buf_times[0];
        let raw = self.buf.drain(..n).collect();
        self.buf_times.drain(..n);
        (raw, t)
    }

    fn record_frame(&mut self, mut frame: Frame) -> Frame {
        frame.seq = self.next_seq;
        self.next_seq += 1;
        if self.first_t_mono.is_none() {
            self.first_t_mono = Some(frame.t_mono);
        }
        self.last_t_mono = Some(frame.t_mono);
        if frame.ok {
            self.ok_frames += 1;
        } else {
            self.error_frames += 1;
        }
        frame
    }

    fn make_error_frame(&mut self, t_mono: MonoMicros, raw: &[u8], reason: String) -> Frame {
        self.record_frame(Frame {
            seq: 0,
            t_mono,
            parser: self.label.clone(),
            raw_hex: format_hex_spaced(raw),
            raw_text: None,
            fields: Vec::new(),
            ok: false,
            error: Some(reason),
        })
    }

    fn flush_pending_junk(&mut self, out: &mut Vec<Frame>, label: &str) {
        if self.pending_junk.is_empty() {
            return;
        }
        let junk = std::mem::take(&mut self.pending_junk);
        let t = self.pending_junk_t.take().unwrap_or(0);
        let reason = format!("{label}（{} B）", junk.len());
        out.push(self.make_error_frame(t, &junk, reason));
    }

    fn drain_line_kv(&mut self, out: &mut Vec<Frame>) {
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let (mut line, t) = self.take_front(pos + 1);
            // 去掉末尾的 \n 和可能附带的 \r。
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            let trimmed = trim_trailing_cr(&line);
            if !trimmed.is_empty() {
                out.push(self.build_line_kv_frame(trimmed, t));
            }
        }
        // 防止无换行的超长二进制垃圾把行缓冲撑爆。
        if self.buf.len() > MAX_FRAME_BYTES {
            let drain_len = MAX_FRAME_BYTES;
            let (raw, t) = self.take_front(drain_len);
            out.push(self.make_error_frame(
                t,
                &raw,
                format!("超过 {MAX_FRAME_BYTES} 字节仍未见换行符"),
            ));
        }
    }

    fn drain_delimited(&mut self, out: &mut Vec<Frame>) {
        let (header, trailer, frame_len, checksum) = match &self.config {
            ParserConfig::DelimitedHex {
                header,
                trailer,
                frame_len,
                checksum,
            } => (header.clone(), trailer.clone(), *frame_len, *checksum),
            _ => return,
        };

        loop {
            if self.buf.is_empty() {
                break;
            }
            if !header.is_empty() {
                if let Some(pos) = find_subslice(&self.buf, &header) {
                    if pos > 0 || !self.pending_junk.is_empty() {
                        if pos > 0 {
                            let (garbage, t) = self.take_front(pos);
                            if self.pending_junk_t.is_none() {
                                self.pending_junk_t = Some(t);
                            }
                            self.pending_junk.extend_from_slice(&garbage);
                        }
                        self.flush_pending_junk(out, "帧头前出现未对齐杂散数据");
                    }
                } else {
                    // 保留 header.len().saturating_sub(1) 字节作为跨 chunk 帧头前缀。
                    let keep = header.len().saturating_sub(1);
                    if self.buf.len() > keep {
                        let drop_n = self.buf.len() - keep;
                        let (garbage, t) = self.take_front(drop_n);
                        if self.pending_junk_t.is_none() {
                            self.pending_junk_t = Some(t);
                        }
                        self.pending_junk.extend_from_slice(&garbage);
                        if self.pending_junk.len() >= MAX_FRAME_BYTES {
                            self.flush_pending_junk(out, "未见帧头，丢弃超长杂散数据");
                        }
                    }
                    break;
                }
            }

            if let Some(fixed) = frame_len {
                if self.buf.len() < fixed {
                    break;
                }
                if !trailer.is_empty() && !self.buf[..fixed].ends_with(&trailer) {
                    // 定长校验模式下帧尾不匹配：只弹出 1 字节继续重同步。
                    let (bad, t) = self.take_front(1);
                    out.push(self.make_error_frame(
                        t,
                        &bad,
                        format!("定长帧在偏移 {fixed} 处未匹配帧尾，尝试重同步"),
                    ));
                    continue;
                }
                let (raw, t) = self.take_front(fixed);
                out.push(self.build_binary_frame(&raw, t, header.len(), trailer.len(), checksum));
            } else if !trailer.is_empty() {
                let search_from = header.len();
                if self.buf.len() < search_from + trailer.len() {
                    break;
                }
                if let Some(rel_end) = find_subslice(&self.buf[search_from..], &trailer) {
                    let end = search_from + rel_end + trailer.len();
                    let (raw, t) = self.take_front(end);
                    out.push(self.build_binary_frame(
                        &raw,
                        t,
                        header.len(),
                        trailer.len(),
                        checksum,
                    ));
                } else {
                    if self.buf.len() > MAX_FRAME_BYTES {
                        let (bad, t) = self.take_front(1);
                        out.push(self.make_error_frame(
                            t,
                            &bad,
                            format!("超过 {MAX_FRAME_BYTES} 字节仍未见帧尾，前进重同步"),
                        ));
                        continue;
                    }
                    break;
                }
            } else {
                // 只有 header：等待下一个 header 出现才切分当前帧。
                let search_from = header.len().max(1);
                if self.buf.len() <= search_from {
                    break;
                }
                if let Some(rel_next) = find_subslice(&self.buf[search_from..], &header) {
                    let end = search_from + rel_next;
                    let (raw, t) = self.take_front(end);
                    out.push(self.build_binary_frame(&raw, t, header.len(), 0, checksum));
                } else if self.buf.len() > MAX_FRAME_BYTES {
                    let cut = MAX_FRAME_BYTES;
                    let (raw, t) = self.take_front(cut);
                    out.push(self.make_error_frame(
                        t,
                        &raw,
                        format!("仅帧头模式单帧超过 {MAX_FRAME_BYTES} 字节上限"),
                    ));
                } else {
                    break;
                }
            }
        }
    }

    fn drain_fixed(&mut self, out: &mut Vec<Frame>) {
        let (frame_len, checksum) = match &self.config {
            ParserConfig::FixedLength {
                frame_len,
                checksum,
            } => (*frame_len, *checksum),
            _ => return,
        };
        while self.buf.len() >= frame_len {
            let (raw, t) = self.take_front(frame_len);
            out.push(self.build_binary_frame(&raw, t, 0, 0, checksum));
        }
    }

    fn build_line_kv_frame(&mut self, raw: &[u8], t_mono: MonoMicros) -> Frame {
        match std::str::from_utf8(raw) {
            Ok(text) => {
                let fields = parse_line_fields(text);
                self.record_frame(Frame {
                    seq: 0,
                    t_mono,
                    parser: self.label.clone(),
                    raw_hex: format_hex_spaced(raw),
                    raw_text: Some(text.to_string()),
                    fields,
                    ok: true,
                    error: None,
                })
            }
            Err(err) => {
                let lossy = String::from_utf8_lossy(raw).into_owned();
                self.record_frame(Frame {
                    seq: 0,
                    t_mono,
                    parser: self.label.clone(),
                    raw_hex: format_hex_spaced(raw),
                    raw_text: Some(lossy),
                    fields: Vec::new(),
                    ok: false,
                    error: Some(format!("非 UTF-8 字节序列（偏移 {}）", err.valid_up_to())),
                })
            }
        }
    }

    fn build_binary_frame(
        &mut self,
        raw: &[u8],
        t_mono: MonoMicros,
        header_len: usize,
        trailer_len: usize,
        checksum: ChecksumKind,
    ) -> Frame {
        let csum_len = checksum.byte_len();
        let min_len = header_len + trailer_len + csum_len;
        if raw.len() < min_len {
            return self.make_error_frame(
                t_mono,
                raw,
                format!("帧长不足 {} 字节，无法容纳定界符与校验字段", min_len),
            );
        }

        let body_end = raw.len() - trailer_len;
        let data_end = body_end - csum_len;
        let (ok, error) = verify_checksum(&raw[..body_end], checksum);

        let payload = &raw[header_len..data_end];
        let mut fields = Vec::with_capacity(payload.len().min(8) + 2);
        fields.push(ParsedField {
            name: "len".to_string(),
            value: FieldValue::Num(raw.len() as f64),
            unit: Some("B".to_string()),
        });
        for (idx, &byte) in payload.iter().take(8).enumerate() {
            fields.push(ParsedField {
                name: format!("b{idx}"),
                value: FieldValue::Num(byte as f64),
                unit: None,
            });
        }
        if !payload.is_empty() {
            fields.push(ParsedField {
                name: "payload".to_string(),
                value: FieldValue::Text(format_hex_spaced(payload)),
                unit: None,
            });
        }

        self.record_frame(Frame {
            seq: 0,
            t_mono,
            parser: self.label.clone(),
            raw_hex: format_hex_spaced(raw),
            raw_text: ascii_preview_if_printable(raw),
            fields,
            ok,
            error,
        })
    }

    fn build_raw_hex_frame(&mut self, raw: &[u8], t_mono: MonoMicros) -> Frame {
        let mut fields = vec![ParsedField {
            name: "len".to_string(),
            value: FieldValue::Num(raw.len() as f64),
            unit: Some("B".to_string()),
        }];
        for (idx, &byte) in raw.iter().take(4).enumerate() {
            fields.push(ParsedField {
                name: format!("b{idx}"),
                value: FieldValue::Num(byte as f64),
                unit: None,
            });
        }
        self.record_frame(Frame {
            seq: 0,
            t_mono,
            parser: self.label.clone(),
            raw_hex: format_hex_spaced(raw),
            raw_text: ascii_preview_if_printable(raw),
            fields,
            ok: true,
            error: None,
        })
    }
}

/* ============================================================================
 *
 * 【第 3 层】文本字段提取、校验和算法与离线重放 / 导出接口
 *
 * ==========================================================================*/

fn trim_trailing_cr(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && (line[end - 1] == b'\r' || line[end - 1] == b'\n') {
        end -= 1;
    }
    &line[..end]
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn ascii_preview_if_printable(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let printable = raw
        .iter()
        .filter(|&&b| (0x20..=0x7E).contains(&b) || b == b'\t')
        .count();
    if printable * 4 >= raw.len() * 3 {
        let s: String = raw
            .iter()
            .map(|&b| {
                if (0x20..=0x7E).contains(&b) || b == b'\t' {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        Some(s)
    } else {
        None
    }
}

fn parse_line_fields(line: &str) -> Vec<ParsedField> {
    let mut fields = Vec::new();
    let mut bare_idx = 0usize;
    for raw_tok in line.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }
        if let Some((k, v)) = tok.split_once('=').or_else(|| split_kv_colon(tok)) {
            let key = k.trim();
            let val_str = v.trim();
            if !key.is_empty() && !val_str.is_empty() {
                let (value, unit) = parse_typed_value(val_str);
                fields.push(ParsedField {
                    name: key.to_string(),
                    value,
                    unit,
                });
                continue;
            }
        }
        let (value, unit) = parse_typed_value(tok);
        let name = if bare_idx == 0 && matches!(value, FieldValue::Text(_)) {
            "cmd".to_string()
        } else {
            format!("v{bare_idx}")
        };
        bare_idx += 1;
        fields.push(ParsedField { name, value, unit });
    }
    fields
}

fn split_kv_colon(tok: &str) -> Option<(&str, &str)> {
    let (k, v) = tok.split_once(':')?;
    if k.is_empty()
        || !k
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        return None;
    }
    Some((k, v))
}

fn parse_typed_value(raw: &str) -> (FieldValue, Option<String>) {
    if raw.eq_ignore_ascii_case("true") {
        return (FieldValue::Bool(true), None);
    }
    if raw.eq_ignore_ascii_case("false") {
        return (FieldValue::Bool(false), None);
    }
    // 保持 0x... 十六进制 ID（如 devid=0x0469）原文可读，不做十进制截断。
    if raw.starts_with("0x") || raw.starts_with("0X") {
        return (FieldValue::Text(raw.to_string()), None);
    }
    if let Ok(num) = raw.parse::<f64>() {
        if num.is_finite() {
            return (FieldValue::Num(num), None);
        }
    }
    const UNITS: &[&str] = &[
        "MHz", "kHz", "Hz", "mhz", "khz", "hz", "ms", "us", "ns", "mV", "mv", "mA", "ma", "rpm",
        "%", "C", "V", "A", "s",
    ];
    for &unit in UNITS {
        if let Some(prefix) = raw.strip_suffix(unit) {
            if !prefix.is_empty() {
                if let Ok(num) = prefix.parse::<f64>() {
                    if num.is_finite() {
                        return (FieldValue::Num(num), Some(unit.to_string()));
                    }
                }
            }
        }
    }
    (FieldValue::Text(raw.to_string()), None)
}

/// 验证 `[payload..][checksum]` 段的校验和。
pub fn verify_checksum(data_with_csum: &[u8], kind: ChecksumKind) -> (bool, Option<String>) {
    match kind {
        ChecksumKind::None => (true, None),
        ChecksumKind::Sum8 => {
            if data_with_csum.len() < 2 {
                return (false, Some("数据过短，缺少 Sum8 校验字节".to_string()));
            }
            let (body, tail) = data_with_csum.split_at(data_with_csum.len() - 1);
            let actual: u8 = body.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
            let expect = tail[0];
            if actual == expect {
                (true, None)
            } else {
                (
                    false,
                    Some(format!(
                        "Sum8 校验失败: 期望 {expect:#04X}, 实得 {actual:#04X}"
                    )),
                )
            }
        }
        ChecksumKind::Xor8 => {
            if data_with_csum.len() < 2 {
                return (false, Some("数据过短，缺少 Xor8 校验字节".to_string()));
            }
            let (body, tail) = data_with_csum.split_at(data_with_csum.len() - 1);
            let actual: u8 = body.iter().fold(0u8, |acc, &b| acc ^ b);
            let expect = tail[0];
            if actual == expect {
                (true, None)
            } else {
                (
                    false,
                    Some(format!(
                        "Xor8 校验失败: 期望 {expect:#04X}, 实得 {actual:#04X}"
                    )),
                )
            }
        }
        ChecksumKind::Crc16Modbus => {
            if data_with_csum.len() < 3 {
                return (
                    false,
                    Some("数据过短，缺少 CRC16-MODBUS 校验字节".to_string()),
                );
            }
            let (body, tail) = data_with_csum.split_at(data_with_csum.len() - 2);
            let actual = crc16_modbus(body);
            let expect = u16::from_le_bytes([tail[0], tail[1]]);
            if actual == expect {
                (true, None)
            } else {
                (
                    false,
                    Some(format!(
                        "CRC16-MODBUS 校验失败: 期望 {expect:#06X}, 实得 {actual:#06X}"
                    )),
                )
            }
        }
    }
}

/// 标准 CRC-16/MODBUS（初始值 0xFFFF，反射多项式 0xA001）。
pub fn crc16_modbus(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// 对内存分片 `(t_mono, slice)` 执行与回放完全同源的解析。
pub fn parse_chunks<'a, I>(
    config: ParserConfig,
    chunks: I,
) -> Result<(Vec<Frame>, ParseSummary), ParseError>
where
    I: IntoIterator<Item = (MonoMicros, &'a [u8])>,
{
    let mut parser = StreamParser::new(config)?;
    let mut frames = Vec::new();
    for (t_mono, bytes) in chunks {
        frames.extend(parser.push(t_mono, bytes));
    }
    frames.extend(parser.flush());
    let summary = parser.summary();
    Ok((frames, summary))
}

/// 从 `LogStore` 会话离线读取并通过 [`StreamParser`] 重建全部帧与异常报告（SPEC A4 / A6）。
pub fn replay_and_parse(
    root: &Path,
    session_id: &str,
    config: ParserConfig,
    frame_limit: Option<usize>,
) -> Result<ReplayParseReport, ParseError> {
    config.validate()?;
    let store = LogStore::new(root, 64 * 1024 * 1024);
    let mut replay = store
        .open_replay(&SessionId(session_id.to_string()))
        .map_err(|e| ParseError::Store(e.to_string()))?;

    let hdr = replay
        .session_header()
        .ok_or_else(|| ParseError::Store("会话头缺失".to_string()))?
        .clone();
    let header = ReplayHeaderSummary {
        format_version: hdr.format_version,
        start_wall_ms: hdr.start_wall_ms,
        source_config: hdr.source_config,
        fingerprint: hdr.fingerprint,
    };

    let (frames, summary, _) = drive_replay_source(&mut replay, config, frame_limit, false)?;
    let truncated = summary.total_frames > frames.len();
    Ok(ReplayParseReport {
        session_id: session_id.to_string(),
        header,
        summary,
        truncated,
        frames,
    })
}

fn drive_replay_source(
    replay: &mut ReplaySource,
    config: ParserConfig,
    frame_limit: Option<usize>,
    collect_raw_bytes: bool,
) -> Result<(Vec<Frame>, ParseSummary, Vec<u8>), ParseError> {
    let mut parser = StreamParser::new(config)?;
    let mut frames = Vec::new();
    let mut raw_bytes = Vec::new();
    let mut buf = [0u8; REPLAY_READ_BUF_BYTES];

    loop {
        let block = replay
            .read(&mut buf)
            .map_err(|e| ParseError::Store(e.to_string()))?;
        if block.len == 0 {
            break;
        }
        let slice = &buf[..block.len];
        if collect_raw_bytes {
            raw_bytes.extend_from_slice(slice);
        }
        let produced = parser.push(block.t_mono, slice);
        append_within_limit(&mut frames, produced, frame_limit);
    }
    let flushed = parser.flush();
    append_within_limit(&mut frames, flushed, frame_limit);
    let summary = parser.summary();
    Ok((frames, summary, raw_bytes))
}

fn append_within_limit(dst: &mut Vec<Frame>, src: Vec<Frame>, limit: Option<usize>) {
    match limit {
        Some(cap) => {
            if dst.len() >= cap {
                return;
            }
            let remain = cap - dst.len();
            dst.extend(src.into_iter().take(remain));
        }
        None => dst.extend(src),
    }
}

/// 将指定会话导出为原始 `.bin`、可读 `.txt` 或结构化 `.csv` 文件，返回写入字节数。
pub fn export_replay(
    root: &Path,
    session_id: &str,
    config: ParserConfig,
    format: ExportFormat,
    dest: &Path,
) -> Result<usize, ParseError> {
    config.validate()?;
    let store = LogStore::new(root, 64 * 1024 * 1024);
    let mut replay = store
        .open_replay(&SessionId(session_id.to_string()))
        .map_err(|e| ParseError::Store(e.to_string()))?;

    let hdr = replay
        .session_header()
        .ok_or_else(|| ParseError::Store("会话头缺失".to_string()))?
        .clone();
    let header = ReplayHeaderSummary {
        format_version: hdr.format_version,
        start_wall_ms: hdr.start_wall_ms,
        source_config: hdr.source_config,
        fingerprint: hdr.fingerprint,
    };

    let want_raw = format == ExportFormat::Bin;
    let (frames, summary, raw_bytes) = drive_replay_source(&mut replay, config, None, want_raw)?;
    let report = ReplayParseReport {
        session_id: session_id.to_string(),
        header,
        summary,
        truncated: false,
        frames,
    };

    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| ParseError::Io(e.to_string()))?;
        }
    }

    match format {
        ExportFormat::Bin => {
            fs::write(dest, &raw_bytes).map_err(|e| ParseError::Io(e.to_string()))?;
            Ok(raw_bytes.len())
        }
        ExportFormat::Txt => {
            let txt = render_txt_export(&report);
            fs::write(dest, txt.as_bytes()).map_err(|e| ParseError::Io(e.to_string()))?;
            Ok(txt.len())
        }
        ExportFormat::Csv => {
            let csv = render_csv_export(&report);
            fs::write(dest, csv.as_bytes()).map_err(|e| ParseError::Io(e.to_string()))?;
            Ok(csv.len())
        }
    }
}

fn render_txt_export(report: &ReplayParseReport) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "# embhub offline replay report");
    let _ = writeln!(out, "session_id: {}", report.session_id);
    let _ = writeln!(out, "start_wall_ms: {}", report.header.start_wall_ms);
    let _ = writeln!(out, "source: {}", report.header.source_config);
    let _ = writeln!(
        out,
        "firmware: {}",
        format_fp_line(&report.header.fingerprint)
    );
    let _ = writeln!(
        out,
        "parser: {} | total_bytes={} | frames={} (ok={}, err={}) | duration_ms={}",
        report.summary.parser,
        report.summary.total_bytes,
        report.summary.total_frames,
        report.summary.ok_frames,
        report.summary.error_frames,
        report.summary.duration_ms
    );
    let _ = writeln!(out, "---");
    for frame in &report.frames {
        let status = if frame.ok { "OK" } else { "ERR" };
        let wall_ms = report.frame_wall_ms(frame);
        let body = frame.raw_text.as_deref().unwrap_or(&frame.raw_hex);
        let err_part = frame.error.as_deref().unwrap_or("-");
        let _ = writeln!(
            out,
            "[{:05}] wall={}ms t_mono={}us {} err={} | {}",
            frame.seq, wall_ms, frame.t_mono, status, err_part, body
        );
    }
    out
}

fn render_csv_export(report: &ReplayParseReport) -> String {
    use std::fmt::Write;
    let mut out = String::from("seq,t_mono,wall_ms,ok,error,raw_hex,raw_text,fields_json\n");
    for frame in &report.frames {
        let wall_ms = report.frame_wall_ms(frame);
        let fields_json = serde_json::to_string(&frame.fields).unwrap_or_else(|_| "[]".to_string());
        let err_str = frame.error.as_deref().unwrap_or("");
        let txt_str = frame.raw_text.as_deref().unwrap_or("");
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{}",
            frame.seq,
            frame.t_mono,
            wall_ms,
            frame.ok,
            csv_escape(err_str),
            csv_escape(&frame.raw_hex),
            csv_escape(txt_str),
            csv_escape(&fields_json),
        );
    }
    out
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn format_fp_line(fp: &FingerprintSection) -> String {
    if let Some(c) = &fp.collected {
        let commit = c
            .commit
            .value()
            .map(String::as_str)
            .unwrap_or("unavailable");
        let dirty = c
            .dirty
            .value()
            .map(|d| d.to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let hash = c
            .bin_hash
            .value()
            .map(String::as_str)
            .unwrap_or("unavailable");
        let bin = c.bin_path.value().map(String::as_str).unwrap_or("none");
        format!("commit={commit} dirty={dirty} bin_path={bin} bin_hash={hash}")
    } else {
        format!(
            "not_collected({})",
            fp.not_collected.as_deref().unwrap_or("unknown")
        )
    }
}

/* ============================================================================
 *
 * 【第 4 层】单元测试（覆盖实时=回放一致性、二进制校验、A6 四问与多格式导出）
 *
 * ==========================================================================*/

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fingerprint::{Field, FirmwareFingerprint};
    use crate::store::{Chunk, SessionMeta};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("embhub-parse-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn crc16_modbus_matches_standard_check_vector() {
        assert_eq!(crc16_modbus(b"123456789"), 0x4B37);
    }

    #[test]
    fn realtime_and_replay_produce_byte_identical_frames() {
        // SPEC A4：同一字节流经实时与离线回放两条路径，产出的 Frame 与汇总必须逐字段相等。
        let dir = make_temp_dir("a4-equiv");
        let store = LogStore::new(&dir, 64);
        let sid = store
            .create_session(&SessionMeta::new("synthetic:a4"))
            .unwrap();

        let chunks: Vec<(MonoMicros, &[u8])> = vec![
            (1000, b"TICK 1 "),
            (1500, b"t=10ms temp=25.4C"),
            (2200, b"\r\nSTATS rx="),
            (2600, b"3 err=0\n"),
            (3100, b"ERR vbus=0.0V\n"),
        ];
        for (t, bytes) in &chunks {
            store
                .append(
                    &sid,
                    &Chunk {
                        t_mono: *t,
                        payload: bytes,
                    },
                )
                .unwrap();
        }
        store.seal(&sid).unwrap();

        // 路径 1：实时流式解析（直接喂与上面完全一样的块）
        let (live_frames, live_summary) =
            parse_chunks(ParserConfig::LineKv, chunks.iter().copied()).unwrap();

        // 路径 2：从磁盘打开回放，使用同一个 StreamParser
        let replay = replay_and_parse(&dir, &sid.0, ParserConfig::LineKv, None).unwrap();

        assert_eq!(live_summary, replay.summary);
        assert_eq!(live_frames, replay.frames);
        assert_eq!(replay.frames.len(), 3);
        assert_eq!(replay.frames[0].t_mono, 1000);
        assert!(replay.frames[0].fields.iter().any(|f| f.name == "temp"
            && f.value == FieldValue::Num(25.4)
            && f.unit.as_deref() == Some("C")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delimited_hex_handles_arbitrary_splits_junk_bytes_and_crc16_errors() {
        // 构造一帧合法 CRC16-MODBUS 帧 + 一帧篡改帧 + 杂散字节
        let body_ok = [0xAAu8, 0x55, 0x01, 0x10, 0x20];
        let crc_ok = crc16_modbus(&body_ok).to_le_bytes();
        let mut stream = vec![0xDE, 0xAD]; // 杂散前导字节
        stream.extend_from_slice(&body_ok);
        stream.extend_from_slice(&crc_ok);
        stream.push(0xFF);

        // 第二帧校验故意错误
        stream.extend_from_slice(&[0xAA, 0x55, 0x02, 0x99, 0x00, 0x00, 0xFF]);

        let cfg = ParserConfig::DelimitedHex {
            header: vec![0xAA, 0x55],
            trailer: vec![0xFF],
            frame_len: None,
            checksum: ChecksumKind::Crc16Modbus,
        };
        // 按 1 字节超细粒度切分喂入，验证状态机跨块重组能力。
        let (frames, summary) = parse_chunks(
            cfg,
            stream
                .chunks(1)
                .enumerate()
                .map(|(i, b)| (10_000 + i as u64 * 100, b)),
        )
        .unwrap();

        assert_eq!(summary.total_frames, 3);
        assert_eq!(summary.ok_frames, 1);
        assert_eq!(summary.error_frames, 2);
        assert!(!frames[0].ok);
        assert!(frames[1].ok);
        assert!(!frames[2].ok);
        assert!(frames[2].error.as_deref().unwrap().contains("CRC16-MODBUS"));

        // 整包喂入与逐字节喂入产出帧数量、字段、错误标记必须完全一致（除了各分片自身首字节时间戳外）
        let (whole_frames, whole_summary) = parse_chunks(
            ParserConfig::DelimitedHex {
                header: vec![0xAA, 0x55],
                trailer: vec![0xFF],
                frame_len: None,
                checksum: ChecksumKind::Crc16Modbus,
            },
            std::iter::once((10_000, stream.as_slice())),
        )
        .unwrap();
        assert_eq!(whole_summary.total_frames, summary.total_frames);
        for (a, b) in whole_frames.iter().zip(frames.iter()) {
            assert_eq!(a.raw_hex, b.raw_hex);
            assert_eq!(a.ok, b.ok);
            assert_eq!(a.error, b.error);
            assert_eq!(a.fields, b.fields);
        }
    }

    #[test]
    fn fixed_length_sum8_and_truncated_tail_are_reported() {
        let cfg = ParserConfig::FixedLength {
            frame_len: 4,
            checksum: ChecksumKind::Sum8,
        };
        let mut p = StreamParser::new(cfg).unwrap();
        let f1 = p.push(500, &[0x01, 0x02, 0x03, 0x06, 0x01, 0x02]);
        assert_eq!(f1.len(), 1);
        assert!(f1[0].ok);
        let f2 = p.flush();
        assert_eq!(f2.len(), 1);
        assert!(!f2[0].ok);
        assert!(f2[0].error.as_deref().unwrap().contains("不足"));
    }

    #[test]
    fn replay_and_parse_answers_spec_a6_four_questions_and_exports_bin_txt_csv() {
        // SPEC A6：包含"何时发生、什么固件、持续多久、前后原始字节+异常尖峰"的可查会话。
        let dir = make_temp_dir("a6-diag");
        let store = LogStore::new(&dir, 4096);
        let fp = FirmwareFingerprint {
            repo_root: Field::Value("repo".to_string()),
            commit: Field::Value("deadbeef1234deadbeef1234deadbeef1234dead".to_string()),
            dirty: Field::Value(false),
            bin_path: Field::Value("build/fw.bin".to_string()),
            bin_hash: Field::Value("sha256:abc123def456".to_string()),
            build_time: Field::Value(1_700_000_000_000),
            chip: Field::Missing("phase7".to_string()),
            probe_id: Field::Missing("phase7".to_string()),
        };
        let sid = store
            .create_session(&SessionMeta::with_fingerprint("serial:COM7@115200", fp))
            .unwrap();

        let seq_data: &[(MonoMicros, &[u8])] = &[
            (1_000_000, b"TICK 1 temp=24.5C\n"),
            (2_500_000, b"TICK 2 temp=185.0C\n"), // 数值尖峰
            (3_000_000, &[b'B', b'A', b'D', 0xFF, b'\n']), // 非 UTF-8 异常行
            (3_800_000, b"TICK 4 temp=25.1C\n"),
        ];
        for &(t, payload) in seq_data {
            store.append(&sid, &Chunk { t_mono: t, payload }).unwrap();
        }
        store.seal(&sid).unwrap();

        let report = replay_and_parse(&dir, &sid.0, ParserConfig::LineKv, None).unwrap();
        // 问题 1/2/3/4：固件版本、持续时长、出错帧、原始字节
        let collected = report.header.fingerprint.collected.as_ref().unwrap();
        assert_eq!(
            collected.commit.value().map(String::as_str),
            Some("deadbeef1234deadbeef1234deadbeef1234dead")
        );
        assert_eq!(
            collected.bin_hash.value().map(String::as_str),
            Some("sha256:abc123def456")
        );
        assert_eq!(report.summary.duration_ms, 2800);
        assert_eq!(report.summary.ok_frames, 3);
        assert_eq!(report.summary.error_frames, 1);
        assert!(!report.frames[2].ok);
        assert_eq!(report.frames[2].raw_hex, "42 41 44 FF");

        // 多格式导出验证 (.bin / .txt / .csv)
        let bin_path = dir.join("export/raw.bin");
        let txt_path = dir.join("export/frames.txt");
        let csv_path = dir.join("export/frames.csv");
        let bin_n = export_replay(
            &dir,
            &sid.0,
            ParserConfig::LineKv,
            ExportFormat::Bin,
            &bin_path,
        )
        .unwrap();
        let txt_n = export_replay(
            &dir,
            &sid.0,
            ParserConfig::LineKv,
            ExportFormat::Txt,
            &txt_path,
        )
        .unwrap();
        let csv_n = export_replay(
            &dir,
            &sid.0,
            ParserConfig::LineKv,
            ExportFormat::Csv,
            &csv_path,
        )
        .unwrap();

        assert!(bin_n > 0 && txt_n > 0 && csv_n > 0);
        let txt_body = fs::read_to_string(&txt_path).unwrap();
        assert!(txt_body.contains("deadbeef1234deadbeef1234deadbeef1234dead"));
        assert!(txt_body.contains("sha256:abc123def456"));
        let csv_body = fs::read_to_string(&csv_path).unwrap();
        assert!(csv_body.starts_with("seq,t_mono,wall_ms,ok,"));
        assert!(csv_body.contains("185"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_hex_bytes_validates_format_and_rejects_bad_input() {
        assert_eq!(
            parse_hex_bytes("AA 55, 0x0f;01").unwrap(),
            vec![0xAA, 0x55, 0x0F, 0x01]
        );
        assert!(parse_hex_bytes("abc").is_err());
        assert!(parse_hex_bytes("ZZ").is_err());
    }
}
