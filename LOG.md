# LOG — embhub 施工日志

记录每一轮做了什么、为什么这么做、验证了什么。新记录追加在**最上面**。

---

## 2026-12-13 · 第 28 轮：增量 H6（同物理口互斥、`.embproj` 便携工程、`docs/RUNBOOK.md` 与 Release 验证）

### 交付内容

- **同物理端口互斥（[`crates/embhub-core/src/source.rs`](crates/embhub-core/src/source.rs) + [`crates/embhub-core/src/lib.rs`](crates/embhub-core/src/lib.rs)）**：
  - 实现 `normalize_port_name`（去除 `\\.\` / `\\?\` 前缀，Windows 忽略大小写）、进程级独占表与 RAII `PortLease`（`Drop` 自动归还），以及 `try_claim_port` / `is_port_claimed`。
  - `SerialSource` 与独立发送句柄 `SerialSink` 均先申请 `PortLease` 再调用操作系统串口 `open`，结构体字段保证先释放系统串口句柄再释放 `lease`，避免同口重复打开竞争；`SerialSource::try_clone_sink` 共享原有读取会话的租约。
  - 新增 3 项单测验证 Win32 别名归一化拒绝、`Drop` 释放重占与未碰系统即先拒同口打开。
- **便携 `.embproj` 工程文件（[`crates/embhub-core/src/project.rs`](crates/embhub-core/src/project.rs)）**：
  - 定义 `ProjectFile`（`schema_version = 1`）、`SerialPreset`、`ProjectError` 与 `load_project` / `save_project`；启用 `#[serde(deny_unknown_fields)]` 拒绝明文密码等未声明字段，并复用 `SerialFrame::validate`、`ParserConfig::validate`、`ssh::validate_profile` 拦截 5N2 等非法串口组合与非法主机参数。
  - 新增 4 项单测覆盖往返读写、未知字段拒绝、版本与 5N2 串口拒绝、非法 SSH 配置拒绝。
- **CLI 与桌面端工程集成（[`crates/embhub-cli/src/main.rs`](crates/embhub-cli/src/main.rs)、[`crates/embhub-app/src/main.rs`](crates/embhub-app/src/main.rs)、[`crates/embhub-app/ui/index.html`](crates/embhub-app/ui/index.html)）**：
  - CLI 新增 `embhub-cli project <init|inspect|validate> --file <path.embproj> ... [--json]` 与 2 项测试。
  - App 新增 `load_project_file` / `save_project_file`（默认落便携目录 `embhub-data/default.embproj`）、H6 界面/命令双向对称闸门、`project_commands_roundtrip_and_reject_invalid_files` 单测，并在参数区加入工程保存/加载面板（串口参数、默认解析器、Git 仓库、`sessions_root` 与 SSH 配置列表一键导入导出；运行中加载工程不覆盖已打开串口）。
- **手册、验收与 Release 构建**：
  - 新增 [`docs/RUNBOOK.md`](docs/RUNBOOK.md)，更新 [`scripts/accept.ps1`](scripts/accept.ps1)（增补 P1–P2 / J1–J2，全脚本保持纯 ASCII，共 30 项）、[`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md)（G1–G22）与 [`README.md`](README.md)。
  - 执行 `.\scripts\cargo.cmd build --release -p embhub-cli -p embhub-app` 并用 `.\target\release\embhub-cli.exe fingerprint --repo . --bin target\release\embhub-app.exe` 验证 Release 产物与二进制指纹采集正常。

### 实测验证结果

- `.\scripts\cargo.cmd clippy --all-targets -- -D warnings`：exit 0
- `.\scripts\cargo.cmd test -p embhub-core`：**119 passed; 0 failed**
- `.\scripts\cargo.cmd test -p embhub-cli`：**43 passed; 0 failed**
- `.\scripts\cargo.cmd test -p embhub-app`：**36 passed; 0 failed**
- `node crates\embhub-app\ui\layout.test.js`：**40 passed; 0 failed**
- Node `vm.Script` 校验 [`ui/index.html`](crates/embhub-app/ui/index.html) 内联 JS 语法：exit 0
- `.\scripts\cargo.cmd build --release -p embhub-cli -p embhub-app`：exit 0（2m 42s）
- `git diff --quiet -- Cargo.lock`：exit 0（零新增依赖）

---

## 2026-12-13 · 第 27 轮：增量 H5（协议解析器、离线回放与原生 `<canvas>` 波形图）

### 交付内容

- **core（[`crates/embhub-core/src/parse.rs`](crates/embhub-core/src/parse.rs) + [`crates/embhub-core/src/lib.rs`](crates/embhub-core/src/lib.rs)）**：
  - 实现实时与回放共享的确定性流式解析状态机 `StreamParser`，支持 `LineKv`（自动提取 `key=value`/单位）、`DelimitedHex`（帧头/帧尾/可选固定长）、`FixedLength` 与 `RawHex`，以及 `Sum8` / `Xor8` / `CRC16-MODBUS` 校验和。
  - 修复并验证 `DelimitedHex` 前导杂散字节的跨分片一致性：引入 `pending_junk` 缓冲，确保 1 字节超细切片与整包输入产出的异常帧数量、错误标记、字段完全一致（SPEC A4）。
  - 实现 `replay_and_parse`（通过 `LogStore::open_replay` + `StreamParser` 重建历史帧、固件指纹与 `duration_ms`）及 `export_replay`（支持 `.bin` / `.txt` / `.csv` 导出），零新增 crate；新增 6 项单测覆盖 CRC16 校验向量、实时=回放字节一致、杂散字节分片重同步、定长残尾及 SPEC A6 四问诊断与导出。
- **cli（[`crates/embhub-cli/src/main.rs`](crates/embhub-cli/src/main.rs)）**：
  - 新增 `embhub-cli replay --root <dir> --session <id> [--parser ...] [--export-bin|txt|csv ...] [--json]` 与 2 项参数/A6 端到端测试。
- **app（[`crates/embhub-app/src/main.rs`](crates/embhub-app/src/main.rs) + [`crates/embhub-app/ui/index.html`](crates/embhub-app/ui/index.html)）**：
  - 新增 `replay_session`、`parse_hex_stream`、`export_session_replay` 三个 Tauri 命令（与前端保持双向对称）及 `replay_parse_and_export_commands_match_on_live_and_disk_streams` 单测。
  - 前端新增固定定位 `#replayOverlay` 与原生 `<canvas id="waveformCanvas">` 多通道波形绘图（按像素列做 min/max 下采样并标红异常帧竖线、可点击图例开关通道），接入串口接收区「实时解析 / 波形」（250ms 节流刷新，不阻断 `onBatch` 与 `chunks` 累积）以及「日志列表」与「Git 会话列表」两条「回放 / 波形」离线入口，支持关键词过滤、仅看异常帧与 CSV/TXT/BIN 导出。

---

## 2026-12-13 · 第 26 轮：增量 H4（基于系统 OpenSSH 的 SSH / SFTP 远程操作功能区）

### 交付内容

- **core（[`crates/embhub-core/src/ssh.rs`](crates/embhub-core/src/ssh.rs) + [`crates/embhub-core/src/lib.rs`](crates/embhub-core/src/lib.rs)）**：
  - 复用系统 `ssh` / `scp`（实测 `OpenSSH_for_Windows_9.5p1`，OpenSSH 9+ 默认走 SFTP 协议），零新增 crate（`Cargo.lock` 保持未变）。
  - 强制 `-o BatchMode=yes`、超时强杀、排空管道防死锁、输出截断与 UTF-8 边界处理、TOFU（`accept-new`）/ `strict` 主机密钥策略、`deny_unknown_fields` 禁止配置中出现密码字段。
  - 提供 `exec` / `exec_and_log`（命令输出写入 v2 `LogStore` 并绑定固件指纹）、`transfer`（SFTP 上传下载）、`probe_toolchain`、`load_profiles` / `save_profiles`。
  - 新增 8 项单测，覆盖参数注入拒绝、策略参数构造、错误分类、超时强杀、本地文件缺失前拒、本地回显命令写 v2 日志与回放校验、配置持久化。
- **cli（[`crates/embhub-cli/src/main.rs`](crates/embhub-cli/src/main.rs)）**：
  - 新增 `embhub-cli ssh <check|exec|upload|download> ... [--json]` 与 2 项参数/工具链测试。
- **app（[`crates/embhub-app/src/main.rs`](crates/embhub-app/src/main.rs)、[`ui/layout.js`](crates/embhub-app/ui/layout.js)、[`ui/layout.test.js`](crates/embhub-app/ui/layout.test.js)、[`ui/index.html`](crates/embhub-app/ui/index.html)）**：
  - 新增 `ssh_probe_toolchain`、`ssh_list_profiles`、`ssh_save_profiles`、`ssh_exec`、`ssh_sftp_transfer` 五个 Tauri 命令，继续保持前后端命令双向对称。
  - `layout.js` 将 `ssh` 替换为 `SSH_TREE` 三区域（`ssh_conn` / `ssh_exec` / `ssh_sftp`），继续保留 `mountPlaceholder` 以满足既有结构约束；`layout.test.js` 增至 40 项。
  - 前端提供配置管理、OpenSSH 工具链自检、常用嵌入式命令快捷执行、输出写入 v2 日志并跳转 Git 溯源、SFTP 上传下载。
- **验收与文档**：[`scripts/accept.ps1`](scripts/accept.ps1) 新增 S1–S3（共 26 项），同步更新 [`README.md`](README.md) 与 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md)（G1–G20）。

### 实测验证结果

- `cargo fmt --all --check`：exit 0
- `cargo clippy --all-targets -- -D warnings`：exit 0
- `cargo test -p embhub-core`：**106 passed; 0 failed**
- `cargo test -p embhub-cli`：**39 passed; 0 failed**
- `cargo test -p embhub-app`：**34 passed; 0 failed**
- `cargo build -p embhub-app`：exit 0
- `node crates\embhub-app\ui\layout.test.js`：**40 passed; 0 failed**
- `.\scripts\accept.ps1`：**26 passed, 0 failed**
- `git diff --quiet -- Cargo.lock`：exit 0（零新增依赖）

---

## 2026-12-13 · 第 25 轮：恢复工作区权限基线 + 增量 H3（Git 只读溯源功能区）

### 环境阻塞定位与处理

- **现象**：接手工作区后运行 `.\scripts\cargo.cmd`、`rustc.exe` 及 `embhub-cli.exe` 拉起的 `git` 子进程均返回 `-1073741502`（`0xC0000142`），`embhub-cli list` 报 `0xc06d007e`。
- **根因**：遗留工作区被 Codex 沙箱设置了 `Mandatory Label\Low Mandatory Level:(OI)(CI)(NW)` 与 `Everyone:(CI)(DENY)(DC)`，导致中等完整性终端拉起带 `Low` 标签的二进制时初始化失败。
- **处理**：经用户授权在工作区执行 `icacls ... /setintegritylevel "(OI)(CI)Medium" /T /C /Q` 与 `/remove:d Everyone /T /C /Q`，并删除用户允许清理的 3 个遗留锁死二进制（`target\debug\embhub-app.exe.locked-20261015` / `.locked-t14` / `.locked-t29`）。修复后原基线 `accept.ps1` 20 项全 PASS。

### 增量 H3 交付内容

- **core（[`crates/embhub-core/src/git.rs`](crates/embhub-core/src/git.rs) + [`crates/embhub-core/src/lib.rs`](crates/embhub-core/src/lib.rs)）**：
  - 走系统 `git` CLI，零新增 crate；提供 `repo_state`（含 `--porcelain` 前导空格保留与 unborn 分支处理）、`commit_log`、`commit_diff`（元信息 + `--stat` + unified diff）。
  - 子进程引擎统一设置 `GIT_TERMINAL_PROMPT=0`、Windows `CREATE_NO_WINDOW`、超时强杀、排空管道防死锁、输出上限截断（回退到 UTF-8 字符边界）与 `GitError` 分类。
  - 新增 `git_module_is_strictly_read_only` 只读闸门测试及超时、截断、空仓库、坏 revision、防参数注入等 9 项单测。
- **cli（[`crates/embhub-cli/src/main.rs`](crates/embhub-cli/src/main.rs)）**：
  - 新增 `embhub-cli git <state|log|diff> --repo <dir> [--limit N] [--rev <hash>] [--json]`。
  - 新增双提交 + 双会话（`LogStore` v2 + `fingerprint::collect`）只读溯源闭环测试，验证从异常日志反查 commit diff 且不改变仓库状态。
- **app（[`crates/embhub-app/src/main.rs`](crates/embhub-app/src/main.rs)、[`ui/layout.js`](crates/embhub-app/ui/layout.js)、[`ui/layout.test.js`](crates/embhub-app/ui/layout.test.js)、[`ui/index.html`](crates/embhub-app/ui/index.html)）**：
  - 新增 Tauri 命令 `git_repo_state`、`git_commit_log`、`git_commit_diff`，全部只读并维持前后端命令双向对称。
  - `layout.js` 将 `git` 从占位区转为 `GIT_TREE` 三区域（`git_status` / `git_commits` / `git_diff`），继续由唯一求解器托管；`layout.test.js` 增至 38 项。
  - 前端实现仓库状态展示、按 `commit`/`bin_hash`/`dirty`/关键字过滤历史会话、提交历史关联徽章与只读 diff 渲染，并在串口指纹区与日志浮层增加「在 Git 中看 Diff」跳转；`switchFunction` 保持纯渲染切换不中断会话，所有 Git 顶层变量声明在首次 init 前防 TDZ，并用 `findInView` 读取停放在 `holder` 中的 Git DOM 控件，顺带修复 `syncRegionToggles()` 在非串口视图下早退跳过 `syncSidebar()` 的问题。
- **验收与文档**：[`scripts/accept.ps1`](scripts/accept.ps1) 新增 H1–H3 自动项（共 23 项），同步更新 [`README.md`](README.md) 与 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md)（G1–G19）。

### 实测验证结果

- `cargo fmt --all --check`：exit 0
- `cargo clippy --all-targets -- -D warnings`：exit 0
- `cargo test -p embhub-core`：**98 passed; 0 failed**
- `cargo test -p embhub-cli`：**37 passed; 0 failed**
- `cargo test -p embhub-app`：**33 passed; 0 failed**
- `cargo build -p embhub-app`：exit 0
- `node crates\embhub-app\ui\layout.test.js`：**38 passed; 0 failed**
- `.\scripts\accept.ps1`：**23 passed, 0 failed**
- `git diff --quiet -- Cargo.lock`：exit 0（零新增依赖）

---

## 2026-10-16 · 第 24 轮：H2 启动即崩（TDZ）——修根因 + 堵住「启动静默退化」

### 用户实测现象

H2 交付并「验收通过」后，用户重启 app 发现：**侧边栏独占全宽、串口助手完全没渲染、点「串口助手」无反应**。

### 根因（用户给的报错原文，一行定性）

```
Uncaught ReferenceError: Cannot access 'batchesWhileAway' before initialization
    at activateFunction ((索引):567:32)
    at (索引):670:5
```

`activateFunction`（552 行定义）在第 567 行读 `batchesWhileAway`，而该 `let` 当时声明在**文件靠后**（约 1010 行），`activateFunction("serial")` 却在**顶层第 670 行**就被调用 ⇒ **TDZ（暂时性死区）⇒ 顶层脚本自 670 行起整段中断**。后果链：

- 第 564 行（把视图孩子搬进 `#app`）**已执行** ⇒ 侧边栏照样显示；
- **672 行的 `applyLayout()` 被跳过** ⇒ `#app` 停在**静态单格兜底** ⇒ 第一个孩子独占全宽、串口体被挤进隐式第二行裁掉；
- **671 行 `adoptDeclaredContent()` 也没跑** ⇒ 参数区控件从未搬进区域；
- 尾部整段 init 全没跑：`refreshPorts()`、计数刷新、`session-batch` 订阅、**以及 `?selftest=1` 的自检入口**。

**界面呈现得"看起来合理"**，只有 DevTools 能发现——这是最坏的一类失败。

### 修复（只改 app 2 个文件）+ 系统性加固

- **根因**：状态整块上提到首次执行之前（现 `let batchesWhileAway` = **702 行** < 首次 init = **794 行**）；DOM 引用改为**先 `let = null` 占位、挂上视图后再赋值**（赋值不踩 TDZ）。
- **同类审计工具化**：固定 **29 个 init 路径函数**，逐个核对引用的顶层 `let/const` 与首次执行行 ⇒ **修复前 37 处违规/核对 79 引用 → 修复后 0 处/82 引用**；顺带清掉 `hexToBytes`/`fmtWall` 等重复声明。
- **启动不得静默退化**：所有启动步骤走 `bootStep`（22 处），失败在页顶插**红条 `#bootError`**（含错误原文/堆栈），单步失败不带崩后续；新增启动后自检 **`checkTracksWritten()`**——「根节点 ≥2 个可见孩子但 `#app` 仍是单轨 ⇒ 报错」，同一判据进 harness 为 **`boot-degraded`**（且进不跳硬名单）。
- **自检入口不再依赖 init 尾部**：**F9**、`?selftest=1` 改挂 `load` 事件、红条里的「跑布局自检(F9)」按钮。
- **闸门 93 → 106 条 / 659 行**：核心是**「声明行 vs 首次执行行」顺序规则**（Rust 实现，对 29 个函数逐一核对），外加**防失效断言** `checked_decls > 20`（“检查本身失效了？”）。旧代码变红证据可复跑：`python -X utf8 target\tmp\gate-order-t33-evidence.py` → `pre_fix_red=True post_fix_green=True verdict=PASS`（修复前第一条即 `activateFunction() 引用 batchesWhileAway…⇒ TDZ`）。

### captain 的责任（三处，必须记录）

1. **我在上一条消息里逐字引用过第 567 行**，却没看出那是 TDZ —— 是用户拿到的报错定性的。
2. **H2 我判了 pass，而它端到端是坏的。** 我读的代码路径（切换不碰会话、`onBatch` 先入缓冲）确实对，但**顶层 init 会不会抛**我没追问——而那正是唯一能让整段失效的地方。
3. **我的要求本身有缺陷**：我要求了 `?selftest=1` 自检入口，**却没要求它"在布局损坏时仍可达"**，而它的调用点正在被中断的 init 尾部 ⇒ **自检恰在最需要时跑不了**。这也解释了为什么用户那次 harness PASS 是 H2 之前跑的。
4. 另外，captain 的首次结构核实**又一次被注释骗到**（把第 669 行的根因注释当成调用点，误报"声明仍在后"）——**与之前被注释里的 `[hidden]` 骗到同类**。已自纠并记录：**对源码做文本判据前先剥注释**（实现者的 `hidden_display_none_rule` 早已这样做）。

### 教训（长期保留）

- **闸门全是「文本存在性」检查，看不出 TDZ** ⇒ 能全绿却启动即崩。**"存在"不等于"结构正确"**；需要**顺序规则（静态）+ 运行时自检（动态）**两条腿。
- **自检入口不能挂在可能出错的那段初始化之后**——否则它在最需要的时候永远用不了。
- **"看起来合理"的坏状态比崩溃更危险**：启动失败必须**可见上报**（红条 + 错误原文），不能只进 console。

### 待用户

重启 app：① 侧边栏不再独占全宽、四区正常渲染、控制台无 `Cannot access … before initialization`；② 可选：人为改坏一行看红条/F9；③ **t31 遗留的真串口切换（G17）**。

---

## 2026-10-16 · 第 23 轮：H2 功能区侧边栏（切换不中断会话、不丢数据）验收通过 —— 本轮后暂停

用户要求：实现侧边栏，**做完暂停**。`t31` 一次 attempt 完成，`t32` 由 captain 裁决 pass。

### 交付内容（只改 app 4 个文件）

- **侧边栏**：新增区域 `sidebar`（minW 150、`closable:false`、是 `shellTree()` 的第一个孩子 ⇒ **在布局树里、可拉伸、不是浮层**）；`#fnNav` 遍历 `L.FUNCTION_ORDER` 生成「串口助手 / SSH / Git」，当前项 `.active` 高亮，点击走**真实 click**。
- **每个功能一棵树**：`serial = shellTree(TREE)`；`ssh`/`git` = 侧边栏 + 单个占位区域，只写「尚未实现 + 计划范围」，**闸门断言占位体内不得创建任何控件**（禁假控件）。求解器仍唯一一份。
- **切换不丢数据**：三视图 DOM **只搬不销毁**（切走搬回 holder）；`chunks/retained/logLines/sessionSnapshot` 全在 JS 状态；`onBatch` **先无条件入缓冲再判视图**。
- **按功能持久化**：新增 `{current, functions:{serial,ssh,git}}` 工作区层（每功能即原扁平状态 ⇒ 既有路径一行未改）；**旧扁平格式被当作串口助手的布局读回**。
- **harness** 50 → **67 状态**（1 真实布局 + 36 尺寸×可见性 + 6 功能×尺寸 + **24 交互**），新增两条进断跳名单的硬规则 **`buffer-lost`**（切走期间注入 `41 42 43`，切回按**对象身份**核对不丢/不重）与 **`session-dropped`**（running / session_id / RX 不回退）。
- **闸门 70 → 93 条**；t29 遗留的冗余断言块已删。

**顺手修掉两个真隐患**：① 页面多处硬编码 `TREE`，切到 SSH 会解错树并 `findNode(null)` 抛错 → 全改走 `activeTree()`，并加闸门禁止再出现不带 tree 的 `solve({ size:`；② 启动顺序（必须先把串口视图挂上再 adopt 控件，否则停在 SSH 时 `ui.*` 全 null）。

### captain 独立验收

- 复跑：app 31 / core 89 / cli 34 / 求解器 **35 项**（原 28 未删 + 新 7）；clippy、fmt、build、check 全 0。
- **读码核实硬要求**：`switchFunction`（仅 11 行）**全程无 `invoke`/`close_session`/`stop_timed_send`/`clearInterval`**；`onBatch` 第 1096 行先 `chunks.push(chunk)` 再判视图（注释“与视图是否可见无关”），上限仍生效。
- **逐条裁定实现者主动报告的两条既有测试改动**：「矩形数 == 可见区域数」改为 `treeRegions(L.TREE)` 过滤、「只应有四个已知区域」改为 `Object.keys(REGIONS).length`——**均为结构解耦式改写、不算削弱**（H2 后区域表由 4 增为 7，原字面量已不成立；"串口四区齐备"仍由 Rust 闸门钉住）。
- **发现报告与代码不一致**：实现者报告"硬名单 11 条"，**代码实际 13 条**（块2 的 7 条 + 块3 的 6 条）。以代码为准；已记录——若方向相反（报告多于代码），就可能掩盖"闸门悄悄变小"。

### 明确移交（G17）

① 侧边栏与切换的**真实渲染**；② **真实串口数据在切换后一字不少、会话未中断**（harness 的注入只覆盖 JS 缓冲路径，**证明不了真实串口会话存活**）；③ 重开 app 是否回到上次选中的功能。

### captain 本轮自己的失误（记录）

给 `docs/ACCEPTANCE.md` 追加 G 行时，**我把"追加"写成了"替换"，导致 G14 与 G16 先后被覆盖**（同一错误犯了两次）。已把两条补回，并核对第 3 节现为完整的 **G1–G17**。**教训：往表格里加行时，old_string 必须包含"新行将要插入的位置"，而不是被插入行本身。**

---

## 2026-10-16 · 第 22 轮：真实 app 右侧整块被裁（RC1）+ harness 两条盲区（RC2），已修

### 用户实测现象

harness **PASS**（44 状态 0 失败、跳过项只两条且带原因），但**真实 app 里除参数区外全是黑的，且用鼠标拖不动分隔条**。

### 定性（靠用户提供的 DevTools 数据，不是猜）

```
appKids: [{cls:"split split-cols", rect:[300,700], kids:3}]     ← #app 只有 1 个孩子
cols: "300px 720px"                                             ← 但模板有 2 条轨道
regions: params[300,700] tx[712,186] rx[712,337] events[712,162] ← 区域自身 rect 全正常
```

**RC1（产品真缺陷）**：t23 之后 `#app` 只有一个孩子（根 `.split`），但静态 CSS 仍留着 `grid-template-columns: 300px 1fr` 两列兜底，而 `applyLayout()` **从不写 `#app` 自身的模板** ⇒ 唯一的根分割落入第 1 条轨道（300px），其内部 1020px 宽内容被 `overflow: hidden` **整块裁掉**；第 2 条轨道 720px 是空的（全黑）。**"鼠标拖不动分隔条"是同一根因的后果**——分隔条就在被裁掉的区域里，鼠标够不着，不是原理上做不到。

**captain 的责任**：这个缺陷**从 t23 起就存在**，而 H1a/H1b 两轮我都判了 pass。两级验证都没抓到：**求解器数学**（192 状态 + 4180 断言，全绿）只覆盖数学；**harness** 本身有两条盲区。

**RC2①**：命中检查第 1395 行是 `hit === el || el.contains(hit) || hit.contains(el)`——**`hit.contains(el)` 把"命中的是控件的祖先"也算通过**；而控件被祖先裁剪时 `elementFromPoint` 返回的正是那个祖先 ⇒ **"被裁掉"读成了"没被遮挡"**，44 个状态全部放行。
**RC2②**：harness 每个状态都先覆写 `#app` 宽高，**从来没测过真实布局**。

### 修复（只改 app 2 个文件）

- **RC1**：选**方案②——让 `#app` 自己就是根节点**（`buildLayoutDom(TREE, appEl, true)`，根不再套一层 `.split`）。理由：方案①仍依赖"静态模板恰好匹配唯一孩子"的约定，结构再变就会重演。现在 `applyLayout()` 写 `root` 的轨道**就是**写 `#app` 的模板，结构上没有第二层可走偏。静态兜底降为单格 `100%`，并**被闸门明文禁止**再出现 `300px 1fr`。
- **RC2①**：两处命中检查都改为**只接受「自身或其子孙」**，命中祖先即报错，并用 `describeHit()` 点名命中元素。
- **RC2②**：harness 新增**状态 0 = 真实布局**（不覆写尺寸先测一次）。
- **新规则**（拆分为两条，captain 裁定同意）：
  - `region-clipped`（**硬规则**，与视口无关 ⇒ 永不跳过）：区域必须完整落在**每个祖先容器**内——**这是 RC1 的机器判据**（区域自身 rect 正常但被祖先裁剪，是 `overlap`/`box-grown` 看不见的）；
  - `region-covered`（视口相关，可跳过但必须带原因）：区域∩真实视口的**交集中心**做命中检查，命中祖先即报错。
  - 拆分理由：`elementFromPoint` 在"区域整块在视口外"时**无点可采**，硬入断跳名单只能在假失败（F2 禁）与静默略过（F2 禁）之间二选一。
- **反作弊扩容到 11 条**（7 条核心 + `region-clipped` + 三条交互规则），每条**成对**断言「必须存在」+「不许出现在 `skipped.push` 里」——**t27 发现的缺口（三条交互规则只被要求"存在"）已堵**。

### captain 独立验收

- 复跑：app 31 / core 89 / cli 34 / 求解器 28 项；clippy、fmt、build、check 全 0。
- **源码级核实 RC1**：`buildLayoutDom` 里 `isRoot ? host : createElement("div")` ⇒ 根节点 box 即 `appEl`；旧两列模板仅存注释且被闸门禁止。
- 读码确认命中检查、`region-clipped`（祖先几何包含）、`region-covered`（交集中心 + 空交集带原因跳过且声明 region-clipped 仍执行）。
- 逐块抓取闸门 for-rule 名单，确认 **11 条成对断言**。
- 变红证据复跑：**修复前 RED 23/34 → 修复后 GREEN 34/34**。

### 教训（长期保留）

1. **"PASS" 不等于"没问题"**：harness 的 PASS 曾让我以为布局已被机器守住，而它在真实 app 里是坏的。**验证工具的盲区就是结论的盲区**——本轮之后才补上"能看见祖先裁剪"的检查。
2. **用户看一眼 > 我的两级自动验证**：这次是用户在界面上发现异常、并用我给他的 console 一行命令给出决定性数据，才定位到根因。**移交给人眼的那部分必须真的交出去，不能因为自动检查全绿就默认它没问题。**
3. **拿"祖先命中"当通过是通用的盲区模式**：任何"命中自己"的检查都要问一句——**命中的是祖先时算不算通过？** 算了就看不见裁剪与遮挡。

### 待用户

**重启 app**（正在运行的实例 PID 16584 是修复前代码）后确认右侧恢复、分隔条可拖；并重跑 harness（首个状态即真实布局）。

---

## 2026-10-16 · 第 21 轮：G15 harness 抓到真 bug（隐藏区域占轨道位）+ harness 自身视口缺陷，均已修

### 用户跑 G15 → FAIL（44 状态里 39 失败）

captain **没有照着失败清单改**，而是先把失败**分成两类**——这一步是整轮的关键：

**(F1) 产品真缺陷**：`.region { display: flex }` 与浏览器 UA 的 `[hidden] { display: none }` **特异性相同（均 0,1,0）而作者样式优先** ⇒ `el.hidden = true` 只隐藏了语义、**布局上仍是 grid item**；而求解器已按可见性删掉了该孩子的轨道 ⇒ **轨道与 DOM 孩子错位一位**，末尾孩子掉进隐式 `auto` 轨道、塌成数像素。

这正是用户 JSON 里那组诡异数字的来源：`rx 低于最小值：1292x8`、`events client 高 0`、`box-grown（scroll 34 > client 6）`、`paint-out` —— 且**只在隐藏了兄弟的组合里出现，全可见时一条都不报**。

**(F2) harness 方法缺陷**：它拿**真实文档/视口**度量 `h-scroll` 与控件命中。用户窗口约 1025 宽，模拟尺寸 ≥1024 的用例**必然假失败**（`clientWidth` 恒为 1025、`scrollWidth = 模拟宽 + 10`；≤800 的用例一条都不报，高度吻合）。

### **captain 的验证盲区（必须记录）**

captain 在此之前跑的 **192 状态求解器扫描 + 4180 条交互断言全部通过，却没抓到 F1** —— 因为它们只驱动**求解器数学**，而 F1 出在**"求解结果 → DOM 应用"**环节。**纯数学验证必要但不充分；浏览器内的几何 harness 不可替代。** 这是本轮最重要的一条教训。

### 修复（只改 app 2 个文件）

- F1：`.region[hidden], .split[hidden], .splitter[hidden] { display: none; }`（**(0,2,0) > (0,1,0)**），修复处带 15 行根因注释。
- F2：`measureState()` 重构——**能自己量的量自己**（新增 `h-scroll`：`#app` 自身横向溢出，**永远检查**）；仅两条允许跳过且必带原因（`page-h-scroll`：模拟宽+20 超过真实视口宽时跳过，理由写明"整页必然滚动，本视口下无法判定"，**放得进真实视口时仍报真失败**；`control-covered`：控件 rect 在真实视口外时跳过该控件）。报告新增 `viewport` 与 `skippedChecks[{rule,count,sampleReason}]`。
- harness 新增精确判据 **`track-item-mismatch`**：容器的「轨道数 == 可见 grid item 数（`getComputedStyle(c).display !== "none"` 实测）」——这正是本次错位缺陷的机器判据。

### 闸门 45 → 55 条断言（captain 复核要点）

- **真算特异性**：`css_specificity()` + `hidden_display_none_rule()`，要求存在一条盖得住 `.region` 的 `[hidden]`+`display:none` 规则；且**先剥离 CSS 注释**再找（captain 自己的朴素正则曾被注释里的 `[hidden]` 骗到，实现者没有）。
- **双向反作弊**：把每段 `skipped.push(` 抓出来，7 条核心规则（overlap / below-min / box-grown / not-clipped / paint-out / track-item-mismatch / h-scroll）**既不许消失、也不许出现在跳过块里**。
- **可复跑的变红证据**：`python target\tmp\gate-red-check-t27.py` → `pre_fix_gate_red=True post_fix_gate_green=True pre_fix_mismatch_fires=True post_fix_mismatch_passes=True verdict=PASS`；错位判据 **7vs8（旧，报错）→ 7vs7（新，通过）**。

### captain 独立验收

- 复跑：app 31 / core 89 / cli 34；求解器 28 项；clippy、fmt、build、check 全 0。
- **用自己的解析独立核算特异性**：(0,2,0) > (0,1,0)，修复在层叠上真的生效。
- **找到一处残余窄缺口**：`pair-isolation`/`guard-failed`/`reopen-failed` 三条交互规则只被要求"存在"、**未被禁止跳过** ⇒ 把失败改标为"跳过"可蒙过闸门。已决定并入 H2 契约关掉。
- **澄清一处非缺口**：`h-scroll`（永远检查）与 `page-h-scroll`（可跳过）是两个名字，`contains("\"h-scroll\"")` 不会误匹配 `"page-h-scroll"`（前导引号挡住子串）。

### 待用户

在真实浏览器重跑 `?selftest=1`（或 app 内「跑布局自检」）：确认 ① 区域不再塌缩（`track-item-mismatch`/`below-min` 转绿）；② 跳过清单只跳那两条、且报告里能看到真实视口尺寸。

---

## 2026-10-16 · 第 20 轮：H1b 区域交互验收通过（开关/重开/拖拽/双击/持久化）

`t24` 一次 attempt 完成，`t26` 由 captain 裁决 **pass**。**一键验收脚本首次端到端 20 项全绿**。

### 交付内容（只改 app 4 个文件）

- **每区开关键 + 全局重开入口**：关闭按钮由 `def.closable` 驱动；参数区「区域」块列出四区（常驻区禁用并说明原因）⇒ **关掉的一定回得来**。**最后一个可见区域关不掉**：关闭前过纯函数 `canHide()`，拒绝时把原因写进事件区（不静默失败）。
- **分隔条拖拽**：分隔条是**占真实 Grid 轨道的元素**（`rebuildSplitters` 按可见孩子数生成 n-1 条，轨道交错为「孩子,间隙,孩子…」且 `gap:0`）⇒ **仍零绝对定位**。数学全在纯函数 `resizePair()`：等量反向、双侧最小值 clamp、到极限停住并回报 `clamped`；页面只把真实 pointer/mouse 位移交给它。
- **双击分隔条** → 清该容器的钉住尺寸；另有「恢复默认布局」按钮。
- **每次交互后持久化** `{visible, ratios, sizes}`，坏数据全部回退。
- **harness 升级为真事件驱动**：36 布局状态 + **14 个交互动作**（拖到正负极限、逐区关闭再重开、尝试关常驻区、双击复位），全部走真实事件处理函数，复用 t23 的 5 条不变量并新增 `pair-isolation` / `reopen-failed` / `guard-failed`。
- **闸门 28 → 45 条断言**（t23 的 28 条全部保留）。

### captain 独立验收

- **一键验收脚本端到端**：**20 passed / 0 failed**（含新增 B7 求解器测试）。
- 求解器 `node ui/layout.test.js`：**28 项通过**（t23 的 18 项 + 新增 10 项）。
- **自写交互数学扫描**（`target\tmp\captain-interaction-sweep.js`）：7 尺寸 × **全 16 种可见性组合** × 每个可见分隔条 = **224 对** ×（±极限 + 小位移）+ **40 步随机连续拖拽链** + **64 次关闭守卫** ⇒ **4180 条断言 / 0 失败**。
- 读原文复核闸门扩张：新增 17 条覆盖**真实行为**（区域表驱动、`canHide` 守卫与原因展示、n-1 分隔条与 dataset 身份、必须调 `L.resizePair(`、真实事件监听、结束即持久化、双击复位、harness 交互计划与 `pair-isolation`），不是凑数。

### 值得记下的设计优点

1. **几何与事件分离**：拖拽数学在纯函数里 ⇒ 「交互对不对」中属于逻辑的部分**变成可机验的**（captain 正是靠这点独立复验了 4180 条断言）。
2. **关闭守卫也放纯函数**（`canHide`），而不是埋进 DOM 事件处理，使"最后一个区域不许关"可被精确覆盖。
3. `pair-isolation` 含「**其它容器轨道一字不变**」，比只查本对更强，能抓跨容器串扰。

### 流程

- 抢单又发生一次（成员空闲 → 评审任务被抢），captain 照例收回。**规律不变：不预先占住成员必被抢。**
- **上一轮的"瞬时假 FAIL"已复核澄清**：本轮工作区静默时 B6 稳定 31 passed / 0 failed，证实上轮那次 `30 passed / 1 failed` 是**共享工作区并发读写**造成，不是回归。「最终验收必须在工作区静默时跑」这条规矩已写入验收文档警示。

### 明确移交

**像素级与真实交互结论无人验证过**（沙箱内 WebView2 与 headless Edge 均被拦），转为 **G15**（harness，50 个状态）与 **G16**（手动拖拽到极限 / 关区再重开 / 双击复位 / 刷新后布局保持）。

### 下一步

**H2：功能区侧边栏**（串口/SSH/Git 三入口跳转；SSH/Git 视图留空占位）。**关键约束**：切换功能区**不得中断串口会话、不得丢失已接收的显示内容**——显示缓冲要归 JS 状态而不是 DOM（这条是 captain 在评审用户方向时补的）。

---

## 2026-10-16 · 第 19 轮：H1a 布局内核验收通过（根治"界面混在一起"）

### 用户给的方向 + captain 的三处修正

用户要求**从根本上解决 GUI 显示混乱**，并给了 6 点方向。captain 逐条评审后修正三处：

1. **用户的第 2 点（"渲染整个界面，由窗口决定显示什么"）是 bug 成因之一**——必须补上「**区域盒子尺寸永不随内容变化**、内容放不下由区域自己裁剪」，否则必然重叠。
2. **第 6 点漏了"关闭该行/列最后一个区域"的情形**——补：父节点只剩一个孩子则**塌缩**，空间由兄弟吸收。
3. **第 7 点要补**：拉伸必须**同时 respect 两侧最小值**、到极限停住；且**窗口小于最小值总和时区域不再缩、由整页滚动兜底**（用户确认了这一点）。

另加两条用户没提但必需的：**区域关掉后必须有全局入口重开**（按钮长在区域身上，关了就没），以及**布局求解器必须是纯函数 + 零依赖 Node 测试**（让 captain 能独立验一半）。

### t23（H1a）的交付与波折

**第一次 attempt 因基础设施传输故障（TRANSPORT）中断**，非质量问题。captain 先评估现场：**工作区全程未损坏**（app 31 passed、build exit 0），且产出已接近完成 ⇒ **决定重试收尾而非推倒重来**。

**失败的真实原因值得记录**：成员在完成合同工作后**自行越过契约边界**——给 `window`/`location` 打桩、想在 Node 里跑 DOM 做"depth-aware hit test"，最终卡在补桩上耗尽回合。契约本已划界（**Node 只覆盖纯求解器；DOM 几何验证归浏览器内 harness**）。captain 在重试指令中明确该边界并说明「打桩测 DOM 只能测到桩自己」，成员随即停止该路线，`target\tmp` 下 `h1a-script*`/`patch-smoke`/`dom-smoke-t23*` 已清理。

### 交付内容（只改 app 4 个文件）

- `ui/layout.js` —— **纯函数求解器**：唯一区域表（params/tx/rx/events，各含 minW/minH/weight/closable/defaultVisible）+ 分割树 + `solve()`（每层先扣最小值、剩余按权重分；永不低于最小值；只剩一个孩子则塌缩）+ `normalizeState/serializeState`。返回 `{rects, tracks, collapsed, minSize, overflow}`。**不碰 DOM**，Node 与浏览器共用一份。
- `ui/layout.test.js` —— 零依赖 Node 测试 18 项。
- `ui/index.html` —— 布局根改 `#app`（Grid，轨道由求解结果写 px）；区域容器由注册表创建、内容经 `regions.get(id)` 写；`.region` 强制 `overflow: hidden` + `min-*: 0`；localStorage 持久化；**页内 harness**（`?selftest=1`，9 尺寸 × 4 可见性组合 = 36 状态 × 5 条不变量，PASS/FAIL + 可复制 JSON，先存后还只测量）。
- `src/main.rs` —— t17 的布局闸门**同名重写**。

### captain 独立验收

- 复跑：app 31 / core 89 / cli 34；clippy、fmt、check --workspace、build 全 0；**用捆绑 Node 亲自跑 `layout.test.js` → 18 项通过 / 0 失败**。
- **自写 192 状态独立扫描**（`target\tmp\captain-sweep.js`）：12 尺寸 × **全 16 种可见性组合**，断言两两不相交 / 不低于最小值 / 不越界 ⇒ **0 失败**。这把 harness 要检查的**数学部分**提前验证了。
- **重点复核"闸门有没有被削弱"**（改测试最危险处）：读原文对比后判定 **更强**——旧版是"选择器里有没有某串声明"的文本匹配（换写法即绕过），新版 28 条断言钉**结构根因**（四区 `minW/minH` 数值必须 > 0、禁止绝对定位、禁止复制求解器或区域表、harness 五条不变量与"先存还"必须在、区域表 ↔ DOM 内容源 1:1）。

### 本轮 captain 自己的两个失误（都记下来）

1. **我违反了自己定的规则**：`scripts/accept.ps1` 必须**纯 ASCII**（PS 5.1 会把无 BOM 的 `.ps1` 按 ANSI 解码），而我在新增 B7 时写了 `'通过 \d+ 项'`。那 9 个字节被按 ANSI 解出乱码后**破坏了字符串终止**，导致**整个文件**（185–192 行）连环解析错。**失败模式是"一处违规污染全文件"**，不是局部报错。已改为用 `[char]` 码构造该词，并核回"非 ASCII 字节数 = 0 / 解析错误数 = 0"。
2. **我在成员施工中途跑了验收套件，得到瞬时假 FAIL**（B6 同一秒报 30 passed / 1 failed，几秒后重跑 31 passed）——当时成员正在写 `layout.js`/`layout.test.js`。**工作区是共享的，最终验收必须在静默时跑**；我已把这条写进 `docs/ACCEPTANCE.md` 的警示，并采取"出现 FAIL 先重跑确认"的做法。

### 明确移交

**像素级结论（真实排版、真实遮挡）无人验证过**，转为用户验收项 **G15**，给出确切 harness 命令（file:// + `%20`，或 app 内「跑布局自检」按钮）。沙箱内无法验证的原因已有原文证据（Chromium mojo 需命名管道被拒）。

### 验收工具

`scripts/accept.ps1` 新增 **B7**（`node ui/layout.test.js`，找不到 node 时回退 DSH 捆绑运行时），并把 B1/B2 的期望数更新为 89/34。沙箱内实跑（成员施工间隙）：19 passed / 1 failed（那 1 个即上述瞬时假 FAIL）。

---

## 2026-10-16 · 第 18 轮：增量 G2（GUI 指纹采集 + 日志列表）验收通过

`t20` 一次 attempt 完成，captain 建 `t22` 评审并裁决 **pass**（范围限定为适配层 + 数据链 + 闸门；界面交互移交用户）。

### 交付（只改 `crates/embhub-app` 2 个文件）

- `open_session` 配置对象新增 `repoPath`/`binPath`；填了就调 core `fingerprint::collect` 采集并走既有 v2 头写入。**打开后回读磁盘会话头再交给界面**（不是显示"打算写入的值"）；回读失败退回写入值并附 `fingerprint_note` 显式告警。
- 界面：参数区 `#fpHint` 逐字提示「本会话日志将不包含固件指纹」；`#fpStatus` 显示 40 位 commit/dirty/bin_hash（缺失字段打印 core 的 `Field::Missing` 原文）；**浮层**日志列表（`position: fixed`，不参与 flex 分配 → 不会重现 t17 的挤压），每项可复制 commit / 日志路径。
- 新增只读命令 `list_sessions(root)`（默认数据目录/sessions）。

### 实测

core **89** / cli **34** / app **31**（t17 的 17 条逐名全在，新增 14 条）；clippy / fmt / `check --workspace --all-targets` 全 exit 0；Cargo.lock 未变；core/cli 一行未改（mtime 15:24 vs app 15:34）。

### 本轮最有价值的演进：captain 的手工校验被升级为永久闸门

captain 前几轮用**手写正则**做的「命令集前后端对称」「元素 id 全部有定义」检查，本任务被做成了随 `cargo test` 永跑的 Rust 测试：

- `ui_command_set_is_symmetric_with_the_backend` / `ui_referenced_element_ids_are_all_defined`
- **`app_never_mutates_the_repository`** —— 把 main.rs 按 `#[cfg(test)]` 切出生产段，**先自检切片含 `fn main`/`fn open_session` 且不含 `#[test]`**（防空切片空过），再断言不含 `checkout`/`switch`/`reset`/`--hard`/`stash` 等。**用户「不碰我仓库」的要求由此永久机器化。**
- `fingerprint_json_keys_stay_exactly_as_the_on_disk_header` —— 钉死 JSON 键名不得改磁盘格式（captain 的裁定落地）。
- `source_config_separates_baud_from_frame` —— 缺分隔符缺陷的防复发，且用**非默认参数** `8E1 RTS/CTS` 做**精确等式**断言。
- `ui_states_that_a_session_without_repo_has_no_fingerprint` —— 强制诚实要求机器化。

**captain 读了两条最关键闸门的源码原文**（`app_never_mutates_the_repository`、`gui_path_end_to_end_fingerprint_reaches_the_session_list`），确认真断言、非空过、非子串穷举。

### captain 的裁定落地情况

- 「不造第二套 JSON 形状」→ 已闸门化；
- 「`skipped` 条目要可见」→ 已从"跳过 N 个"改为逐条 `name：reason`；
- 来源配置分隔符缺陷（t19 发现、captain 解磁盘头确证）→ 已修 + 防复发断言。

### 明确移交

「参数区提示无指纹」「打开后显示 40 位 commit/dirty/bin_hash」「日志列表可列历史会话并复制 commit」**无人点过**（沙箱内 WebView2 建窗被拦），转为用户验收项 **G12–G14**。

**另给出一条可脱离肉眼验证的手段**：用新构建开一个带 repo 的会话后跑 `sessions --root <数据目录>\sessions`，新会话行应显示**带空格的** `serial:COMxx@115200 8N1 无流控` 且指纹不再是「未采集」——**把界面上的两处关键改动变成可机读的证据**。

### 流程

抢单又发生一次（t20 完成后 coder-ds 空闲 → t22 被抢）。**规律已确认**：不预先占住成员，共享池任务必被抢。下一轮起改为「先建下一个实现任务，再建评审任务」。

---

## 2026-10-16 · 第 17 轮：增量 G1（会话列举 + `sessions` 子命令）验收通过

用户选定下一功能：**先做固件指纹 + 日志列表**（暂不做 Git 状态条），并明确**不做 checkout**（只显示/复制 commit，不碰用户仓库）。据此拆成 `t19`（core+CLI）与 `t20`（GUI，依赖 t19）。

`t19` 交付 core `list_sessions(root) -> SessionList` + CLI `sessions --root <dir> [--json]`，captain 建 `t21` 评审并裁决 **pass**。

### 交付与实测

- core **89 passed**（76→89，+13）、cli **34 passed**（27→34，+7）；clippy / fmt 干净；零新增 crate（JSON 用 cli 早已依赖的 serde_json）。
- **设计要点**：`list_sessions` 是**总函数（返回类型里没有 `Err`）**——根目录问题进 `rootProblem`、单会话问题进各自 `problem`、非目录条目进 `skipped`（带原因）。列举不会因数据损坏整体失败，**错误原因随数据返回而非被吞**。payload 字节数按记录头 seek 扫描（不读 payload、不校验 CRC），列目录不怕大日志，且**坏会话仍能报出字节数**。CLI 除参数错外退码恒为 0；UTC 换算自实现（civil_from_days），零依赖。

### captain 独立验收（四项，均未采信自述）

1. **真实数据端到端**：在用户 GUI 产生的会话目录上实跑，四个会话的 payload 1239/985/2392/1218 字节、记录 78/73/155/75 条，与 captain 先前**纯 PowerShell 独立解析器**手算的 1239/78 **完全一致**。
2. **自造对抗目录**（1 好 + 5 坏 + 1 游离文件）：**核心不变量「一个坏会话绝不丢好会话」成立**——好会话完好列出；坏会话各自给出具体原因（`magic 不匹配` / `缺少 header.bin` / `header.bin 太短: 10 < 24` / v1 废弃**带升级指引** / 非会话目录）；游离文件进 `skipped`；**exit 0、无 panic**。
3. **独立核对自实现 UTC 换算**：用 `FromUnixTimeMilliseconds` 复算，与 CLI 输出**逐字符相同**。自实现日历换算最易错，交叉核对必要。
4. **JSON 用 PowerShell 独立解析**（未采信实现者的 Python 断言）：键位与描述一致；根目录不存在 → exit 0 + `rootProblem`；缺 `--root` → exit 1。

### 成员顺手发现并上报的 app 缺陷（captain 已确证）

`crates/embhub-app/src/main.rs:545` 的 `format!("serial:{port}@{}{}", baud, frame.summary())` **缺分隔符** → t14 之后的会话落盘为 `serial:COM14@1152008N1 无流控`。captain **直接解磁盘头原始字节**证实：t10 期的 `s1792129848436-0000` 是干净的 `serial:COM13@115200`，之后三个会话都粘连。

**成员没有越界改 app，而是如实上报**——处理正确。已通过 `agent_teams_amend_task` 把一行修复并入 `t20` 契约（在其 inScope 内），并要求加一条「来源配置含分隔符」的防复发断言。

> 这条缺陷本身很小，但**它证明了 `sessions` 这个能力的价值**：一个从 GUI 产生的、肉眼在界面上看不出问题的日志头，被列举功能如实暴露了出来。

### captain 对成员提问的裁定：不造第二套 JSON 形状

`fingerprint` 子对象沿用磁盘键 `collected`/`not_collected` 是对的——那是**同一个 Rust 类型**，同时用于写 v2 磁盘头；加 `serde(rename)` 会改变落盘键名、破坏既有日志格式契约。前端按实际键名消费即可。

### 用户现在就能自己验（不需要板子）

```powershell
.\scripts\cargo.cmd run --quiet -p embhub-cli -- sessions --root target\debug\embhub-data\sessions
```

---

## 2026-10-16 · 第 16 轮：GUI 挤压缺陷根因修复（t17）验收通过

用户实测报的布局缺陷（接收区内容增长把发送区/事件区挤出可视区、点不到）已由 `t17` 修复并验收（`t18` 由 captain 裁决 pass）。实测：core 76 / cli 27 / **app 17**；clippy / fmt / build 全 0。

### 根因（成员分析，captain 核实后接受——并纠正了 captain 的初判）

旧 CSS 是**两个独立缺陷叠加**：

1. **重叠**：`fieldset { min-height: 0 }` 是**通吃**规则，把内容固定的发送区/事件区也变成可压缩项（body 纵向 flex 默认 `flex-shrink: 1`）→ 被压矮；又因 `overflow` 默认 `visible`，被压矮面板里的行**直接画到下一个兄弟上**。
2. **把下方顶出去**：`#rx { min-height: 110px }` 这条**硬下限**被捐给接收区的自动最小高度（≈160px）→ 接收区"再挤也不能小于 ~160px"，只能从别人身上抽高度。

**captain 的初判（"滚动容器缺 min-height: 0"）方向对但指错了元素**：关键作用点在**非滚动的 `.pane`**（滚动容器的自动最小尺寸本来就是 0）。真正的错是「`min-height: 0` 发给了不该收的固定区」+「滚动内容又吃了一条 px 下限」。

### 修复（只改约束表达，零写死高度）

`fieldset.fixed { flex: 0 0 auto }`（固定区永不收缩）· `fieldset.pane { flex: 1 1 auto; min-height: 0 }`（接收区是唯一伸缩区）· `#rx { flex: 1 1 auto; min-height: 0; min-width: 0; overflow: auto }`（删掉像素下限）+ `overflow-wrap: anywhere` · `html, body { height: 100% }` 与 body `overflow: auto` 仅作极端小窗口兜底。

**根因注释写在 `<style>` 顶部**（约 40 行），并在 `#rx` 处留下显式禁令「**不许写 min-height: <数字>px —— 那会把下方区域顶出窗口**」。captain 用正则扫全文 `min-height:\s*\d+px` **只命中注释内一处**，无任何真实像素下限。

### 持久闸门

新增 Rust 测试 `layout_invariants_prevent_the_receive_pane_from_squeezing_others`（随 `cargo test` 永远跑），钉住「谁固定/谁伸缩/谁滚动/不许像素凑高/长行可断」。成员另用对照脚本证明闸门**对修复前的 CSS 变红（9 处不满足）**。

> ⚠️ **captain 无法独立复现该 RED**：修复前的 CSS **不在版本控制里**（仓库只有一次 `init` 提交，此后全部工作未提交），取不到旧文件。这是流程缺口，已向维护者建议落实提交。

### captain 的两次自我纠错（都记下来）

1. **误判一（方法问题）**：captain 比较自检页与交付文件 CSS 得 4731 vs 4630，一度质疑"逐字一致"的说法。**逐字符定位后发现差值恰好是 101 个 CR**（自检页 CRLF、交付文件 LF）；统一换行后 **4630 == 4630 且 `-ceq` 为真** ⇒ **成员声明准确，是 captain 的比较方法错了**。
2. **新证据（成员未取得）**：成员报 headless Edge"零输出"。captain 改为**让 cmd 做文件重定向以绕开 PowerShell 管道**，拿到 2104 字节诊断 —— 真因是 **Chromium mojo `platform_channel` 需要命名管道而被沙箱拒绝（`拒绝访问 (0x5)`）**，crashpad `OpenProcess` 同被拒。这独立证实了"沙箱内无法做像素级量测"，并给出了比"零输出"明确得多的根因。

### 明确移交

「内容增长后下方仍可见可点」「800×600 仍成立」「长行不撑宽」三条的**像素级结论无人验过**，转为用户验收项 **G11**。结构层面（CSS 不变量 + Rust 闸门）已验。另交付自检页 `target\tmp\gui-layout-selfcheck.html`（CSS 与界面逐字一致）供真实浏览器一键量测。

---

## 2026-10-16 · 第 15 轮：G8–G10 用户实测通过；发现 GUI 布局缺陷（已派修）

### 用户侧验收：G8–G10 通过

维护者在普通 shell 里跑新构建，三件事都验到了：

- **G9 时间戳**：接收区出现 `[14:32:03.523] PONG fw=2.0.0 t=12711ms` 这类**墙上时钟**时间戳，与挂钟对得上（说明用的确实是精确换算，不是"首批到达时间"近似）。
- **G10 定时发送**：事件区可见「定时发送已启动：每 1000 ms 发一帧 4 字节（HEX AA5501FF）」「定时发送已停止：共发出 12 帧 / 5 帧」，启动-停止的计数自洽。
- **G8 参数**：控件与状态行显示正常（截图里是默认 `8N1 无流控`）；维护者确认通过。
  > **口径说明**：截图里状态行显示的是**默认 8N1**，所以「非默认参数真机生效」这条证据不在图里。不追问，仅标注。

**顺带核实的一件事**：p1 里 `TX 字节 124` 与 `TX 次数 18` 一开始看着对不平（若都是 4 字节帧应有 31 次写）。captain 去读 `Session::send`（session.rs:224-243）——它是**唯一**更新 tx 计数的地方，每次成功发送同时 `bytes += len` 与 `writes += 1`。据此反推：当前会话 = **5 次定时 PING（4B×5=20）+ 13 次手动 BURST 帧（8B×13=104）= 124 字节 / 18 次写**，**完全自洽**。原来看似矛盾是 captain 把事件区里属于**上一个会话**的「12 帧」条目误算进了当前会话。**计数无 bug，是 captain 算错——记下来以免下次又疑神疑鬼。**

### 新发现：GUI 布局缺陷（用户实测，已派修 t17）

用户截图显示：**接收区内容不断增长时会向下挤压发送区与「事件与错误」区**，最终下方区域被挤出可视区／无法点击（截图里「事件与错误」标题与「定时发送间隔」行重叠、下半截被窗口切掉）。

captain 初判根因：**flexbox 中滚动子项缺少 `min-height: 0`** —— 缺该约束时 flex item 的自动最小尺寸等于内容的 min-content 高度，`overflow: auto` 因此永不生效，容器只会随内容长高并把兄弟节点挤出视口。

据此派 `t17`（implementation，`coder-ds`），明确要求：
- **根因修复而非症状补丁**：必须说明"为什么"会挤压，并在**修复处写根因注释**；**禁止把某个高度写成固定数字**（那只在某一种窗口尺寸下凑对）。
- 布局不随内容增长而变；发送区与事件区**始终可见可点**；**800×600 小窗口也成立**；超长行只在接收区内横向滚动、不撑宽页面。
- 不破坏既有：app 16 条测试不得删除；core 76 / cli 27 一字不改。

> 说明：这个缺陷是**用户在交互验收中发现的**，不是评审产出的 finding。因此按 `implementation` 建任务，而不是 `repair`（后者要求挂 `sourceTaskId` + `sourceFindingIds`，硬套等于伪造来源）。

---

## 2026-10-16 · 第 14 轮：增量 F2（GUI 参数控件 + 时间戳开关 + 定时发送）验收通过

`t14` 一次 attempt 完成，**严格按 captain 的修订版契约执行**（用 `SerialFrame` 而非 `SerialConfig`、停止位只给 1/2、零自定义 parity 规则、时间戳走 `wall_time_ms_for`）。`t16`（review）由 captain 承担，裁决 **pass**（范围限定为适配层 + 静态接线）。

### 交付内容（只改 `crates/embhub-app` 2 个文件）

- `open_session` 改收配置对象 `{port,baud,dataBits,parity,stopBits,flowControl}` → `parse_frame_from_config()` → `SerialFrame::validate()` → `SerialSource::open_with_frame`。
- 四个参数选择器（**运行时统一禁用** + 状态行显示实际生效帧格式）；接收区 `[HH:MM:SS.mmm]` 时间戳开关（切换无损重渲染）；定时发送（间隔 + 起停 + 状态）。
- 事件载荷升为 `{seq, t_mono, wall_ms, hex}`，`wall_ms` 在 **Rust 侧**用 core 的精确换算得到。

### captain 独立验收

- 复跑：app **16 passed**（t10 的 8 条逐名全在 + 新增 8 条）、core 76、cli 27、clippy/fmt/check 全 0、loopback 0。
- **captain 自写正则做静态接线校验**：命令集从 5 升到 **7**（新增 `start_timed_send`/`stop_timed_send`），前后端**双向差集为空**；事件名与载荷键一致；元素 id 引用 27/定义 31/**缺失 0**。
- **停止位下拉逐行核对**：只有 `value="1"` 与 `value="2"`；全文仅两处 "1.5"——一处 CSS `line-height`，一处是**注释解释为何不提供**。把理由写在最可能被后人加回去的位置，是好习惯。
- **代码级复核定时发送**：`start_timed_send` 复用与手动发送**同一个 `build_frame`**（一致性是结构性的）；间隔 0 被拒；已在跑时先停旧定时器再起新线程；`close_session` 第一步停定时器并 join，线程另有「session 不在跑即自动退出」第二道闸。四条行为单测覆盖「停后不再发」「关会话自动停」「帧与手动一致」「间隔 0 被拒」。
- 范围：core/cli 的 mtime 停在 t13 窗口（14:14–14:15），app 为 14:21–14:22；Cargo.lock 未变。

### captain 认领/观察到的两点（不影响验收）

1. **措辞不严谨**：`stop_timed_send` 注释写「幂等：没在跑时返回明确错误」——会报错就不是幂等。**意图是对的**（不静默假装成功），但用词应改为「显式失败」或做成真正幂等。
2. **遗留物累积**：`target\debug` 下已有两个改名占用的产物（`.locked-20261015` 12.13 MB + `.locked-t14` 12.42 MB，共约 24.5 MB）。已 gitignore，但建议后续清掉，或仅在确需交付 exe 时才重命名（平时用 `cargo check` 佐证编译即可）。

### 明确移交、不予声称

**「点参数控件、看时间戳、开定时发送」三件事没有任何人点过**（沙箱内 WebView2 建窗被拦）。已转为用户验收项 **G8–G10**，写进 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) 第 3 节（含"若时间戳明显偏移就是真 bug"这类可证伪判据）。

**延续 t13 的未验证项**：四项串口参数**是否真的改变硬件通信行为**仍未真机验证（无第二串口对端、不向未知设备写入）——只能由 G8 用板子验。

### 验收工具同步

- `scripts/accept.ps1`：B1 期望值更新为 76、B6 为 16，人工项提示补 G8–G10；captain 实跑 **19 passed / 0 failed**。
- `docs/ACCEPTANCE.md`：第 3 节扩为 **G1–G10**，覆盖行补上 F1/F2/C2b。

### 流程：抢单第 6、7 次

`t14` 完成时 coder-ds 立刻空闲，`t16` 又被抢（captain reassign 收回）。**已可确认抢单是空闲成员的默认行为**：不预先占住它，共享池任务必被抢。下一轮起：**建评审任务前先把下一个实现任务建好**。

---

## 2026-10-16 · 第 13 轮：增量 F1（core 串口参数 + 精确时钟）验收通过；**captain 的契约错了两次**

### t13 交付并验收（pass）

`SerialConfig` 只加了 `baud` 的历史结束：新增四个枚举（`DataBits` 5/6/7/8、`Parity` None/Odd/Even、`StopBits` 1/1.5/2、`FlowControl` None/RtsCts/XonXoff）+ `SerialFrame`（四项参数载体，Default = 8N1）；**唯一落点** `build_serial_builder(cfg, frame)` 把四个值真正链到 serialport builder，读写两条路径共用；`validate()` 对非法组合**点名冲突**。时间戳侧新增 `SessionStart { wall_ms, mono_micros }`（create_session 里背靠背取双时钟）→ `SessionSnapshot::wall_time_ms_for(t_mono)` 精确换算。

实测：core **76 passed**（+13）、cli 27、app 8；clippy / fmt 干净；`check -p embhub-app --all-targets` exit 0；回归 5 条全 0；Cargo.lock 未变。

### 一处形状偏离，captain 裁定**接受**

契约要求把四项参数加在 `SerialConfig` 上；实际交付为独立 `SerialFrame` + `open_with_frame(cfg, frame)`。原因链是硬的：`SerialConfig` 被 out-of-scope 的 cli/app 用**完整字面量**构造，Rust 无字段默认值（成员实测 `E0658`），加字段必致 `E0063`；成员先在那两处各补 `..SerialConfig::default()`，**被平台门禁以 `crates/embhub-cli/src/main.rs is out_of_scope` 拒绝**，于是改为不动那两个文件。

**captain 独立核实（未采信自述）**：cli/app 中只匹配到原有 `SerialConfig {` 字面量，**无 `..Default::default()`、无 `SerialFrame` 引用** ⇒ 临时 6 行确无残留；`build_serial_builder` 确实把四个值全链上 builder；`open(cfg)` 有明确的 8N1 文档并委托给 `open_with_frame`，**不是静默陷阱**。

**裁定理由**：「帧格式（数据位/校验/停止位）」本就是串口既有术语，与 `SerialConfig`（端点 + 超时）分层是更清晰的划分；目标（四项可配、真正生效、非法组合点名报错、有测试）全部达成；成员遇阻时**遵守平台门禁而不是绕开**——这是本轮最值得肯定的行为。**契约里的"加在 SerialConfig 上"是手段而非目的，captain 承认自己过度指定了实现形状。**

### captain 认领的两处契约错误（重要）

1. **1.5 停止位**：captain 在契约里要求支持 1/1.5/2，但 serialport 4.10.1 的 `StopBits` 只有 `One`/`Two`（成员读 `.cargo` 源码确认）。成员**拒绝静默折算**、让 `StopBits::OneAndHalf` 返回明确错误——正确处理。
2. **"parity 与 data_bits 的非法搭配"是 captain 凭空写的规则**，真实平台（serialport 枚举 / Win32 DCB / 16550）**不存在**该限制。成员**明确拒绝编造假规则**，只实现了两类真实冲突（5 数据位+2 停止位；6/7/8 数据位+1.5 停止位）——这个判断值得肯定。

据此已用 `agent_teams_amend_task` **修订 t14 契约**（记录 1 版修订）：改用 `SerialFrame`/`open_with_frame` 形状、停止位只给 1 和 2、删去 parity×data_bits 要求、时间戳指定用 `wall_time_ms_for(t_mono)`。**注意：修订时 t14 已被领取**，故 captain 另发一条消息把三处变更直接告知实现者，避免它按废止的契约干活。

### app build 的 exit 101 不是编译错误

`cargo build -p embhub-app` 报 101，真因是 **PID 12452（13:44:57 启动，用户的 GUI 交互验收实例）占用了 exe**，无法重链接。captain 核实：该进程确实在跑，且 `cargo check -p embhub-app --all-targets` exit 0 ⇒ 编译无问题。成员**没有杀掉用户的 GUI** 去凑绿 build，处理正确。

### 已知未验证项（如实保留）

四项参数**是否真的改变了硬件通信行为**未做真机验证：本机没有第二个串口对端，且我们不向未知设备写入（沿用既有约束）。当前证据只有「枚举→serialport 映射单测」+「唯一落点代码复核」。真机验证留到 t14 界面做好后，由用户用板子试非 8N1 参数。

### 流程

本次评审任务**没有发生抢单**——因为 coder-ds 当时正忙 t14。再次印证：**让成员保持有事做**是解决"共享池任务被空闲成员抢单"的正解。

---

## 2026-10-16 · 第 12 轮：G1–G7 用户实测通过（captain 独立核了落盘日志）；转向「界面完善」

### 用户侧验收结果（G1–G7）

维护者在普通 shell 里跑通了全部 7 条：端口列表填充（这次是 `COM13 [usb] VID:PID=1A86:7523 USB-SERIAL CH340`）、插拔刷新、打开/关闭会话、接收区文本↔HEX、**真机发送成功**（发 `AA55080A001000FF` → 板子回 `BURST START count=10 size=16` + 10 行 + `BURST DONE`；另有两次 `AA5501FF` → `PONG fw=2.0.0`）、RX/TX 计数、按键上报都能看到。

### captain 的独立核验：拿用户这次真实会话的落盘日志做字节级解析

会话目录 `target\debug\embhub-data\sessions\s1792129848436-0000`，用**纯 PowerShell 按格式遍历**（不碰任何 Rust 代码）：

| 项 | 值 |
| --- | --- |
| `header.bin` | 135 字节；magic `EMBHLOG`、**version=2**、`source_config = serial:COM13@115200`；账目 24+88+4+19 = **135 == 实际** ✓ |
| `seg-000000.bin` | 2487 字节；**78 条记录**、payload 总字节 **1239**、未成记录尾部 0 |
| 与界面显示对比 | 界面 RX **1239** ⇒ **磁盘上就是 1239，完全一致** |

**这是端到端真机证据：GUI → core → 落盘，一个字节不差。** 也是本项目第一次用"用户在真机上跑出来的会话"做独立核对。

### 一处必须记录的 captain 疏漏：**GUI 会话没有固件指纹**

同一次解析里，指纹段内容是：

```
not_collected = '会话创建时未提供固件指纹（未采集）'
```

也就是说**从 GUI 开出来的每一个会话都不带指纹**。SPEC 3.5 明确要求"采集时机：会话创建时"，而 B1/B2 两轮做出来的指纹能力**在产品主界面（GUI）上是隐形的**。

**根因是 captain 定 t10 契约时的疏漏**：`open_session(port, baud)` 根本没给指纹留位置。这不是实现者的问题——它严格按契约做了。

**已登记为待办项（增量 D）**：把指纹采集接进 `open_session`。维护者本轮选择了先做界面完善（增量 F），所以 D 延后。

### 三条如实记录

1. **`os error 5` 已定性**：日志里 `[13:54:52] 采集已停止（致命错误）：读取失败: 拒绝访问。(os error 5)`，维护者确认是**当时断开了板子与 PC 的连接**。因此这是预期行为，不是 bug。附带好消息：随后点「关闭会话」日志被**正常 seal**，1239 字节完整落盘，降级行为正确。
2. **维护者对"错误提示"的原则（captain 完全同意并采纳）**：「拔线后给出清晰提示，**如果你真的能做到判明当前采集终止是什么原因，你就做，不然不要做以免误导**」。据此：**不做猜原因的错误文案**，只在能**确证**原因时给具体诊断；**不做"一键重连"**（维护者认为没必要）。
3. **G7 的"看到丢弃计数变化"未获证据**：截图里显示丢字节为 **0**（只发了约 200 字节的 BURST，远不足以触发背压）。计数器的**存在**验到了；"看到它变化"没验到。但背压路径本身已由 C1/C3 的**显示 100% 丢弃**对抗测试独立证明，故不视为风险——只是把话说准。

### 下一步：增量 F（用户指定「先完善串口助手界面」）

按**层**拆两个任务，避免同时改同一批文件：

| 任务 | 内容 | 依赖 |
| --- | --- | --- |
| **t13（core）** | `SerialConfig` 扩 数据位/校验位/停止位/流控 并**真正应用到 serialport**；非法组合给具体冲突错误；另暴露精确的 `(start_wall_ms, start_mono_micros)` 对应关系 | — |
| **t14（GUI）** | 四个参数控件（`open_session` 改收配置对象）；接收区**墙上时钟时间戳开关**；**定时发送**（间隔+启停，关会话自动停） | t13 |

契约里两条防坑要求：① **运行中参数控件必须禁用**，避免"界面显示 115200 实际跑 9600"这类误导；② 时间戳**必须用精确对应关系换算**，**不得用"第一批到达时间"近似冒充会话起始**（那会引入等于沉默时长的偏移）。

明确**不做**：导出/保存接收内容到文件——那需要系统文件对话框（引入新 crate，沙箱无网络装不了），留到后续用"路径输入框 + 保存命令"的零依赖做法。

---

## 2026-10-16 · 第 11 轮：增量 C2b（GUI 串口助手面板）验收通过——**但交互部分明确移交用户**

`t10`（implementation，`coder-ds`）一次 attempt 完成；captain 建 `t12`（review）并亲自裁决 **pass**，但**范围限定为「适配层与接线」**。

### 交付内容（只动 `crates/embhub-app`，3 个文件）

| 文件 | 内容 |
| --- | --- |
| `src/main.rs` | 4 个命令 `open_session(port,baud)` / `close_session()` / `session_stats()` / `send_data(data,mode,append)`（保留 `list_ports`）；事件 `session-batch` 载荷 `{seq,t_mono,hex}`；**删掉 spike 专用的 `read_probe`**；建窗失败从裸 panic 改为明确错误 + 排查提示 + exit 1；8 个单测 |
| `ui/index.html` | 重写为串口助手：刷新端口 / 选端口与波特率 / 打开·关闭（按钮状态随会话变）/ 接收区 文本↔HEX / 清空 / 自动滚动 / 发送区 文本·HEX + none·CR·LF·CRLF / RX·TX·显示丢弃 三计数 / 错误面板。原生 HTML/JS，零构建依赖 |
| `capabilities/default.json` | 显式补 `core:event:default` |

### captain 独立验收

- 复跑：`build -p embhub-app` exit 0；clippy/fmt 干净；core **63** / cli **27**（与 t9 完全一致 ⇒ core 与 CLI 未动）；**app 8 passed**；`loopback` 与 `list` exit 0。
- **captain 自己写正则做静态接线校验**（不采信实现者的 Python 脚本）：后端注册命令集与前端 `invoke` 集**完全对称**（5 个，双向差集为空）；`emit`/`listen` 事件名一致（`session-batch`）；前端 18 个 `getElementById` 引用**全部有定义**（缺失 0）；另核实 3 个"定义但未被 getElementById 引用"的 id 均正当（`bauds` 是 `<datalist>`、`counters` 是 CSS 容器、`rxHint` 是静态提示）；无 import / require / node_modules / 外链 script ⇒ 零构建依赖成立。
- **范围用两道证据**：git status 仅 `crates/embhub-app/**`；core/src、cli/src 的 mtime 停在 t9 的时间窗（13:14–13:15），app 为 13:20–13:23。
- **代码级复核事件泵**：`pump_batches` 在会话结束后用 0 超时**排空尾部批次**再退出（否则最后几批"已落盘没上屏"）；其单测 `pump_turns_core_batches_into_events` **故意不置 stop 标志**、逼泵自己走该路径，再断言 `seq` 从 1 起严格递增——真在测那条路径。

### 明确移交、不予声称的部分（本轮最重要的一条）

**交互式 GUI 验收未完成。** DSH 沙箱内 WebView2 创建必失败（`HRESULT(0x8000FFFF)`）；实现者把 `EMBHUB_DATA_DIR` 改到沙箱允许位置后重试结果相同，据此判定为**环境限制而非代码问题**（与 Phase 0 spike 当年的现象一致，那次是用户在沙箱外启动才成功）。

实现者**如实声明"没有实际点过界面"**，没有把静态校验冒充成交互验收——处理正确。captain 同样**不声称**这一段已完成，把它拆成 7 条用户验收项 **G1–G7** 写入 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md)：窗口/端口列表、插拔刷新、打开会话、接收区三操作、**发 `AA5501FF` 看板子回不回 `PONG`**、RX/TX 计数对账、高流量下显示丢弃可见而 RX 不停。

### 裁定：**不需要**加 headless 自检入口

实现者提议给适配层加 headless 自检入口来"补上 GUI 的自证缺口"。**captain 否决**：适配层逻辑（命令、事件泵、DTO 映射、hex/append 解析）已由 8 个单测覆盖（泵用真回环会话），再加 headless 入口只会重复跑同一批函数，**无法覆盖真正的缺口（WebView2 渲染与 DOM 交互）**。为把"不可自证"改造成"看着可自证"而在生产代码里加测试专用入口，是花架子而不是证据——缺口应如实移交人工。

### 验收工具同步更新

- `scripts/accept.ps1`：**19 项自动检查**（新增 B6 app 测试、F1–F3 发送能力），captain 实跑 **19 passed / 0 failed**；人工项提示改为 G1–G7。
- `docs/ACCEPTANCE.md`：补充 F 组（发送能力）、重写第 3 节为 G1–G7 带操作步骤与失败处置、更新第 5 节诚实清单、第 6 节可证伪点新增 4 条 GUI 相关（含"G5 板子不回而别的串口助手能回"这种最关键的对照）。

### 流程问题（第 5 次，根因已确认）

`t12` 又被抢（t10 一完成 coder-ds 就空闲）。**根因确认**：成员空闲时共享池任务会被立即抢单。**解法**：先把下一个实现任务建好占住成员，再建评审任务。

---

## 2026-10-16 · 第 10 轮：目标转向「串口助手基本功能」；增量 C2a（发送能力 + Session）验收通过

### 目标调整

维护者明确：**当前核心目标是实现串口助手的基本功能**。据此把工作重心从"日志可追溯"转到"可用"。

差距诊断：C1 的流式管线**只能读**。SPEC 里 `ByteSource` 是只读接口，所以"发送"必须作为**另一项能力**引入，而不是往 `ByteSource` 里塞 `write`。于是拆成两个任务：

| 任务 | 内容 | 状态 |
| --- | --- | --- |
| **t9** | core：`ByteSink` 发送能力 + `Session` 最小实现 + `cli send` / `cli loopback` | ✅ 已验收 |
| **t10** | GUI：串口助手面板（打开/关闭 + 接收显示 + 发送 + 计数） | 依赖 t9，进行中 |

### t9 交付内容

| 文件 | 内容 |
| --- | --- |
| `core/src/source.rs` | 新增 `ByteSink { write_all, flush }`（`SinkError = SourceError`，因读写失败模式同构）；`SerialSource::try_clone_sink()` 用 serialport `try_clone()` 给出**共享同一物理端口**的写句柄；`SyntheticSource::loopback()` 给**回环**写句柄 |
| `core/src/session.rs`（新） | SPEC 3.4 最小实现：`start`/`stop`（幂等）/`stats`（含 tx 计数，停后仍可读）/`recv_batch`/`send` |
| `cli/src/main.rs` | `loopback --bytes N`（回环四方一致 + 逐字节比对）、`send --port <p> --data <hex:…\|text:…> [--append …] [--repeat N]` |

**`ByteSink` 单独成 trait 的理由**（实现者写在模块注释里，captain 认可）：发送不是"反过来读"——读句柄与写句柄可以是两个独立对象，失败模式也不同；并进 `ByteSource` 会逼着回放源这种"天然只能读"的实现去实现写方法。

### captain 独立验收

- 复跑 7 条 verify：core **63 passed**、cli **27 passed**、clippy/fmt 干净、`loopback --bytes 1000000` exit 0（written == read_back == logged == replay == reference == 1000000，display 16/16，逐字节一致）、`send --port NOPE` exit 1（契约要求）、`build -p embhub-app` exit 0；回归 6 条全 0。
- **captain 自加的验证**：① `loopback --bytes 0 / 1 / 1000001`（边界与非整数尺寸，实现者只跑了 1000000）；② 逐一实跑 5 种非法 `send` 输入，确认错误原因**具体到可操作**（"缺少 --data（不允许静默发送空数据）"这类），不是笼统失败；③ **测试名差集由 captain 独立重做**（上轮 50+17 逐条在新 63+27 中查到，零删除零改名，新增 23 条）。
- 代码级复核：`RecordingSink` 单测断言的是**确切字节与 flush 次数**（`AT\r\nAT\r\nAT\r\n`、12 字节、flush 3 次），不是"调用成功即通过"；失败路径的错误串带「第几次 / 已发多少字节 / 底层原因」，对 GUI 诊断友好。

### captain 明确背书的一处克制行为（值得记下）

实现者主动声明：**没有对任何真实串口写入**。本机存在 COM3..COM12，向未知设备写字节属硬件副作用（可能复位设备、使其进入 bootloader 等），未经许可不做。

**captain 背书并维持该约束。** 因此 `send` 的成功路径由「回环端到端（经 Session）」+「RecordingSink 单测」覆盖；**真实物理端口的发送未验证，是设计上的有意保留**，已转为用户侧验收项（GUI 接上后在真机点一次发送，看板子是否回帧）。

### 流程：困扰四轮的"评审任务被抢"根因找到了

前四轮（t2/t4/t6/t8）评审任务建好后都被调度器**立即派给空闲的 coder-ds**，captain 每次都得中断它再收回。本轮 **t9 完成时 t10 立刻就绪并占住了 coder-ds**，调度器没有空闲成员可抢——t11（评审）顺利直接归 captain。

**根因**：共享池任务会被**空闲成员**立即抢单。
**解法**：让成员保持有事做（任务排队），或任务一就绪就立刻 reassign。此前"提前建 + 加依赖"之所以无效，是因为任务一旦变可就绪就会被抢。

### 下一步

`t10`（GUI 串口助手面板）进行中。契约里已把适配层边界钉死：4 个命令（`open_session`/`close_session`/`session_stats`/`send_data`）+ 1 个事件（`session-batch`，载荷 `{seq, t_mono, hex}`），且 `crates/embhub-app/` 是 t10 唯一可改范围——core 与 CLI 一行不许动。

---

## 2026-10-16 · 第 9 轮：增量 C1（core 流式管线 + 背压）交付并验收通过

`t7`（implementation，`coder-ds`）一次 attempt 完成；captain 建 `t8`（review，**带 t7 依赖**以防被抢）并亲自承担，裁决 **pass**。

### 交付内容（3 个文件，全在 inScope）

| 文件 | 内容 |
| --- | --- |
| `crates/embhub-core/src/pipeline.rs`（新） | 常驻读取线程：**到达点时间戳原样搬运** → **先 append 落盘**（失败即致命并记账）→ 显示旁路按「≥8 KiB 或 ≥30 ms 先到先发」攒批、用 `try_send` 投入 `sync_channel(display_capacity)`，满/断开即丢批次并计 `batches_dropped` / `display_bytes_dropped`；`stop()` 幂等（join+seal）、`stats()` 停后可读、`Drop` 兜底 |
| `crates/embhub-core/src/lib.rs` | 注册并再导出 |
| `crates/embhub-cli/src/main.rs` | `stream --bytes N [--chunk K] [--consume fast\|slow\|stalled] [--display-capacity C]`，**退出码只看落盘零丢失** |

### captain 的两项独立验证（这是本轮的重点）

**① 对抗性测试：`--display-capacity 0`**（投递通道零缓冲，显示路径理论上一个字节都收不到）

```
batches_emitted 0 / batches_dropped 1024 / display_bytes_dropped 67108864（显示 100% 丢弃）
logged_bytes = replay_bytes = source = 67108864      exit 0
```

**显示路径全军覆没、落盘路径零丢失** —— 这是 SPEC 4.3 那条硬约束最强的直接证据，不是推理。账目也自洽：`4194304 + 62914560 = 67108864`（容量 64 时）、`0 + 67108864 = 67108864`（容量 0 时）。

**② 完全绕开 core 的磁盘独立解析**

实现者提醒「CLI 的 `replay_bytes` 与 `stats` 同源，算自证」，建议直接数 `seg-*.bin`。它说得对，而且它自己**只提议、未执行**——captain 做了：

跑 512 MiB stream 期间持续镜像在途会话目录，再用**纯 PowerShell 按 16 字节记录头（`t_mono u64 | len u32 | crc u32`）自行遍历分片字节**：

| 项 | 值 |
| --- | --- |
| 分片数 / 分片总字节 | 65 / 537,001,984 |
| 记录条数 | 8192 |
| payload 总字节 | **536,870,912** |
| 账目 16×8192 + payload + 尾部 | 537,001,984 == 分片总字节 ✓ |
| 到达时间戳单调不减 | True |
| **与源产出对比** | 源 536,870,912，读出 payload 536,870,912，**差 = 0** |

**这不再是程序自报，而是从磁盘原始字节里数出来的零丢失证据。**

### 裁定实现者上报的两点

1. **`stop()` 语义为「现在就停」—— 接受。** 实现者在开发中真实踩到竞态（`spawn` 后立刻 `stop()`，读取线程可能首轮就观察到停止标志而提前收尾，`source_bytes` 只读到一半）。它**没有掩盖**，而是新增 `wait_until_finished(timeout)`（Condvar，不忙等）把「等自然结束」与「现在就停」分成两个命名明确的方法。这与 SPEC 3.4「停止即释放句柄与线程」一致，停止按钮也不应阻塞——两个清晰方法优于一个含糊方法。
2. **既有测试含性**：实现者做了机械差集；captain **独立重做一遍**（上轮 41+12 的名字逐条在本轮 50+17 中查找），结论一致：零删除、零改名，新增 14 条（9 pipeline + 5 stream）。

### 流程：评审任务第 4 次被抢，但这次成员正确拦截

`t8` 建好后仍被调度器派给了 `coder-ds`。它**拒绝自审**、没有跑任何 verify、没有产出任何可被误读为评审证据的东西，而是把「该任务不可由我执行」登记为 finding（severity high）并把任务标 failed，再请 captain 重派——处理得完全正确。captain 随即 reassign 给自己完成 attempt 2。

> 说明：本轮我确实按上一轮的改进**给评审任务加了 `t7` 依赖**，但 `t7` 一完成、`t8` 变可就绪，调度器依然抢先派给了空闲成员。看来"提前建 + 加依赖"不足以避免，**下次改为：任务一就绪就立刻 reassign，接受这一秒的竞态**，或接受成员主动拦截这一层兜底（本轮证明这层兜底是有效的）。

### 下一步：增量 C2

把 GUI 接到这条管线上：`start_session` / `stop_session` / 会话统计事件 + 实时显示，用合成源驱动（不依赖硬件）。C1 已经把 core 侧全部做完并验证，C2 只动 `crates/embhub-app`。

### 附带交付：验收工具（应维护者要求）

维护者要求"把验收清单以及验收成功的标准发给我"，据此新增两件东西：

- [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) —— 验收清单：15 条自动项 + 3 条人工项，**每条都给原始命令、期望输出、通过标准**，并列出"什么情况下应该推翻我的结论"（可证伪点）。
- [`scripts/accept.ps1`](scripts/accept.ps1) —— 一条命令跑完 15 条自动项并逐条打印 PASS/FAIL。**纯 ASCII、PS 5.1 兼容**（三元运算符 `? :` 是 PS7+ 才有的，第一版写错已修；`деп` 误入注释也已清除——非 ASCII 字节数现为 0）。维护者终端可直接 `. .\scripts\accept.ps1`；captain 在沙箱内用 `iex` 自测通过：**15 passed, 0 failed**。

设计要点：脚本只是**便利**，每条检查都能手敲复现（文档给了原始命令），所以维护者不必信任脚本本身；脚本刻意不截断被验命令的输出管道（截断会伪造 `exit=-1`）。

---

## 2026-10-16 · 第 8 轮：增量 B2（指纹写进会话头 / 日志格式 v1→v2）交付并验收通过

`t5`（implementation，`coder-ds`）一次 attempt 完成；captain 建 `t6`（review）并亲自承担，裁决 **pass**——且本次裁决**覆盖当前字节**（框架已提示 t2 的旧裁决所依据的字节已被后续增量改掉）。

### 交付内容

| 项 | 内容 |
| --- | --- |
| 格式 | `FORMAT_VERSION = 2`；头布局 `magic[8] \| version u32 \| start_wall_ms u64 \| fp_len u32 \| fp_json[fp_len] \| cfg_len u32 \| cfg` |
| 指纹段 | 新增 `FingerprintSection { collected: Option<FirmwareFingerprint>, not_collected: Option<String> }`，不变量「**恰好一个有值**」在写入与读取两端都校验 |
| v1 处理 | 明确拒绝并报「日志格式 v1 已废弃，需 v2…」，**绝不按 v2 解析**；未知未来版本单独分支 |
| 端到端 | `selftest --repo <dir> [--bin <file>]`：采集 → 写进 v2 头 → 落盘 seal → **从磁盘 header.bin 读回** → `diff_fingerprint()` 逐字段比对，不一致非零退出 |
| 依赖 | `serde_json` 从 dev-dependencies 移到 dependencies —— **`git diff Cargo.lock` 完全为空**（dev-dep 本就进锁文件，连依赖边都没变） |

### captain 独立验收（不采信自述）

- 复跑 9 条 verify 全部 exit 0：core **41 passed**、cli **12 passed**、clippy/fmt 干净、`selftest --repo` exit 0（**版本=2 + 8/8 字段比对**）、`selftest` 无 `--repo` exit 0（行为不变且记录未采集原因）、`fingerprint`/`list`/`build -p embhub-app` 均 exit 0。
- 加测 `selftest --bytes 268435456`（256 MiB）→ exit 0，8/8 字段比对通过，闭环 268435456 字节（27.5s）。
- **captain 自己做的字节级独立校验（不经任何 Rust 代码）**：对一个真实落盘的 `header.bin` 用 PowerShell 按偏移解析 → 总长 **558**、magic=`EMBHLOG\0`、version=2、fp_len=486、cfg_len=44、source_config 紧随其后，**账目 24+486+4+44 = 558 与实际文件长完全相符**；指纹段能被 .NET `ConvertFrom-Json` 解析，`collected` 下 8 字段齐全（`chip`/`probe_id` 为 `Missing` 且带 Phase 7 原因）。**这条排除了「只在内存里比对、磁盘上其实没有指纹」这一最阴险的失败模式。**
- 读码确认比对对象确实来自磁盘：`run_selftest` 在 `seal` 之后调 `read_session_header(&dir)`，而该函数内部是 `fs::read(.../header.bin)`。

### 裁定：实现者上报的既有测试改动

`session_header_roundtrip_contains_all_contract_fields` 改了断言。它原来断言「32 字节全零指纹占位存在」——而那个占位**正是本增量要替换掉的对象**，v2 下已无意义；且它不在 captain 点名保护的 7 条之内。

**裁定：接受。** 替换后的断言**严格更强**：不止断言未采集时 `collected.is_none()` 且必带原因，还**直接读原始字节**验证 magic 位置、版本字段==2、`fp_len>0`、指纹段是合法 JSON 且含 `collected`/`not_collected` 两键、且 `fp_len != V1_FINGERPRINT_PLACEHOLDER_LEN`。

被点名保护的 7 条（`empty_session_replays_zero_bytes`、`exactly_one_segment_when_exact_fit`、`rolls_over_across_segment_boundary`、两条 `tampered_*`、`replay_is_byte_for_byte_identical_to_injected`、`core_has_no_tauri_dependency`）逐条确认存在且通过。

### 流程问题（第 3 次同类）

评审任务**又一次**被调度器抢先派给实现者本人（t2/t4/t6 各一次），captain 每次都要立刻 `reassign_task` 收回，代价是白中断成员一次。**下次改为：captain 在实现任务完成前就先把评审任务建好并收回给 captain。**

另：`target\tmp` 下留有实现者做独立校验的产物与一个未清理的会话目录（`embhub-store-test-v1-reject-*`）。`target/` 已被 `.gitignore` 覆盖，无仓库影响，属卫生问题。

### 下一步：增量 C

Phase 1 还差**把真实串口接进这条管线**：目前 `SerialSource` 已在 `core` 里，但 GUI 仍用 spike 的阻塞式 `read_probe`，且没有「会话」对象、没有批量事件推送与背压。增量 C = 常驻读取线程 + 批量推送 + 背压 + 用合成源驱动 GUI（不需要硬件即可验收）。

---

## 2026-10-16 · 第 7 轮：增量 B1（固件指纹采集）交付并验收通过

`t3`（implementation，assignee `coder-ds`）一次 attempt 完成；captain 建 `t4`（review）并亲自承担，裁决 **pass**。

### 交付内容（4 个文件，全在 inScope）

| 文件 | 内容 |
| --- | --- |
| `crates/embhub-core/src/sha256.rs`（新） | **自行实现**的流式 SHA-256，纯 std、零新依赖；用 FIPS 180-4 标准向量锁死 |
| `crates/embhub-core/src/fingerprint.rs`（新） | SPEC 3.5 采集：`Field<T> { Value(T), Missing(String) }`；`collect()` 永不 panic；commit 强制 40 位 hex 校验；`dirty` = `git status --porcelain` 非空；`bin_hash = sha256:<64hex>` 流式算内容；`build_time` = 产物 mtime（Unix ms） |
| `crates/embhub-core/src/lib.rs` | 注册模块 + 再导出 |
| `crates/embhub-cli/src/main.rs` | 新增 `fingerprint --repo <dir> [--bin <file>]` |

### captain 独立验收（不采信自述）

- 复跑 8 条 verify：core **35 passed**、cli **10 passed**、clippy `-D warnings` exit 0、fmt `--check` exit 0、`fingerprint` exit 0、`selftest --bytes 1000000` exit 0、`list` exit 0（10 口）、`build -p embhub-app` exit 0。
- **自行增加的交叉校验**：对同一文件，embhub 报 `sha256:b9318235052d3442351f8e523e1d7353a8ae895712eebf6e0ba6ca145abb0784`，Windows `Get-FileHash -Algorithm SHA256` 得到**完全相同**的字符串 → 自实现 SHA-256 与系统实现在真实文件上一致。**这是本项目第一次用外部实现校验自己的实现。**
- 代码级复核：`Field<T>` 只有 `Value` / `Missing(String)` 两态且 `Missing` 必携原因 → 「静默省略」**在类型上不成立**（不是靠约定）；`make_repo` 真跑 `git init/add/commit`（身份用 `-c` 传参，**不写全局配置**）；`make_non_repo` 写坏 `.git` 文件并注释了原因。
- 依赖未变：`Cargo.lock` 仍是 108752 B / mtime 19:01:47。

### 裁定：实现者提出的测试口径问题

实现者问：临时目录在工作区仓库内，git 会对「没有 `.git` 的子目录」**向上**认成工作区仓库，所以「非 git 目录」测试改用「`.git` 文件指向不存在路径」。

**裁定：接受，不补测。** 三条理由，其中两条 captain 自己验过：① 独立复现了 git 向上查找（`target\tmp\notarepo` 的 `rev-parse --show-toplevel` 返回工作区根）；② 沙箱只允许工作区内写、而工作区本身是 git 仓库 → 「完全不在任何仓库内」的目录**物理不可达**；③ 坏 `.git` 构造让 git 确定性报 `not a git repository` 且不回退，走的正是待测错误路径。

### 两条流程问题（与实现质量无关）

1. **评审任务被调度器抢先派给实现者（本会话第 2 次，t2/t4 各一次）**。评审任务建到共享池后，空闲成员会立即抢单——那正是「自己评审自己」的无效情形；captain 每次都要立刻 `reassign_task` 收回，代价是**白中断成员一次**。**后续做法：评审任务建好后立即 reassign，或提前建好。**
2. **captain 第 3 次同类失误**：又用 `Select-Object -First` 截断被验命令的输出管道，得到 `exit=-1` 并一度误读为失败（`list` 一次、`selftest --bytes 0` 一次、本轮 `list` 一次）。**规则化：验证命令不得截断被验命令的输出管道。**

### 下一步

增量 **B2**：把指纹真正写进 `LogStore` 会话头。当前会话头里的指纹字段是 32 字节占位（`FORMAT_VERSION = 1`），而指纹含 commit(40 hex) + dirty + bin_hash(64 hex) + build_time，**32 字节装不下**，因此 B2 需要把格式升到 v2、改为长度前缀的指纹段。这是 B2 唯一的格式级决策。

---

## 2026-10-16 · 第 6 轮：Phase 0 全部通过 + 交付门清除 + 开工增量 B1

### Phase 0：三条判据全部通过

用户用真实板子（STM32G474VET6 + USART1 测试固件，协议见 [`docs/test/PROTOCOL.md`](docs/test/PROTOCOL.md)）实机验证：

| 判据 | 结果 |
| --- | --- |
| 出窗口 | ✅ |
| **插拔串口后列表刷新** | ✅ 插入后 10 → 11 个口（COM13 出现），拔掉后回到 10 个 |
| **115200 收到真实数据** | ✅ |

**因此 Phase 0 结论：通过。技术路线（Tauri v2 + Rust）不再有未验证的前提。** 先前「用户主动延后」的两条已关闭。

> 本轮为定位「收不到数据」排查过一轮：用独立的 .NET `SerialPort` 实现（DTR/RTS 显式关闭）做对照，同样读不到、发 PING 帧也无应答，据此排除「我们工具的问题」。最终原因是**板子供电不足**——USB-TTL 只给 TX/RX/GND 时电流不够，板子起不来，现象与"收不到数据"一致。**结论已归档，无需再排查。**

### 一条对后续有用的事实：本机串口大多是"假的"

用注册表 `HKLM\HARDWARE\DEVICEMAP\SERIALCOMM` 挖出各 COM 口的真实设备路径：

```
\Device\BthModem0..9  <-  COM3..COM12（10 个全都是蓝牙调制解调器，虚拟口）
\Device\Serial2       <-  COM13（真实串口设备）
```

这解释了为什么 `list_ports()` 把它们全报成 `port_type = unknown`（没有 USB VID/PID）。**以后做端口过滤/自动识别时，不要假设 COM 号连续或都存在真实设备。**

### 交付门清除（补做正式评审）

增量 A 交付后，团队 loop 报 `blocked: completed implementation has no passing review`。captain 建了正式评审任务 `t2`（kind=review，reviewedTaskId=t1），并**由 captain 本人承担**——依据是用户明确的职责划分「主代理负责最后的验收」，且实现者是 coder-ds，满足「评审者不得是实现者」。

- 流程插曲（如实记录）：`t2` 建到共享池后被调度器**自动派给了 coder-ds**（attempt 1），那正是"自己评审自己"的无效情形；captain 立即用 `reassign_task` 收回（attempt 2）并完成评审。coder-ds 那次 attempt 被中断，无产出损失。
- **裁决：pass**。完整证据见 `t2` 的 output。

### 增量 B1 已开工

`t3`（kind=implementation）已派给 `coder-ds`，内容：按 SPEC 3.5 实现 `FirmwareFingerprint` 采集（git `rev-parse`/`status --porcelain` 取 commit/dirty，构建产物取**内容**哈希，记录 build_time），并在 `embhub-cli` 增加 `fingerprint` 子命令。**明确不做**：不改日志存储格式（写入会话头留到 B2）、不采集 chip/probe_id（Phase 7）、不新增第三方依赖。

关键验收约束：`dirty` 测试必须**自建临时 git 仓库**（不得依赖本工作区状态）；`bin_hash` 必须是内容哈希（同内容不同路径相同、改一字节不同）；任何取不到的字段必须为 `None` + 原因字符串，**不得静默省略**。

---

## 2026-10-15 · 第 5 轮：Phase 1 增量 A 验收通过（「零丢失」最小闭环）

### 换人决策

kimi（`moonshotai-cn` / `kimi-k3`）累计 **6 次 attempt 全部 429** 失败。项目限速经用户截图确认为**项目级** `并发数 = 1 / RPM = 3 / TPM 500000 / TPD 1500000`。

需要记住的两条经验（都已在上文第 4 轮留证）：

1. **kimi 不是"跑不动"，而是"跑得慢"**——我先前"无法完成任何有意义回合"的判断被 attempt 4 证伪（它活了 6 分钟，产出 38 KB 代码 + 21 个测试）。
2. **失败会累积进度**：成员与 captain 共用文件系统，每次失败留下的文件就是下一次的起点。因此正确策略是「失败 → 等足够长的间隔 → 重试」，而不是立刻重试（实测：间隔 ~10 分钟的 attempt 3/4 有产出，间隔 ~4–6 分钟的 attempt 5/6 产出为 0）。

用户最终决定换 `deepseek-official`。操作：新增成员 `coder-ds`（`deepseek-official` / `deepseek-flash`），把 `t1` 转交（attempt 7），移除 kimi 成员 `coder`。**前一位留下的成果全部保留、未重写**（我在 `coder-ds` 的执行提示里写明了现状与"不要重写"）。

### 交付与 captain 独立验收

`coder-ds` **一次 attempt 即完成**。captain **没有采信成员自述**，亲自复跑全部验收命令，并额外做了成员未声称的加测与代码级复核。

| 验收项 | captain 实测结果 |
| --- | --- |
| `cargo test -p embhub-core` | **24 passed / 0 failed**，exit 0 |
| `cargo test -p embhub-cli` | **8 passed / 0 failed**，exit 0 |
| `clippy --all-targets -- -D warnings` | exit 0，无 warning |
| `fmt --all --check` | exit 0，无 diff |
| `selftest --bytes 67108864` | exit 0；注入 == 落盘 == 回放 == **67108864**；逐字节比对一致；磁盘实测 67125248 |
| `list` | exit 0，10 个串口 |
| `build -p embhub-app` | exit 0（GUI 未被弄坏） |

**captain 额外加测（成员未声称）**：

- `selftest --bytes 1000000 --seed 7` → exit 0，三计数相等，磁盘 `1000256 = 1000000 + 16×16`（证明不是只对 64 MiB 硬编码）。
- `selftest --bytes 0`（边界）→ exit 0，三计数均为 0，打印闭环通过。
- `selftest --bytes abc` → exit 1（参数校验路径）。
- 磁盘字节独立验算：`67108864 + 1024×16 = 67125248` ✓ 与程序自报一致。

**代码级复核（不是只跑测试）**：

- 两条 CRC 篡改测试**是真篡改**，不是同义反复：`tampered_payload_byte_is_detected_by_crc` 实读 `seg-000000.bin`、翻转 payload 首字节、写回，再断言 `open_replay` 返回 `Err(Fatal)` 且消息含 `CRC32`；`tampered_byte_in_later_segment_is_detected_by_crc` 改**第二片**末字节，先断言 `segments >= 3`，再断言必须报错而非静默结束、报错前吐出字节不超过注入总量。
- `verdict()` 是五个条件的**纯合取**，无短路花招；`false → ExitCode::FAILURE` 一行映射（已读码确认）。

**残留缺口（成员主动披露，captain 判定可接受）**：「运行时计数真的对不上 → 非零退出」只有 `verdict()` 单测覆盖，**没有端到端故障注入**。判定理由：为一个恒真的单行映射在生产代码里加故障注入钩子，设计上比「纯函数单测 + 读码确认映射」更差。此缺口如实记录。

**范围合规**：实际改动仅 4 个文件（`cli/main.rs`、`core/lib.rs`、`core/source.rs`、`core/store.rs`），与声明一致；`Cargo.toml`/`Cargo.lock` 未被改动（lock 大小 108752、mtime 19:01:47，早于本轮）；`docs/**`、`scripts/**`、`crates/embhub-app/**` 未被触碰。新增第三方依赖 **0**；core manifest 无 tauri（另有测试 `core_has_no_tauri_dependency` 通过）。

### captain 自身的三次验证失误（如实记录）

1. 用 `cargo build` 代替 `cargo test` 判断"半成品可编译"，漏掉了测试侧的 `E0616`（`va.len` 漏括号）。**教训：验收必须跑 `cargo test`，`build` 不编译测试代码。**
2. 两次把 `Select-Object -First` 截断管道造成的 `exit = -1` 误读为程序失败（`list`、`selftest --bytes 0` 各一次），不截断复测均为 0。**教训：验证命令不要截断被验命令的输出管道。**

这两条都是 captain 的方法论错误，不是实现缺陷，记在此处以免下次重犯。

### 遗留事项

1. **工作区的 git 仓库由用户本人创建**（提交 `85adb45 "init"`）。captain 曾怀疑是 kimi 成员越界执行 `git init`，**经用户确认不是，该怀疑已撤回**——成员的范围合规性没有问题。captain 已把 `.agent-teams/` 与 `*.locked-*` 补进 `.gitignore`；工作树仍有 11 项未提交改动（随用户暂停开发而暂不提交）。
2. `target/debug/embhub-app.exe.locked-20261015`（12.7 MB）——产物改名残留，无害垃圾。
3. 19:10 启动的旧 spike GUI 进程**已自行退出**，先前 `os error 5` 的产物占用问题不复存在。

### 本轮结束后：项目暂停（用户决定）

用户选择**暂停开发**，先去接 USB 串口设备，把 Phase 0 的两条待验项（插拔后列表刷新、115200 收到真实数据）补验完再继续。**通过则进入 Phase 1 增量 B（固件指纹采集），有问题则按 PLAN 第 6 节切换判据回 Python 路线。**

captain 在暂停前给出的待验清单与一处**必须提醒的约束**：当前 `embhub-cli` **没有发送能力**（只有 `list` / `read` / `selftest`），GUI 的 `read_probe` 也只读不发。因此：

- 若要验"收到真实数据"，**必须有一个真正在发数据的对端**（板子开机打印、或另一个串口程序在发）；
- **单纯的 TX-RX 短接回环测不出来**——因为本工具不发，回环回来的还是空的；
- 若用户手上只有 USB-TTL 适配器而没有发送端，需要先给 CLI 加一个 `send` 子命令（预估 5 分钟工作量）才能自测接收通路。**等用户明确要求再做。**

---

## 2026-10-15 · 第 4 轮：Phase 0 通过 + 启动 Phase 1 增量 A（被 kimi 配额卡住）

### Phase 0 spike：通过

用户在普通终端 `cargo run -p embhub-app` 后目视确认：窗口标题正确、日志显示「发现 10 个串口：COM8, COM10, …」、点「刷新端口」产生第二条枚举记录。**这证明的不只是"窗口能开"**，而是整条 IPC 通路（前端 `invoke` → Rust command → `serialport`）是通的。

第 2、3 条（插拔刷新 / 115200 收真实数据）按用户决定标为**「用户主动延后」**，原因是他手头没有 USB 设备。**未通过，也未被证伪**；用户表示后续自验，有问题则重新选路线。

### 本轮新增的基础设施

`scripts/cargo.cmd` —— cargo 包装器。**起因是一个会让子代理直接卡死的坑**：沙箱里点源 `scripts/env.ps1` 会被 PowerShell 执行策略拦（`AuthorizationManager 检查失败`），而 `pwsh -File` 又不保留环境变量。`.cmd` 子进程不受执行策略约束，因此用它把 `RUSTUP_HOME`/`CARGO_HOME`/`TMP` 一次设好。
实测：`--version` 正常、`test -p embhub-core` 全绿、错误退出码 101 正确透传。

### 顺手修正的一处自身错误

先前的 README / PLAN / LOG 都建议「被执行策略拦时用 `pwsh -ExecutionPolicy Bypass -File .\scripts\env.ps1`」——**这条是错的**：那是子进程，环境变量不会留在用户终端里。已全部改为点源 `. .\scripts\env.ps1`，并注明必须先 `Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass`。

另外确认：**本会话的 shell 是 Windows PowerShell 5.1**（`5.1.26100.4202`，Desktop），`pwsh` 不在 PATH。5.1 对无 BOM 的 `.ps1` 按 ANSI(GBK) 解码 → 中文注释会被解错（实测 `iex` 直接抛解析错误）。因此 `scripts/env.ps1` 已改为**纯 ASCII**。

### 团队工作方式的确定

用户要求：**主代理（deepseek）负责规划与最终验收，子代理（kimi-k3）负责中间代码编写**。

据此建立 AgentTeams 团队 `embhub-zero-loss`，成员 `coder` = `moonshotai-cn` / `kimi-k3`，任务 `t1`（kind=implementation）实现 Phase 1 增量 A：

> ByteSource 接口（SerialSource + SyntheticSource）+ LogStore 写入/回放路径 + `cli selftest`，用合成源证明「注入 == 落盘 == 回放」，不依赖硬件、不新增第三方依赖。

**计划已经用户批准。** 契约要点：验收就是一条命令（`selftest --bytes 67108864` 打印三个相等计数）、6 条 verify 命令由 captain 亲自跑、明确禁止新增依赖（沙箱无网络，新增依赖会让整个 workspace 解析失败）、`crates/embhub-app/**` 划为 outOfScope。

### 阻塞：kimi 的组织级限流

`coder` 连续两次 attempt 均以**同一错误**不可恢复失败：

```
429: request reached organization max RPM: 3, please try again after 1 seconds
(type: rate_limit_reached_error)
```

**事实**：该 key 的组织配额是 `max RPM: 3`（每分钟 3 次模型请求）。agentic 编码回合至少需要十几次请求（读 SPEC、读代码、写 3~4 个文件、跑若干命令）。

**判断（有证据，但非定论）**：在 3 RPM 下，kimi 无法作为自主编码代理完成任何有意义的回合——第 4 次调用必然 429，而 runtime 的重试预算远小于等待窗口所需的耐心。这与代码难度无关，是配额结构问题。

**已做**：重试一次确认（attempt 2，同样失败）。用户选择「继续等/重试 kimi」，因此已安排 10 分钟后的定时重试，并设定硬边界：**若第三次仍失败则停止自动重试**，要求用户三选一——提高 Moonshot 组织配额 / 换 coder 模型 / 明确请求 captain 接手。

**用户核对结果**：截图确认项目限速就是 `并发数 = 1 / RPM = 3 / TPM 500000 / TPD 1500000`，是**项目级**配置（面包屑 `个人组织 > default`，左侧有「项目设置」）。`kimi-k3` 这个 model id 是**对的**——成员成功 spawn 过，从没报 id 错误。

### 关键修正：kimi 并没有"跑不动"，只是"跑得慢"，而且**进度会累积**

前三次 attempt（1/2/3）都在启动阶段几十秒内被 429 打回，我据此判断"kimi 无法完成任何 agentic 回合"——**这个判断被 attempt 4 证伪了，在此更正**。

attempt 4 于 20:19 派发（排在一个 10 分钟等待窗口之后），**活了约 6 分钟，写出了 38 KB 真实代码**：

| 文件 | 大小 | 说明 |
| --- | --- | --- |
| `crates/embhub-core/src/crc.rs` | 1,486 B | 自实现 `crc32`（**遵守了"禁止新增依赖"约束**） |
| `crates/embhub-core/src/source.rs` | 9,496 B | `ByteSource` trait、`SourceError`、`Block`、`MonoMicros`、`SyntheticSource`/`SyntheticConfig`、`SerialSource`/`SerialConfig` |
| `crates/embhub-core/src/store.rs` | 28,808 B | `HEADER_MAGIC = b"EMBHLOG\0"`、`FORMAT_VERSION = 1`、`create_session`/`append`/`seal`/`stats`/`open_replay`、`read_session_header`、`ReplaySource`、`SessionHeader/Meta/Stats` |
| `crates/embhub-core/src/lib.rs` | — | 已声明 `pub mod crc/source/store` |

`cargo build -p embhub-core` → **exit 0**（半成品可编译）。

**由此得到一条对工作方式有决定性影响的事实**：成员与我共用文件系统，**每次失败留下的文件都是下一次的起点**。所以正确策略不是"换个能跑的模型"，而是**「失败 → 等一个短窗口 → 重试」**，让进度跨 attempt 累积。

**经验证据（用于选择重试间隔）**：立即重试（attempt 2、3）几十秒即死；间隔 10 分钟的重试（attempt 4）跑了 6 分钟。因此重试必须**带间隔**，不能连发。

**剩余工作**（截至 20:27）：`crates/embhub-cli/src/main.rs` 的 `selftest` 子命令、以及验收要求的测试（空输入 / 跨分片 / CRC 篡改检出 / 回放逐字节一致）。

### 重试节奏与剩余工作量（20:31 更新）

attempt 4 实际不止写了三个模块，还**写了 21 个测试**：`store.rs` 12 个、`source.rs` 6 个、`crc.rs` 3 个 `#[test]`。也就是说剩余工作量比我先前估计的更小——**只差 `crates/embhub-cli/src/main.rs` 的 `selftest` 子命令**。

**重试间隔与产出的关系（实测，用于决定节奏）**：

| attempt | 距上次间隔 | 产出 |
| --- | --- | --- |
| 3 | ~10 分钟 | `crc.rs`（1.5 KB） |
| 4 | ~9 分钟 | 38 KB 代码 + 21 个测试 |
| 5 | ~4 分钟 | **0（几秒即 429）** |

结论：**间隔必须够长，立即或短间隔重试是纯浪费**。据此固定使用 10 分钟间隔。

**待处理**：`t1` 状态 failed（attempt 5），已排 10 分钟后的第 6 次重试（`schedule-cdf10578`）。已用完 3 次承诺重试中的 1 次；**第 6 次是最后一次自动重试**，仍不完成则停下交用户决定（换 `deepseek-official` 等）。

---

## 2026-10-15 · 第 3 轮：恢复 + 清阻塞 + Tauri 编译通过 + 沙箱挡住 GUI

### 恢复（强制关机之后）

| 检查项 | 结果 |
| --- | --- |
| 源码/文档 | 完好 |
| 工具链 | cargo/rustc 1.99.0 可用；`.cargo` 208 MB、`.rustup` 590 MB |
| 已有产物 | `target/debug/embhub-cli.exe`（0.37 MB） |
| registry 缓存 | 17 个文件，其中 **tauri 相关 0 个** → 上次的依赖下载确实从未发生 |
| `Cargo.lock` | **不含 tauri** → 已过期 |
| 探针残留 | `probe-tmp/`、`.tmp/` 均已清除 |
| 磁盘 | 113.71 GB |
| 后台任务 | 无 |

**恢复时发现的两条新事实**（比上次更严重一层）：

1. 加入 `embhub-app` 成员后，`cargo test --offline` **对整个 workspace 失败**（`no matching package named 'tauri' found ... required by embhub-app`）——**连 core/cli 的离线测试都被拖累**，不只是 app 编不了。
2. `rustfmt` / `clippy` **没装**（当初用 `--profile minimal`），`rustup component add` 同样需要网络。

→ 结论：只剩一个动作需要联网（拉依赖 + 装两个组件），做完后日常编译/测试都不需要网络。

### 用户授权的一次联网构建（结果）

| 步骤 | 结果 |
| --- | --- |
| `rustup component add rustfmt clippy` | ✅ 成功 |
| `cargo fetch` | ✅ 成功（tauri 2.12.4 等进入工作区内 CARGO_HOME） |
| `cargo test -p embhub-core -p embhub-cli` | ✅ **全绿**（2 passed：`list_ports_is_callable`、`port_info_serializes`） |
| `cargo build -p embhub-app`（首次） | ❌ `icons/icon.ico` not found; required for generating a Windows Resource file during tauri-build |

### 修复动作与验证

**修复 1：缺图标。**
用 DSH 捆绑的 Python + Pillow 生成 `crates/embhub-app/icons/icon.ico`（16/32/48/64/128/256 六种尺寸），脚本落在 [`scripts/make_icon.py`](scripts/make_icon.py)。
→ 重编 **成功（exit 0，34.52 s，无需提权）**，同时证实了「依赖缓存后离线可编译」。

**修复 2：WebView2 数据目录（本轮最有价值的根因定位）。**

首次运行崩溃：`Failed to setup app: 拒绝访问。(os error 5)`，位置 `tauri-2.12.4/src/app.rs:1444`（即 `setup()` 里建窗口那一步）。

读 Tauri 源码定位到确切行——`tauri-2.12.4/src/manager/webview.rs`：

```rust
// 559-564：data_directory 为空时强制填 app_local_data_dir()
if pending.webview_attributes.data_directory.is_none() {
  match manager.path().app_local_data_dir() {   // → %LOCALAPPDATA%\dev.embhub.spike
    Ok(user_data_dir) => pending.webview_attributes.data_directory = Some(user_data_dir),
// 571-576：不存在就创建它
if let Some(user_data_dir) = &pending.webview_attributes.data_directory {
  if !user_data_dir.exists() {
    create_dir_all(user_data_dir)?;             // ← os error 5 就是这一行
```

- 对照实验：改 `LOCALAPPDATA` 环境变量**无效**——WebView2/known-folder 用 `SHGetKnownFolderPath`，**不读环境变量**；三处候选目录始终未被创建，与「卡在 `create_dir_all`」完全吻合。
- Tauri 的配置项 `dataDirectory` **只接受相对路径**（相对 `%LOCALAPPDATA%\<identifier>` 解析；绝对路径被忽略并告警，见 `tauri-utils-2.10.2/src/config.rs:417-424`），所以走配置解决不了。
- **修法**：在 `.setup()` 里用 `WebviewWindowBuilder::data_directory(<绝对路径>)` 建窗口（`tauri.conf.json` 的 `windows` 置空），数据目录默认取 exe 同级 `embhub-data/`，可用 `EMBHUB_DATA_DIR` 覆盖。
- **附带收益（不是巧合）**：这条正好满足 SPEC A8「绿色便携」——数据放在 exe 旁边、可整体拷走、不往系统盘写。产品约束与沙箱限制同向，所以这个修法不是 workaround。
- 修复后 `target/debug/embhub-data/EBWebView` **成功生成（115 项）**，WebView2 初始化通过。

### 仍未解决：GUI 在沙箱下起不来

修好数据目录后，报错推进到：

```
Failed to setup app: runtime error: failed to create webview:
WebView2 error: WindowsError(Error { code: HRESULT(0x8000FFFF), message: "灾难性故障" })
```

- 试过 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--no-sandbox --disable-gpu --disable-software-rasterizer"`：**报错一字不变**。
- 观察：`msedgewebview2.exe` 子进程**确实被拉起来了**（3 个），但 controller 创建仍失败；这些进程随后自行退出，**无残留**。
- 判断：**沙箱限制（受限令牌 / 命名管道 / 窗口站）导致 WebView2 无法完成初始化**，不是配置问题。
- **结论（尚待在沙箱外验证）**：**GUI 窗口必须在沙箱外启动**。这与「pip 沙箱下 TLS 失败」「工作区外写入被拒」属同一类环境约束。

### 验收状态（诚实记录）

| spike 判据 | 状态 | 证据 |
| --- | --- | --- |
| 工具链可编译 | ✅ 通过 | `cargo build -p embhub-app` exit 0 |
| core/cli 测试全绿 | ✅ 通过 | 2 passed |
| 静态检查（SPEC A9） | ✅ 通过 | `cargo fmt --all --check` exit 0；`cargo clippy --all-targets -- -D warnings` exit 0（首次 fmt 有 3 处差异，已 `cargo fmt --all` 修正并重编） |
| 串口枚举 | ✅ 通过 | 10 个端口（COM3–COM12），类型均为 `unknown` |
| **出窗口** | ✅ **通过** | 用户在普通终端 `cargo run -p embhub-app` 后目视确认：窗口标题正确；日志显示「发现 10 个串口：COM8, COM10, …」；点「刷新端口」产生第二条枚举记录（19:46:59 自动 + 19:49:02 手动），证明 IPC 通路（前端 invoke → Rust command → serialport）通 |
| **插拔后列表刷新** | ⏸ **用户主动延后** | 手头无 USB 设备；用户表示后续自验，有问题则重新选路线 |
| **115200 收到真实数据** | ⏸ **用户主动延后** | 同上（无数据源）。**未通过，也未被证伪** |

### 本轮的诚实补充

- 我**无法在沙箱内程序化验证窗口**，所以「出窗口」这条必须由用户在沙箱外启动后目视确认。我不把「编译通过」当作「窗口可用」。
- 用户上次拒绝提权是因为要关机；本轮明确授权了一次联网构建。**GUI 启动没有再请求提权**，改为请用户在普通终端执行——这既符合已确认的合作方式，也顺便构成一次天然对照实验（沙箱外能起来 ⇒ 沙箱就是原因）。
- **本会话的 shell 是 Windows PowerShell 5.1**（`$PSVersionTable.PSVersion = 5.1.26100.4202`，PSEdition=Desktop），`pwsh` 不在 PATH。5.1 对**无 BOM 的 `.ps1` 按 ANSI(GBK) 解码**，中文注释会被解错，实测 `iex (Get-Content .\scripts\env.ps1 -Raw)` 直接抛 `意外的标记 }`。→ `scripts/env.ps1` 已改为**纯 ASCII**（非 ASCII 字节 0 个，`Parser::ParseFile` 解析错误 0 个）。Python 脚本不受影响（Python 3 源码默认按 UTF-8 解析）。
- **修正了先前文档里的一处错误建议**：`pwsh -File .\scripts\env.ps1` 是**子进程**运行，环境变量不会留在用户终端里；正确做法是点源 `. .\scripts\env.ps1`（被执行策略拦时先 `Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass`）。README / PLAN / LOG 已同步改正。

---

## 2026-10-14 · 第 2 轮：技术栈改回 Tauri v2 + Phase 0 spike（部分完成，卡在网络前置）

### 本轮做了什么

1. 并入旁路会话产出的决策记录 [`docs/DECISION-2026-10-14-stack-tauri-v2.md`](docs/DECISION-2026-10-14-stack-tauri-v2.md)：**D1′ = Rust core + Tauri v2 + 极简 TypeScript 前端**，`docs/PLAN.md` 升到 v0.3。
2. 清理第 1 轮遗留的 `probe-tmp/` 与 `.tmp/`（带 DENY ACE，提权后删除成功）。
3. 安装 Rust 工具链（**装进工作区内**，理由见下）。
4. 建 crate 骨架并写下 spike 代码。
5. 探测环境边界：WebView2、MSVC 链接、串口枚举、沙箱约束。

### 决策记录

- **D1′ 的前提已变更**：维护者只做**路线选择与行为验收、不读代码**；目标是小型、稳定、活动部件少。理由三条（环境熵、Node 在 Tauri 是构建期依赖而非运行期依赖、编译器在验收前挡一类错）。
- **我对该决策的两点补充，已写入 PLAN**：
  1. 编译器挡的是类型/借用错误，**不能替代行为验收**。维护者不读代码，因此验收必须是**可执行脚本**（`embhub-cli` + 测试），而不是「能编译过」。
  2. 据此新增验收标准：`embhub-core` 的依赖里**不允许出现 tauri**（保证可独立测试与 CLI 化）；`embhub-cli` 必须能无头跑通「打开数据源 → 抓 N 秒 → 落盘 → 回放校验」。

### 实测结论（事实，非推断）

| 项 | 结果 |
| --- | --- |
| Rust 工具链 | **cargo 1.99.0 / rustc 1.99.0**（`stable-x86_64-pc-windows-msvc`），装在 `<ws>\.cargo`、`<ws>\.rustup` |
| MSVC 链接 | **通过**（link.exe 找到 kernel32.lib 等）→ 第 1 轮「Windows SDK 可能缺失」的担心是**误判** |
| serialport 4.10.1 | **Windows 上编译通过**（11.18 s）→ 风险 R1 的「编译不过」一半排除；维护支持缺位的风险仍在 |
| 串口枚举 | **通过 serialport-rs 枚举到 10 个端口**（COM3–COM12）。类型**全部是 `unknown`**，即当前无 USB CDC 设备，**VID/PID/序列号路径未被真实验证** |
| WebView2 Runtime | **已就位** 155.0.4283.45（注册表 `pv` 与安装目录双向确认） |
| 磁盘 | C 盘剩余 **113.92 GB** |
| 编译速度 | core+cli 首次全量 11.18 s（依赖已在本地） |
| **未验证** | Tauri app 能否编译、窗口能否打开、插拔后端口列表能否刷新、能否收到真实数据 |

### 环境约束（本轮的真正产出，比代码重要）

1. **沙箱 `workspace-write` 下工作区外写入被拒** → `RUSTUP_HOME` / `CARGO_HOME` **必须落在工作区内**。
2. **`link.exe` 使用系统 TMP（工作区外）会报 `LNK1104`** → `TMP` / `TEMP` 也必须指进工作区（`target\tmp`）。
   - 以上两条落实为 [`scripts/env.ps1`](scripts/env.ps1)。
   - **注意**：在 DSH 会话里 **dot-source 该脚本会被拦**（报 `AuthorizationManager 检查失败`，而执行策略实际是 `Unrestricted`，判断是 sandbox 层拦截脚本执行）。所以我在命令里用**内联**方式设置同样的变量；脚本本身留给用户在自己的终端使用。
3. **crates.io 的 TLS 在沙箱下失败**（`schannel: SEC_E_NO_CREDENTIALS`），提权后正常。
   - ⇒ 依赖下载进工作区内的 `CARGO_HOME` 后，**日常 `cargo build` 不需要提权**（已实测：core+cli 编译 11.18 s 无提权）。
   - ⇒ 但**任何依赖变更（新增 crate）都要重新访问索引，因此需要网络**。
4. **本轮收尾时的阻塞点**：把 `embhub-app` 加入 workspace 成员后，cargo 需要重新解析依赖索引（需网络）。我请求提权，**用户拒绝了这次提权并要求停止绕行**。因此以下命令**尚未执行**：
   - `cargo build -p embhub-app`（Tauri 能否编译 = 未知）
   - `cargo test -p embhub-core -p embhub-cli`（`serde_json` dev-dependency 缺失已修，但**未复跑**，测试是否全绿 = 未知）

### 已确认的合作方式（重要）

**联网类命令由用户在自己的终端执行，agent 不请求提权、不绕行。**
不联网的读写/编译（依赖已就位时）仍由 agent 直接做。

### 下一步（用户在自己的终端执行）

```powershell
# 1) 设置环境（必须点源；pwsh -File 是子进程，变量不会留下）
. .\scripts\env.ps1

# 2) 复跑测试（应全绿）
cargo test -p embhub-core -p embhub-cli

# 3) 编译并启动 spike
cargo run -p embhub-app
```

然后按 [`docs/PLAN.md`](docs/PLAN.md) 第 6 节 spike 判据，**由用户验收两件事**（不需要读代码）：
① 插拔串口设备后点「刷新端口」，列表是否变化；
② 选一个端口点「打开并读取」，是否收到字节数与 HEX。

- **通过** → 写 `SPEC.md`（深化五个接口），进入 Phase 1。
- **失败**（编译不过 / 累计超 1 个工作日仍出不了窗口）→ 按判据切回 Python + pywebview 路线，**架构与五个核心抽象不变**，只损失已投入时间。

### 杂项待处理

- 工作区根目录留着 `rustup-init.exe`（12.7 MB，已 gitignore），可删。
- `scripts/env.ps1` 在 DSH 会话内不可 dot-source，README 已注明替代用法。
- **git 仓库尚未初始化**（`git status` 报 not a repository）。
- 第 1 轮记录中「pip 在沙箱下无法写盘」的结论仍然成立，但 **Rust 路线下已不相关**；若 spike 失败切回 Python 路线，该约束会重新生效。

---

## 2026-10-14 · 第 1 轮：调研 + 选型 + 计划

### 本轮产出

| 文件 | 内容 |
| --- | --- |
| [`docs/research/2026-10-14-embedded-tooling-landscape.md`](docs/research/2026-10-14-embedded-tooling-landscape.md) | GitHub 同类工具与技术库调研报告（397 行） |
| [`docs/research/raw/`](docs/research/raw/) | 原始证据归档：68 个仓库的 API 字段、48 份 manifest 原文、采集脚本 |
| [`docs/PLAN.md`](docs/PLAN.md) | 实施计划 v0.2（架构 / 选型 / 8 个阶段 / 风险 / 验收） |
| `LOG.md` | 本文件 |

### 做了什么

1. **在 GitHub 上做了一手资料调研**（未使用博客/CSDN/知乎等二手来源）：
   数据取自 GitHub REST API 与 Search API、各仓库 manifest 原文、官方 registry（npm/PyPI）、厂商官网。
   采集日 2026-10-14。原始 JSON 与脚本全部归档，结论可逐条回溯。
2. **探测本机工具链**，把「哪些路线在这台机器上零摩擦」变成事实而不是猜测。
3. **合成计划**，并把技术栈从 v0.1 的 Tauri+Rust 改成 v0.2 的 Python 路线。

### 关键结论（有证据支撑）

- **「串口 + SSH + Git + 烧录」四合一没有开源对标品。**
  - Tabby（74,966★ / MIT）用 raw 文件证实内建 `tabby-serial` 与 `tabby-ssh`（`"keywords": ["tabby-builtin-plugin"]`），但 `tabby-git/package.json` 返回 **404**。
  - Serial Studio（7,237★ / GPLv3 或商业双许可）有遥测可视化解码，但无 SSH/Git。
  - ESP-IDF VSCode 扩展（1,472★ / Apache-2.0）有构建烧录 + 串口监视，但 Git 依赖宿主 VSCode。
- **最大空位是「日志 ↔ 固件指纹（commit + dirty + bin hash）↔ Git 提交」的可追溯关联**（调研 C3）。竞品在结构上做不到，因为它们的 Git 是外挂的。
- **次级空位**：多设备会话矩阵视图（C2）、可编程的解析层（C4）、统一的数据源抽象（C6）。
- 参考价值最高的三个：Serial Studio（数据流水线抽象）、Arduino IDE 2.x（外壳 + 独立 CLI 引擎的分层）、probe-rs（烧录 + RTT 日志流的现成能力）。

### 本机环境实测（2026-10-14）

| 项目 | 结果 |
| --- | --- |
| Python | 3.14.4，pip 26.0.1 |
| git | 2.53.0 |
| MSVC | VS2022 已装（`D:\study\vs2022\environment`） |
| cmake | 4.2.3 |
| 串口 | **在线 9 个**（COM3–COM12） |
| Node / npm / Rust / cargo / Go | 均未安装 |
| .NET SDK | 无可用 SDK |
| winget | 可用 |

### 决策记录

**D1（技术栈）：v0.1 推荐 Tauri v2 + Rust → v0.2 改为 Python 路线。**

- 原因：维护者只掌握 Python。Tauri 路线的五个核心抽象（`ByteSource`/`Session`/`Frame`/`LogStore`/`FirmwareFingerprint`）全在 Rust 侧、UI 在 TypeScript 侧，等于要求维护者同时依赖两种自己不掌握的语言。AI 能写出来，但出问题时无法判断是 bug 还是设计错误，也无法接手维护——这是**可维护性**问题，不是能力问题。
- 代价（如实记录）：放弃 Tauri 的体积/内存优势（安装包从约 10 MB 量级变成 150–250 MB 量级），放弃 Rust 生态的原生库集成便利。
- 保留：架构分层与五个核心抽象全部保留，它们与语言无关。

**D1b（外壳）：pywebview(WebView2) + xterm.js/uPlot，而非 PySide6/Qt。**

- 原因：本项目的难题分布是「终端渲染难、业务逻辑不难」。SSH 会话要有颜色、光标控制、全屏程序，自己写 VT100 子集是无底洞；QTermWidget 是 GPL-2.0 且需自行编译；只为终端嵌 QtWebEngine 等于背两套 Web 运行时。xterm.js 是唯一低成本解法。
- 副产品优势：前端是原生 ES module + vendor 静态文件，**全程不需要 Node/npm/构建步骤**，也不会被 electron-rebuild 之类的原生模块 ABI 问题咬到。

**D2（MVP）：只做串口 + 落盘 + 固件指纹。** 其余是增量，不许挤进 MVP。

**D3（项目名）：embhub。**

### 验证与踩坑（重要环境事实）

1. **pip 在当前 DSH sandbox 下无法写盘。**
   - 现象：`pip install/download` 报 `PermissionError: [Errno 13] Permission denied: ...\<wheel>.whl.metadata`。
   - 隔离过程：Python 自身在**同一目录写同名 `.whl.metadata` 文件、建目录、`os.replace`、`shutil.rmtree` 全部成功** → 排除权限/路径问题；`python -m venv` 的 `ensurepip` 子进程同样失败。
   - 定性：**同一条命令提权到 `danger-full-access` 后完全正常**（成功下载 pyserial 并落盘）→ 确认是 sandbox 拦截，不是 pip 或环境损坏。
   - 影响：装依赖必须提权一次，或由用户在自带终端执行。已装好的环境不影响日常开发。
2. **沙箱拒绝了删除我自己创建的 `probe-tmp/` 与 `.tmp/`。** pip 失败时留下的 `pip-build-tracker-*` 目录带 `Everyone:(DENY)(DC)` ACE，`icacls /remove:d` 与 `Remove-Item` 均被拒。**待处理**：目前仍遗留在工作区根目录，需提权删除或手动删除。
3. **接口/工具小坑**：PowerShell 的 here-string 传内联 Python 会被外层引号处理弄坏（`f"..."` 里的引号被吞）；改用独立 `.py` 文件执行即正常。
4. pywebview 依赖链：Windows 上走 EdgeChromium 后端，需 pythonnet + WebView2 Runtime。
   已核实 **pythonnet 3.1.0 起提供 `cp310.cp311.cp312.cp313.cp314` 的 wheel**（3.2.1 覆盖到 cp315）→ Python 3.14 在 wheel 层面可用。
   **但仍未真机跑通开窗**，已列为 Phase 0 的第一项验证（风险 7.2）。

### 明确未核实的事项（不要当事实用）

- pywebview / pythonnet 在 Python 3.14 上的**实际运行**（只核实了 wheel 存在）。
- libgit2 许可证（推断 GPL-2.0 with linking exception）、OpenOCD 许可证、PyInstaller 例外条款原文、QCustomPlot 许可证。
- 闭源工具（STM32CubeIDE / Ozone / MobaXterm / VOFA+）的功能细节与技术栈。
- Tauri / Electron / Wails / Avalonia / egui / iced 的体积与内存对比（官方无量化数据，调研未采用任何第三方跑分）。
- 调研报告中所有「某工具没做到 X」均为**采集范围内的未检到**，不是穷尽性断言。

### 下一步

写 SPEC.md，并等 D1（外壳方案）确认后启动 Phase 0。
