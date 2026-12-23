# embhub 运行与交付手册（RUNBOOK）

本手册面向开发、构建与日常使用，所有命令默认在仓库根目录以 Windows PowerShell 执行。

---

## 1. 环境与前置条件

- **操作系统**：Windows 10/11（依赖系统 WebView2 运行时；SSH/SFTP 依赖系统 OpenSSH `ssh.exe` / `scp.exe`）。
- **工具链隔离**：不要直接调用全局 `cargo`（可能缺少 MSVC 环境变量或落盘路径不对），请统一通过工作区封装 [`scripts/cargo.cmd`](../scripts/cargo.cmd) 运行：
  - 自动配置工作区内置 `.rustup`、`.cargo` 与 `target\tmp`。
  - 前端布局自检（`layout.test.js`）与 `<script>` 语法检查使用 `node`。

---

## 2. 日常构建与测试

```powershell
# 全量测试（core / cli / app）
.\scripts\cargo.cmd test

# 静态检查与格式检查（必须全部 exit 0）
.\scripts\cargo.cmd clippy --all-targets -- -D warnings
.\scripts\cargo.cmd fmt --all --check

# 纯 JS 布局求解器单测 + 前端内联脚本语法检查
node crates\embhub-app\ui\layout.test.js
node -e "const fs=require('fs'),vm=require('vm');const html=fs.readFileSync('crates/embhub-app/ui/index.html','utf8');const m=html.match(/<script>([\s\S]*)<\/script>/);new vm.Script(m[1],{filename:'index.html'});"

# 一键全量自动验收（共 30 项）
.\scripts\accept.ps1
```

> 注意：不要在被验收命令后接 `| Select-Object -First N`，提前截断管道会向子进程发送终止信号导致误报退出码 `-1`。

---

## 3. CLI 常用命令

所有无头能力均可通过 `embhub-cli` 在终端或 CI 中独立运行：

```powershell
# 1) 枚举可用串口与采集当前仓库 + 构建产物的固件指纹
.\scripts\cargo.cmd run --quiet -p embhub-cli -- list
.\scripts\cargo.cmd run --quiet -p embhub-cli -- fingerprint --repo . --bin target\release\embhub-cli.exe

# 2) 无硬件零丢失 / 背压 / 回环闭环验证
.\scripts\cargo.cmd run --quiet -p embhub-cli -- selftest --bytes 67108864 --repo . --bin docs\SPEC.md
.\scripts\cargo.cmd run --quiet -p embhub-cli -- stream --bytes 67108864 --consume stalled --display-capacity 0
.\scripts\cargo.cmd run --quiet -p embhub-cli -- loopback --bytes 1000000

# 3) 只读 Git 溯源查询（绝不修改仓库状态）
.\scripts\cargo.cmd run --quiet -p embhub-cli -- git state --repo . --json
.\scripts\cargo.cmd run --quiet -p embhub-cli -- git log --repo . --limit 10 --json
.\scripts\cargo.cmd run --quiet -p embhub-cli -- git diff --repo . --rev HEAD --json

# 4) OpenSSH 工具链检查、远程命令执行与 SFTP 传输
.\scripts\cargo.cmd run --quiet -p embhub-cli -- ssh check --json
.\scripts\cargo.cmd run --quiet -p embhub-cli -- ssh exec --host 192.168.1.50 --user pi --cmd "uname -a" --repo .
.\scripts\cargo.cmd run --quiet -p embhub-cli -- ssh upload --host 192.168.1.50 --local build\fw.bin --remote /tmp/fw.bin

# 5) 离线回放解析与报告导出（.bin / .txt / .csv）
.\scripts\cargo.cmd run --quiet -p embhub-cli -- sessions --root target\debug\embhub-data\sessions --json
.\scripts\cargo.cmd run --quiet -p embhub-cli -- replay --root target\debug\embhub-data\sessions --session <SESSION_ID> --parser line_kv --export-csv replay.csv --json

# 6) 便携工程文件 (.embproj) 初始化、查看与校验
.\scripts\cargo.cmd run --quiet -p embhub-cli -- project init --file demo.embproj --name stm32g4 --port COM7 --baud 115200 --repo .
.\scripts\cargo.cmd run --quiet -p embhub-cli -- project validate --file demo.embproj
```

---

## 4. 启动桌面端与绿色便携打包

### 开发态启动

```powershell
.\scripts\cargo.cmd run -p embhub-app
```

数据目录解析顺序（SPEC A8 绿色便携原则，不写入用户系统盘）：

1. 环境变量 `EMBHUB_DATA_DIR`（若显式设置）；
2. 与可执行文件同级的 `embhub-data\`（存放 WebView2 缓存、会话日志 `sessions/`、SSH 配置、默认工程 `default.embproj` 与导出文件 `exports/`）。

### 构建便携 Release 产物

```powershell
.\scripts\cargo.cmd build --release -p embhub-cli -p embhub-app
```

发布时仅需将以下文件放入同一个绿色目录打包即可整体迁移到另一台 Windows 机器：

- `target\release\embhub-app.exe`
- `target\release\embhub-cli.exe`
- 可选的 `.embproj` 工程文件与 `embhub-data\` 历史数据目录

---

## 5. 常见故障排查

| 现象 | 常见原因 | 处理方法 |
| --- | --- | --- |
| `cargo build` 报 `LNK1104` / 找不到 MSVC 库 | 直接调用了全局 `cargo` 而未加载 MSVC 环境 | 改用 `.\scripts\cargo.cmd ...` |
| PowerShell 提示无法运行 `accept.ps1` | 当前会话执行策略限制 | 执行 `Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass` 后重试 |
| 桌面端创建会话报错「已被另一个活跃会话占用（同口互斥）」 | 同一物理串口已在当前进程被另一会话持有，或正被外部串口工具占用 | 关闭已有会话或释放外部工具对该 COM 口的句柄 |
| 在受限沙箱中启动 GUI 报 `HRESULT 0x8000FFFF` | 无头沙箱环境禁止创建 WebView2 进程 | 在普通 Windows 桌面终端运行 `embhub-app.exe`；自动化测试仅校验后端与布局求解器 |
| `ssh_probe_toolchain` 或 `ssh exec` 失败 | 未安装 Windows OpenSSH 客户端、未配置免密私钥或主机未信任 | 安装系统 OpenSSH Client 并先在终端完成私钥与 `known_hosts` 验证 |
