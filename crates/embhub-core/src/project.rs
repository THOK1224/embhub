//! 便携工程文件（`.embproj`）管理（SPEC A8：目录整体打包可迁移，配置文件严格校验）。
//!
//! 工程文件以 UTF-8 JSON 保存，覆盖串口参数预设、默认协议解析器配置、
//! 关联 Git 仓库与日志根目录、以及 OpenSSH 远程板卡配置列表；
//! 顶层与子结构体均启用 `#[serde(deny_unknown_fields)]`，拒绝明文密码等未声明字段。

use std::fmt;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::parse::ParserConfig;
use crate::source::{DataBits, FlowControl, Parity, SerialFrame, StopBits};
use crate::ssh::SshProfile;

/// 当前支持的 `.embproj` schema 版本。
pub const PROJECT_SCHEMA_VERSION: u32 = 1;

/// 工程内保存的串口连接预设。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialPreset {
    #[serde(default)]
    pub port: String,
    #[serde(default = "default_baud")]
    pub baud: u32,
    #[serde(default = "default_data_bits")]
    pub data_bits: u8,
    #[serde(default = "default_parity")]
    pub parity: String,
    #[serde(default = "default_stop_bits")]
    pub stop_bits: u8,
    #[serde(default = "default_flow_control")]
    pub flow_control: String,
    #[serde(default)]
    pub repo_path: String,
    #[serde(default)]
    pub bin_path: String,
}

fn default_baud() -> u32 {
    115_200
}

fn default_data_bits() -> u8 {
    8
}

fn default_parity() -> String {
    "none".to_string()
}

fn default_stop_bits() -> u8 {
    1
}

fn default_flow_control() -> String {
    "none".to_string()
}

impl Default for SerialPreset {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud: default_baud(),
            data_bits: default_data_bits(),
            parity: default_parity(),
            stop_bits: default_stop_bits(),
            flow_control: default_flow_control(),
            repo_path: String::new(),
            bin_path: String::new(),
        }
    }
}

impl SerialPreset {
    /// 校验并映射为 `SerialFrame`（禁止非法 5N2 等串口组合进入工程文件）。
    pub fn to_serial_frame(&self) -> Result<SerialFrame, ProjectError> {
        let data_bits = match self.data_bits {
            5 => DataBits::Five,
            6 => DataBits::Six,
            7 => DataBits::Seven,
            8 => DataBits::Eight,
            other => {
                return Err(ProjectError::Invalid(format!(
                    "工程串口 data_bits 非法: {other}（只支持 5/6/7/8）"
                )));
            }
        };
        let parity = match self.parity.trim().to_ascii_lowercase().as_str() {
            "none" | "n" => Parity::None,
            "odd" | "o" => Parity::Odd,
            "even" | "e" => Parity::Even,
            other => {
                return Err(ProjectError::Invalid(format!(
                    "工程串口 parity 非法: `{other}`（可用 none|odd|even）"
                )));
            }
        };
        let stop_bits = match self.stop_bits {
            1 => StopBits::One,
            2 => StopBits::Two,
            other => {
                return Err(ProjectError::Invalid(format!(
                    "工程串口 stop_bits 非法: {other}（只支持 1/2）"
                )));
            }
        };
        let flow_control = match self.flow_control.trim().to_ascii_lowercase().as_str() {
            "none" => FlowControl::None,
            "rts_cts" | "rts/cts" | "rtscts" | "hardware" => FlowControl::RtsCts,
            "xon_xoff" | "xon/xoff" | "xonxoff" | "software" => FlowControl::XonXoff,
            other => {
                return Err(ProjectError::Invalid(format!(
                    "工程串口 flow_control 非法: `{other}`（可用 none|rts_cts|xon_xoff）"
                )));
            }
        };
        let frame = SerialFrame {
            data_bits,
            parity,
            stop_bits,
            flow_control,
        };
        frame.validate().map_err(ProjectError::Invalid)?;
        Ok(frame)
    }
}

/// 便携工程文件（`.embproj`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub serial: SerialPreset,
    #[serde(default)]
    pub parser: ParserConfig,
    #[serde(default)]
    pub git_repo: String,
    #[serde(default)]
    pub sessions_root: String,
    #[serde(default)]
    pub ssh_profiles: Vec<SshProfile>,
}

impl Default for ProjectFile {
    fn default() -> Self {
        Self {
            schema_version: PROJECT_SCHEMA_VERSION,
            name: "default-embhub-project".to_string(),
            serial: SerialPreset::default(),
            parser: ParserConfig::default(),
            git_repo: String::new(),
            sessions_root: String::new(),
            ssh_profiles: Vec::new(),
        }
    }
}

impl ProjectFile {
    /// 校验 schema 版本、串口参数、默认解析器与全部 SSH 配置。
    pub fn validate(&self) -> Result<(), ProjectError> {
        if self.schema_version != PROJECT_SCHEMA_VERSION {
            return Err(ProjectError::UnsupportedVersion(self.schema_version));
        }
        if self.name.trim().is_empty() {
            return Err(ProjectError::Invalid("工程名称 name 不能为空".to_string()));
        }
        if self.serial.baud == 0 {
            return Err(ProjectError::Invalid(
                "工程串口 baud 必须大于 0".to_string(),
            ));
        }
        self.serial.to_serial_frame()?;
        self.parser
            .validate()
            .map_err(|e| ProjectError::Invalid(e.to_string()))?;
        for profile in &self.ssh_profiles {
            crate::ssh::validate_profile(profile)
                .map_err(|e| ProjectError::Invalid(e.to_string()))?;
        }
        Ok(())
    }
}

/// `.embproj` 读写与校验错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectError {
    Io(String),
    Invalid(String),
    UnsupportedVersion(u32),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectError::Io(msg) => write!(f, "工程文件 I/O 错误: {msg}"),
            ProjectError::Invalid(msg) => write!(f, "工程配置非法: {msg}"),
            ProjectError::UnsupportedVersion(v) => write!(
                f,
                "不支持的工程文件版本 schema_version={v}（当前支持 v{PROJECT_SCHEMA_VERSION}）"
            ),
        }
    }
}

impl std::error::Error for ProjectError {}

/// 从磁盘加载并严格校验 `.embproj` 工程文件。
pub fn load_project(path: &Path) -> Result<ProjectFile, ProjectError> {
    let raw = fs::read_to_string(path).map_err(|e| ProjectError::Io(e.to_string()))?;
    let project: ProjectFile = serde_json::from_str(&raw)
        .map_err(|e| ProjectError::Invalid(format!("JSON 解析失败: {e}")))?;
    project.validate()?;
    Ok(project)
}

/// 校验并写入 `.embproj` 工程文件（自动创建父目录）。
pub fn save_project(path: &Path, project: &ProjectFile) -> Result<(), ProjectError> {
    project.validate()?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| ProjectError::Io(e.to_string()))?;
        }
    }
    let json = serde_json::to_string_pretty(project)
        .map_err(|e| ProjectError::Invalid(format!("工程序列化失败: {e}")))?;
    fs::write(path, json).map_err(|e| ProjectError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::ChecksumKind;
    use crate::ssh::HostKeyPolicy;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_path(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("embhub-proj-{}-{nanos}", std::process::id()))
            .join(name)
    }

    #[test]
    fn project_save_and_load_roundtrip_preserves_all_fields() {
        let path = make_temp_path("demo.embproj");
        let proj = ProjectFile {
            schema_version: PROJECT_SCHEMA_VERSION,
            name: "stm32g4-lab".to_string(),
            serial: SerialPreset {
                port: "COM7".to_string(),
                baud: 921_600,
                data_bits: 8,
                parity: "even".to_string(),
                stop_bits: 1,
                flow_control: "rts_cts".to_string(),
                repo_path: "firmware".to_string(),
                bin_path: "build/fw.elf".to_string(),
            },
            parser: ParserConfig::DelimitedHex {
                header: vec![0xAA, 0x55],
                trailer: vec![0xFF],
                frame_len: None,
                checksum: ChecksumKind::Sum8,
            },
            git_repo: "firmware".to_string(),
            sessions_root: "logs".to_string(),
            ssh_profiles: vec![SshProfile {
                name: "pi-bench".to_string(),
                host: "192.168.1.50".to_string(),
                port: 22,
                user: "pi".to_string(),
                identity_file: Some("id_ed25519".to_string()),
                known_hosts_file: None,
                host_key_policy: HostKeyPolicy::AcceptNew,
                connect_timeout_secs: 10,
                repo_path: None,
                bin_path: None,
            }],
        };

        save_project(&path, &proj).unwrap();
        let loaded = load_project(&path).unwrap();
        assert_eq!(loaded, proj);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn project_rejects_unknown_fields_and_plaintext_secrets() {
        let path = make_temp_path("bad-unknown.embproj");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
                "schema_version": 1,
                "name": "bad",
                "secret_password": "123"
            }"#,
        )
        .unwrap();
        let err = load_project(&path).unwrap_err();
        assert!(matches!(err, ProjectError::Invalid(_)), "{err:?}");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn project_rejects_unsupported_version_and_invalid_serial_5n2() {
        let p = ProjectFile {
            schema_version: 99,
            ..Default::default()
        };
        assert!(matches!(
            p.validate(),
            Err(ProjectError::UnsupportedVersion(99))
        ));

        let mut bad_serial = ProjectFile::default();
        bad_serial.serial.data_bits = 5;
        bad_serial.serial.stop_bits = 2;
        assert!(matches!(
            bad_serial.validate(),
            Err(ProjectError::Invalid(_))
        ));
    }

    #[test]
    fn project_rejects_invalid_nested_ssh_profile() {
        let mut proj = ProjectFile::default();
        proj.ssh_profiles.push(SshProfile {
            name: "bad".to_string(),
            host: "-oProxyCommand=evil".to_string(),
            port: 22,
            user: "root".to_string(),
            identity_file: None,
            known_hosts_file: None,
            host_key_policy: HostKeyPolicy::Strict,
            connect_timeout_secs: 5,
            repo_path: None,
            bin_path: None,
        });
        assert!(matches!(proj.validate(), Err(ProjectError::Invalid(_))));
    }
}
