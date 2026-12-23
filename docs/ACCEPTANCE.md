# embhub 验收清单

> **这份文档给谁用**：项目维护者（你）在每轮施工后做独立验收。
> **怎么用**：第 2 节的 30 条可以一条命令跑完（`.\scripts\accept.ps1`），也可以按下面的原始命令逐条手敲——**每条都给了命令、期望输出、通过标准**，所以你不必信任脚本本身。
> **这次验收覆盖**：Phase 0 + 增量 A / B1 / B2 / C1 / C2a / C2b / F1 / F2 / G1 / G2 / H1a / H1b / H2 / H3 / H4 / H5（协议解析、离线回放与原生波形）/ H6（同口互斥、`.embproj` 便携工程与 RUNBOOK）。第 3 节是**只有你能验**的 22 条（GUI 与真实串口/SSH）。

---

## 0. 两条会误导你的操作习惯（先看这个）

1. **不要用 `| Select-Object -First N` 截断被验收命令的输出。** PowerShell 提前掐断管道会杀掉上游进程，退出码变成 `-1`，看起来像失败但其实是命令被你自己打断。这个坑我在施工中踩了三次。
2. **"收到 0 字节"不等于失败**，只代表那段时间里没有对端在发数据。要判断接收通路，必须有一个**正在发送**的对端（板子开机打印、或另一个串口程序在发）。**单纯把 TX-RX 短接做回环测不出来**——本工具只读不发。

---

## 1. 环境准备

```powershell
cd "C:\Users\24928\Documents\deepseek-harness\Integrated Tool"
```

不需要设任何环境变量：`scripts\cargo.cmd` 会自动把 `RUSTUP_HOME` / `CARGO_HOME` / `TMP` 指向工作区内（原因见 `docs/PLAN.md` 5.4）。

一条命令跑完全部自动项：

```powershell
.\scripts\accept.ps1
# 若被执行策略拦：Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass  然后重跑
```

期望结尾：`=== summary: 30 passed, 0 failed ===`，退出码 0。

---

## 2. 自动项（30 条）

### B. 构建、测试、静态检查

| ID | 原始命令 | 通过标准 | 失败长什么样 |
| --- | --- | --- | --- |
| **B1** | `.\scripts\cargo.cmd test -p embhub-core` | **119 passed; 0 failed**，退出码 0 | 数字小于 119 ⇒ 有测试被删/改名，**要追问** |
| **B2** | `.\scripts\cargo.cmd test -p embhub-cli` | **43 passed; 0 failed**，退出码 0 | 数字小于 43 ⇒ 同上 |
| **B3** | `.\scripts\cargo.cmd clippy --all-targets -- -D warnings` | 退出码 0，无 warning | 任何 warning 都会让它非零退出 |
| **B4** | `.\scripts\cargo.cmd fmt --all --check` | 退出码 0，无 diff | 会打印具体 diff |
| **B5** | `.\scripts\cargo.cmd build -p embhub-app` | 退出码 0 | GUI 被弄坏了 |
| **B6** | `.\scripts\cargo.cmd test -p embhub-app` | **36 passed; 0 failed**（含布局、指纹、不碰仓库等永久闸门） | 适配层测试被删/改坏 |
| **B7** | `node crates\embhub-app\ui\layout.test.js` | **40 项通过 / 0 失败**，退出码 0（布局求解器是纯函数，无需浏览器） | 求解器被改坏；若提示找不到 node，用 DSH 捆绑运行时里的 node |

> ⚠️ **跑验收前请确认没有正在进行的施工**：工作区是共享的，若有人正在改文件，可能得到**瞬时假 FAIL**（我实测遇到过一次：同一秒内 B6 报 30 passed / 1 failed，几秒后重跑 31 passed）。**最终验收必须在工作区静默时跑**；若出现 FAIL，先重跑一次再判断。

### A. 零丢失闭环（不需要硬件）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **A1** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- selftest --bytes 67108864` | 退出码 0，输出含 `magic=EMBHLOG`；程序内部断言**注入 == 落盘 == 回放读回**且逐字节一致，不一致就非零退出 |
| **A2** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- selftest --bytes 67108864 --repo . --bin docs\SPEC.md` | 退出码 0，会话头显示 `版本=2`，并打印 `✓ 指纹逐字段比对：会话头读回 == 采集值（8/8 字段）` |

> A2 是"日志 ↔ 固件指纹"这条差异化能力的端到端证据：采集指纹 → 写进会话头 → **从磁盘读回** → 逐字段比对。

### C. 流式管线与背压（SPEC 4.3）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **C1** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- stream --bytes 67108864 --consume fast` | 退出码 0；`batches_dropped : 0` |
| **C2** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- stream --bytes 67108864 --consume stalled` | 退出码 0；`batches_dropped` **> 0**（显示确实在丢），**且**结尾打印 `✓ 落盘零丢失` |
| **C3** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- stream --bytes 67108864 --consume stalled --display-capacity 0` | 退出码 0；`batches_emitted : 0`、`display_bytes_dropped : 67108864`（**显示 100% 丢弃**），**而 `logged_bytes` 仍等于 67108864** |

> **C3 是这一轮最关键的证据**：显示路径一个字节都没送达，落盘路径零丢失。这直接证明"显示"和"落盘"是两条独立路径，而不是共用一条会互相拖累的队列。
> 附加自洽检查：C2 里 `display_bytes_emitted + display_bytes_dropped` 必须等于 67108864。

### D. 固件指纹（与外部实现交叉校验）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **D1** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- fingerprint --repo . --bin docs\SPEC.md`，再用 `Get-FileHash docs\SPEC.md -Algorithm SHA256` | 两个 SHA-256 **逐字符相同**（脚本会自动比对） |
| **D2** | 同上一条的输出 | `commit` 是完整 **40 位十六进制**（与 `git rev-parse HEAD` 一致） |
| **D3** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- list` | 退出码 0，列出串口（本机 10 个） |

> D1 的重要性：SHA-256 是自己实现的（沙箱无网络、不许拉 crate），自实现最容易"错一点点但仍输出 64 位 hex"。**拿 Windows 的实现当参照**才能证明它是对的。

### E. 范围与依赖漂移

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **E1** | `git diff --quiet -- Cargo.lock` | 退出码 0（**Cargo.lock 完全未变** ⇒ 零新增 crate） |
| **E2** | 检查 `crates\embhub-core\Cargo.toml` 是否含 `tauri` | **不含**（分层铁律：core 不得依赖 UI 层） |

### F. 发送能力（不需要硬件）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **F1** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- loopback --bytes 1000000` | 退出码 0；`written == read_back == logged == replay == reference == 1000000` 且逐字节一致 |
| **F2** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- send --port NOPE --data hex:AA55` | **退出码非 0**（且不 panic），原因点明端口打不开 |
| **F3** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- send --port NOPE --data hex:` | **退出码非 0**：空数据必须在碰端口**之前**就被拒 |

### H. Git 只读溯源（H3，不需要人工点 GUI）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **H1** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- git state --repo . --json` | 退出码 0，JSON 中含完整 40 位 hex 的 `"head"` |
| **H2** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- git log --repo . --limit 5 --json` | 退出码 0，返回非空提交数组 |
| **H3** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- git diff --repo . --rev HEAD --json` | 退出码 0，返回含 `"hash"` 与 `"diff"` 的 JSON |

### S. SSH / SFTP 工具链与参数防御（H4，不需要目标主机）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **S1** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- ssh check --json` | 退出码 0，`"ssh_available": true` |
| **S2** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- ssh exec --host -bad --cmd uname` | **退出码非 0**，参数注入在调用 `ssh` 前被拒 |
| **S3** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- ssh upload --host 127.0.0.1 --local no-such-fw.bin --remote /tmp/fw.bin` | **退出码非 0**，缺失本地文件在调用 `scp` 前被拒 |

### P. 协议解析与离线回放（H5）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **P1** | `.\scripts\cargo.cmd test -p embhub-core realtime_and_replay_produce_byte_identical_frames` | 退出码 0，实时 `parse_chunks` 与离线 `replay_and_parse` 产出的 `Frame` 逐字段一致（SPEC A4） |
| **P2** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- replay --root . --session s1 --parser fixed_length` | **退出码非 0**，缺少必需的 `--frame-len` 等非法参数在解析前即被拒 |

### J. 便携工程与同口互斥（H6）

| ID | 原始命令 | 通过标准 |
| --- | --- | --- |
| **J1** | `.\scripts\cargo.cmd test -p embhub-core port_lease_prevents_concurrent_double_claim` | 退出码 0，`PortLease` 在 Win32/大小写/前缀归一化后明确拒绝同物理端口二次打开 |
| **J2** | `.\scripts\cargo.cmd run --quiet -p embhub-cli -- project validate --file no-such-project.embproj` | **退出码非 0**，缺失或损坏的 `.embproj` 文件明确报出 I/O 或 Schema 校验错误 |

> F1 是"**能发**"这条能力在没有硬件时的端到端证明：合成源提供回环写句柄，写进去的字节被同一个源读回、落盘、再回放，四方一致且逐字节相同。
> **F 组只证明"发送链路正确"，不证明"能发给真实设备"**——真机发送见 G5。

---

## 3. 只有你能验的 22 条（需要人眼 / 需要硬件）

**为什么不由我验**：DSH 沙箱内 WebView2 创建必失败（`HRESULT(0x8000FFFF)`），所以窗口、点击、真实串口收发这一段**没人点过**——我只验到了"能编译 + 接线名字全对（命令集/事件名/元素 id 双向核对）+ 适配层 16 个单测"。剩下的必须你来。

启动：

```powershell
cd "C:\Users\24928\Documents\deepseek-harness\Integrated Tool"
.\scripts\cargo.cmd run -p embhub-app
```

| ID | 操作 | 通过标准 | 失败时怎么办 |
| --- | --- | --- | --- |
| **G1** | 启动后看窗口 | 窗口打开，端口下拉框被填充（本机应看到 10 个口） | 记录窗口标题/报错原文，贴给我 |
| **G2** | 插上 / 拔掉一个 USB 串口设备，点「刷新端口」 | 端口数量跟着变（插上 10 → 11，拔掉回 10） | 贴出刷新前后的端口列表 |
| **G3** | 选你的板子那个口、波特率 115200，点「打开」 | 状态变为"运行中"，按钮可点状态随之变化（打开变灰、关闭可点） | 界面会显示**具体原因**（不在端口列表 / 可能被占用 / 一个都没有）——把它贴给我 |
| **G4** | 接收区：切「文本/HEX」、点「清空」、开关「自动滚动」 | 三种操作都立即生效；板子发文本时文本视图可读，切 HEX 后看到十六进制 | 贴出你看到的内容与我描述不符之处 |
| **G5** | 发送区选 **HEX**，填 `AA5501FF`，追加选 **无**，点「发送」 | 板子回一行 `PONG fw=2.0.0 t=...ms`（见 [`docs/test/PROTOCOL.md`](test/PROTOCOL.md)） | 这是**真机发送**的唯一验证。若不回，先确认接线与板子已上电（LED 亮） |
| **G6** | 看 RX / TX 计数 | TX 与你发送的字节数一致（上面那帧是 **4 字节**）；RX 与板子实际发出的字节数一致 | 报出入数字，我按协议算给你核对 |
| **G7** | 让板子持续发（如发 `AA5508 0A00 1000 FF` 触发 BURST，或开心跳 `AA5507 E803 FF`） | 界面有「显示丢弃」计数且能看到它变化；**同时 RX 计数继续增长、不丢** | 若 RX 停了但板子在发，那是真 bug，贴出计数 |
| **G8** | **串口参数**：打开会话前，把 数据位/校验位/停止位/流控 四个选择器改一改（例如 7 数据位 + Even 校验），打开会话 | 打开后这四个选择器**变为禁用**，状态行显示**实际生效的帧格式**；若选到非法组合（如 5 数据位 + 2 停止位），界面**原样显示 core 给出的具体冲突原因**，而不是"打开失败" | 这是四项参数**唯一**的真机验证机会。注意：**停止位下拉里没有 1.5**（底层不支持，故意不给） |
| **G9** | **时间戳**：接收区打开「显示时间戳」开关 | 每条显示内容前出现 `[HH:MM:SS.mmm]`；**关掉再打开，已显示内容不丢失、不重复**；时间与挂钟**对得上**（可对比你按下板子 KEY 的真实时刻） | 若时间戳明显偏移（比如差了几分钟），说明用的是近似换算——**那是真 bug，请贴给我**（正确实现基于会话创建点的精确对应） |
| **G10** | **定时发送**：选 HEX、填 `AA5501FF`、设间隔 500ms、点「开始定时」 | 板子约每 500ms 回一行 `PONG`；TX 计数按帧长增长。**三点必须验**：① 点「停止」后**不再发**（TX 计数停住）；② 直接**关闭会话**时定时发送**自动结束**且不再发；③ 间隔填 `0` 会被拒绝并提示 | ①② 若做不到，就是"关掉界面还在偷偷发"级别的 bug，请立刻告诉我 |
| **G11** | **布局（回归）**：让接收区灌入大量内容（开心跳或发 `AA5508 FF7F 1000 FF` 触发长 BURST） | ① 发送区与「事件与错误」区**位置不动、始终可见且能点到**（接收区自己滚动）；② 把窗口**缩到约 800×600** 仍满足①；③ 发一条**超长 HEX**（几百字节）时，只有接收区出现横向滚动，**整页不被撑宽** | 若下方区域又被挤出去/点不到，请把窗口尺寸与现象告诉我。这条是 **t17 修的缺陷的回归验收** |
| **G12** | **不填仓库路径**，直接打开一个会话 | 打开**之前**参数区就有「**本会话日志将不包含固件指纹**」的提示；打开**之后**状态行显示「未采集（原因: …）」 | 若界面一声不吭就开了会话，那是**静默产生无指纹日志**，请告诉我（这是本轮的核心修复点） |
| **G13** | 填**仓库路径**（你的固件仓库根）与可选 **bin 文件**（如仓库内的 `docs\SPEC.md`），再打开一个会话 | 状态行显示 **40 位 commit**、`dirty`、`bin_hash`；字段取不到时显示 **core 给的具体原因**，而不是"采集失败" | 贴出界面显示的内容，我用 `git rev-parse HEAD` 与 `Get-FileHash` 跟你对账 |
| **G14** | 点「日志列表（含指纹）」 | 历史会话都在（时间 / 来源配置 / 字节数 / 指纹摘要）；坏会话显示 ⚠ 与原因；`skipped` 条目也列出；每项能**复制 commit**；填不存在的目录显示「没有会话」+ 根目录问题而**不报错** | 若列表挤动了下方区域，属 t17 回归；若某会话指纹显示为"已采集"但明显不对，贴给我 |
| **G15** | **新版布局（区域模型）**：在普通浏览器里跑页内 harness<br>`& 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe' 'file:///C:/Users/24928/Documents/deepseek-harness/Integrated%20Tool/crates/embhub-app/ui/index.html?selftest=1'`<br>（或打开 app 后点参数区的「跑布局自检」按钮） | 页面顶部显示 **PASS**，并给出摘要与**真实视口尺寸**；它枚举 **36 个布局状态（9 尺寸 × 4 可见性组合）+ 14 个交互动作 = 50 个状态**，逐状态检查：可见区域两两不相交、内容不越出区域盒子、**轨道数 == 可见 grid item 数**、9 个关键控件 `elementFromPoint` 命中自己、每区 ≥ 最小值、`#app` 自身无横向溢出；交互动作另查 `pair-isolation` / `reopen-failed` / `guard-failed` | 若显示 **FAIL**，点「复制 JSON」贴给我（含 `failures[]` 最小复现）。**另外请看 `skippedChecks`**：只应出现 `page-h-scroll` 与 `control-covered` 两类跳过，且每条都带真实视口尺寸作原因——**若出现别的跳过项，那是有规则被"洗白"了，请告诉我** |
| **G16** | **手动验区域交互**：① 把每条分隔条**拖到极限**（往左/往右、往上/往下都试）；② **逐个关掉区域**，再从参数区的「区域」块**重新勾上**；③ **双击分隔条**恢复默认比例；④ 拖完关完**刷新页面** | ① 到极限就**停住**（不会把邻居压没、不会溢出）；② 关掉的一定能重新打开；③ 双击后该容器回到默认比例；④ 刷新后**布局与关之前一致**（持久化了）。任何时候区域都**不重叠**、下方区域都可见可点 | 若某条分隔条拖没了邻居、或关掉的区域再也打不开，请立刻告诉我。**「最后一个可见区域」应该关不掉**并给出原因——这是刻意设计，不是 bug |
| **G17** | **功能区切换（H2）**：① 重启 app，看左侧是否有「串口助手 / SSH / Git」三项、当前项是否高亮、能否点击切换；② **开真实串口跑一段数据 → 切到 SSH → 切回串口助手**；③ 关掉 app 再开 | ① 三项都在、切换后右侧换成对应视图（SSH/Git 只写「尚未实现」，不该有任何"看着能用"的按钮）；② **接收区内容、RX/TX 计数、事件日志一字不少、不重复，会话没有中断**（这是本轮的核心；harness 的注入只能证明 JS 缓冲路径，**证明不了真实串口会话存活**）；③ 重开回到**上次选中的功能**，且各功能的布局各自保留 | 若切换后内容变少/重复/会话掉线，**请立刻告诉我**（那等于丢数据）。另外：SSH/Git 里如果发现任何"点了没反应"的控件，也请指出——契约明令禁止假控件 |
| **G18** | **启动失败必须可见（t33 新增）**：① 正常启动应**没有**页顶红条；②（可选、建议试一次）把 `crates\embhub-app\ui\index.html` 里任意一处启动代码改坏（例如把 `bootStep("buildView.serial", …)` 的函数名写错），重新 `cargo run -p embhub-app`；③ 按 **F9**（或点红条里的「跑布局自检」按钮） | ① 正常时无红条、控制台无 `Cannot access … before initialization`；② **页顶出现红条并写明错误原文/堆栈**（而不是像以前那样"界面看起来还行、其实整段初始化没跑"）；**单步失败不应带崩其余步骤**；③ **F9 能拉起布局自检并给出 PASS/FAIL**——它**不依赖那段可能出错初始化**，所以在布局损坏时也能用 | 试完请把红条文字贴给我。**改坏的代码记得改回来**（或用 `git diff` 确认已还原）。若正常启动就出现红条，请立刻告诉我 |
| **G19** | **Git 只读溯源功能区（H3）**：① 切到左侧「Git」，填入本仓库或固件仓库路径点「刷新状态与日志」；② 按 commit 前缀 / `bin_hash` / 状态下拉过滤日志；③ 点某条关联会话或右侧提交历史查看 diff；④ 从串口参数区指纹或「日志列表」浮层点「在 Git 中看 Diff」；⑤ 切回串口助手 | ① 显示分支 / 40 位 HEAD / clean 或 dirty 及变更列表，无任何写仓库操作；② 过滤结果与统计数量准确；③ 提交历史显示「关联 N 条日志」徽章，diff 正常高亮且不撑宽页面；④ 能直接跳入 Git 视图并定位该 commit 的 diff；⑤ 切回串口助手后原有接收内容与会话状态完整保留 | 若出现报错、布局挤压、或查看 diff 后仓库 HEAD/工作区发生变化，请立刻贴给我 |
| **G20** | **SSH / SFTP 功能区（H4）**：① 切到左侧「SSH」，确认顶部显示本机 OpenSSH 就绪；② 填写你的 Linux 板子/编译机 host、user、私钥并点「保存配置」，重启后看下拉列表仍在；③ 勾选「输出写入 v2 日志」，填本地仓库/bin 路径后点「测试连通性」或执行 `dmesg \| tail -n 30`；④ 点状态栏「在 Git 中看日志」；⑤ 用 SFTP 上传一个测试文件再下载回本地 | ① OpenSSH 版本可见；② 配置便携保存、重开不丢；③ 命令执行正常显示 stdout/stderr，返回会话 id；④ Git 视图可查到该次 SSH 会话及其绑定的固件指纹；⑤ 上传下载均成功并显示字节数，切回串口不中断串口会话 | 若找不到密钥、host key 拒绝或输出挤压下方 SFTP 区域，请把界面提示与布局现象贴给我 |
| **G21** | **实时解析、离线回放与原生波形（H5）**：① 在串口接收区点「实时解析 / 波形」，发几条 `TICK 1 temp=25.4C` 或十六进制帧；② 关掉串口会话后点「日志列表」或 Git 会话列表里的「回放 / 波形」；③ 切解析器与校验和，勾选「仅异常帧」或输入关键字过滤，并点「导出」选 CSV/TXT/BIN | ① 浮层实时提取数值通道并在 `<canvas>` 绘制波形，切换图例不丢帧；② 离线回放显示固件指纹、时长与 ok/err 汇总，帧内容与实时解析一致；③ 搜索过滤、仅看异常帧与导出 CSV/TXT/BIN 均能正常写盘并显示路径与字节数 | 若实时切解析器报错不明确、波形缩放溢出画布或导出路径未提示成功，请贴出截图或状态文本 |
| **G22** | **`.embproj` 便携工程（H6）**：在参数区底部填写路径或留空点「保存工程」，更改波特率/仓库/SSH 配置后再点「加载工程」 | 状态栏提示保存路径（默认 `embhub-data/default.embproj`）；加载后串口参数、Git 仓库、解析器与 SSH 配置列表自动回填；串口运行中加载工程不破坏已打开的端口参数 | 若保存后重新加载参数未同步、或报非法配置字段错误，请把 `.embproj` 文件内容贴给我 |

> **G3 与 G5 的前提是对端真的在工作**。你之前那次"收不到数据"最终查出来是**板子供电不足**（USB-TTL 只给 TX/RX/GND 时电流不够，板子起不来）——先确认板子上电（LED 亮）。
> **发送请只发给你的板子**：本机 COM3–COM12 多是蓝牙虚拟口，往未知设备写字节可能有真实副作用（复位设备、进 bootloader 等），我们不碰。
> **G8 是本轮唯一无法由我验证的真机项**：四项参数是否真的改变了硬件通信行为，本机没有第二个串口对端，且我们不向未知设备写入。所以它只能靠你用板子试。
> **G11 有个更快的验法**（不用接板子）：实现者交付了一个自检页，CSS 与界面逐字一致（我已核对：统一换行后 4630 == 4630 字符完全相同）。在普通 shell 里跑
> ```powershell
> start "" "target\tmp\gui-layout-selfcheck.html"
> ```
> 页面顶部会浮出 PASS/FAIL 报告：它自己灌入约 512 KiB 内容，然后量「灌入前后发送区/事件区矩形是否变化」「关键控件的 `elementFromPoint` 是否命中自己（能抓重叠遮挡）」「整页有无多余滚动条」「接收区自己是否在滚」。缩到 800×600 刷新即复验小窗口。
> ⚠️ 沙箱内**连 headless Edge 都跑不了**：Chromium 的 mojo IPC 需要命名管道，被沙箱拒绝（`拒绝访问 (0x5)`）——这是我在沙箱里实测到的原文，不是我猜的。
> **G13 有个不靠肉眼的验法**：用新构建打开一个带仓库的会话后，跑
> ```powershell
> .\scripts\cargo.cmd run --quiet -p embhub-cli -- sessions --root target\debug\embhub-data\sessions
> ```
> 新会话那一行应该显示 **带空格的** `serial:COMxx@115200 8N1 无流控`（此前是粘在一起的 `1152008N1`），并且指纹不再是「未采集」而是 commit/dirty/bin_hash。**这把界面上的两处关键改动变成了可机读的证据。**

---

## 4. 已知限制（避免误判为失败）

1. **真机发送是唯一没有被自动验证的一环**。实现者正确地**拒绝向本机未知串口设备写入**（硬件副作用），因此 `send` 的成功路径由「回环端到端（经 Session）」+「记录型 sink 单测（确切字节与 flush 次数）」覆盖。真机发送请用 G5 验证。
2. **本机 10 个 COM 口大多是假的**：注册表显示 `COM3–COM12` 全是 `\Device\BthModem*`（蓝牙调制解调器），真实串口设备只有你插上的那个。所以 `list_ports()` 把它们报成 `type=unknown` 是**正确的**，不是 bug。
3. **`chip` / `probe_id` 显示「取不到」是设计如此**：它们依赖调试器（probe-rs），属 Phase 7；当前会明确打印原因而不是留空。
4. **界面只保留最近 256 KiB 的显示内容**：高流量下旧内容会滚掉。**只影响上屏**，落盘与 RX/TX 计数不受影响（界面里有明示）。
5. **`target\tmp` 下有一些 0 字节残留目录**（测试与独立校验留下的），已被 `.gitignore` 覆盖，`cargo clean` 可清。
6. **尚未启动的能力**（属 Phase 7 硬件烧录调试集成）：编排 `probe-rs` / `openocd` / `esptool` 完成真实 `chip` / `probe_id` 采集与一键烧录。


---

## 5. 我没有验证或做不到的部分（诚实清单）

- **我无法验证 GUI**：DSH 沙箱内 WebView2 起不来（`HRESULT(0x8000FFFF)`），所以 G1–G7 只能由你在沙箱外的终端确认。界面部分我验到的只是「能编译 + 命令/事件/元素 id 接线对称 + 适配层 8 个单测（含用真回环会话跑事件泵）」。
- **真机发送未验证**：实现者正确拒绝向本机未知串口设备（COM3–COM12 多为蓝牙虚拟口）写入——那可能有真实副作用。`send` 的成功路径由 F1（回环端到端）+ 记录型 sink 单测覆盖；**发给真实设备只有 G5 能证明**。
- **未独立复现**：某条失败路径（把 `TMP` 指向普通文件使会话目录不可建 → 期望 exit 1）。我复现的是"坏参数 → exit 1"。
- **未采集真实 `chip` / `probe_id`**（Phase 7）。
- **未做 Phase 7 硬件烧录器集成**（`probe-rs` / `openocd`）。
- 本次构建与测试全部在同一台 Windows 主机验证，Linux / macOS 跨平台真机未实测。

---

## 6. 什么情况下应该推翻我的结论

我把"能证伪我"的点列出来，方便你攻击：

| 如果你看到… | 那么被推翻的是 |
| --- | --- |
| C3 里 `logged_bytes` **小于** 67108864 | 「显示可丢、落盘不可丢」不成立 ⇒ **增量 C1 的结论作废** |
| C2 里 `display_bytes_emitted + display_bytes_dropped ≠ 67108864` | 背压记账不自洽 ⇒ C1 存疑 |
| D1 两个哈希**不一致** | 自实现 SHA-256 有问题 ⇒ **增量 B1 的结论作废** |
| B1/B2/B6 的 passed 数**少于** 119 / 43 / 36 | 有测试被删除或改名 ⇒ 要求我给出差集说明 |
| E1 非空 | 引入了新 crate（沙箱下本不该发生） |
| E2 里出现 tauri | 分层铁律被破坏 |
| A2 会话头版本**不是** 2 | 日志格式升级没生效 ⇒ B2 存疑 |
| **G3 打不开会话**（板子已上电、口选对，仍失败） | 适配层有问题 ⇒ **增量 C2b 的「接线正确」结论作废** |
| **G5 发了 `AA5501FF` 板子不回**，而用别的串口助手发同样帧能回 | 我们的发送路径有问题 ⇒ **增量 C2a 的真机适用性作废** |
| **G6 的 TX 计数与你实际发送的字节数不符** | 发送记账有误 |
| **G7 里板子在持续发但 RX 计数停住** | 落盘或读取路径丢数据 ⇒ 最严重，直接推翻 C1/C2b |

---

## 7. 每轮施工的标准动作（约定）

1. captain 定契约（objective / acceptance / verify / inScope / outOfScope / nonGoals）；
2. 成员实现，交付时必须给出**实际命令与真实输出**，"已完成"三个字不算交付；
3. **captain 亲自复跑全部 verify**，并额外做成员未声称的独立验证（外部实现交叉校验、字节级解析、对抗性参数）；
4. 成员主动上报自己的证据边界（哪些分支只有单测覆盖、哪些没端到端复现）；
5. captain 建评审任务并**由非实现者给出裁决**（评审者不得是实现者）；
6. 更新 `LOG.md`（本轮记录与决策原因）、`README.md`（现状与能力）；设计变更同步 `docs/SPEC.md`。
