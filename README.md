# Easy Deploy for OpenIDEA

`easy-deploy-openidea` 是 IntelliJ 插件 [easy-deploy](https://github.com/lin2j/easy-deploy)（`lin2j/easy-deploy`）在 OpenIDEA 插件平台上的功能对等实现。它沿用原版的使用流程与配置模型：维护主机 → 编写可复用命令 → 配置上传条目（文件 / 目录 / 正则 + 排除后缀）→ 组织部署分组或在 IDE 的“运行/调试配置”中编排（Before launch 例如 Maven 清理打包 → 上传 → 重启命令）→ 一键（可并行）部署，并提供 SFTP 传输面板、Arthas 远程热更新、加密导入导出与清理配置。

插件主体是 Rust 编译的 WebAssembly 组件（WASI p2，OpenIDEA Plugin API 1.25，`engines.openidea = "^1.21"`），右侧面板是一个纯本地静态 Web 视图；SSH / SFTP / SCP 全部调用**系统 OpenSSH 客户端**完成；密码默认只保存在当前会话内存里，Windows 上可选择由 DPAPI 加密后保存在插件存储中（“记住密码”）。

- 源码仓库：<https://github.com/moyisuosheng/easy-deploy-openidea>（MIT）
- 插件市场：OpenIDEA 社区插件注册表 [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins)，插件 id `moyisuosheng.easy-deploy`
- 许可：标准 MIT 协议（见 [LICENSE](LICENSE)；如果“MIT NC”指附加非商业限制的变体，那不属于开源协议，无法通过插件市场的开源许可要求，因此保持标准 MIT）

**English summary.** Easy Deploy brings the workflow of the IntelliJ plugin [lin2j/easy-deploy](https://github.com/lin2j/easy-deploy) to OpenIDEA: SSH host book (password / key / jump hosts), reusable commands, upload profiles (SFTP/SCP, regex entries, exclude suffixes, pre/post commands), parallel deploy groups, an SFTP panel, encrypted config import/export, Arthas hot reload and native Run configurations with Before-launch tasks. It is a Rust WebAssembly component (OpenIDEA Plugin API 1.25) with a static local web panel, drives the system OpenSSH client, and stores passwords in session memory only (optionally DPAPI-encrypted on Windows). Released under the MIT licence; see [§3.4](#34-权限capabilities) for why each optional `process:`, `net:` and `fs.read:` capability is requested.

---

## 1. 功能对照

| easy-deploy（IntelliJ） | 本插件 | 说明 |
| --- | --- | --- |
| 主机增删改查、搜索、标签 | 主机页 | 支持密码 / 私钥认证、跳板代理（可多级）、标签、描述、成功退出码、搜索与标签筛选 |
| 添加 / 编辑 / 删除 / 共享命令 | 命令弹窗 | 每台主机可维护本机命令并勾选“共享”；执行形式 `cd 工作目录; 内容`，支持流式输出、取消、复制命令行 |
| 上传文件 / 目录、过滤 | 上传配置弹窗 | `path` 与 `path::1`（正则）条目、目录递归上传、`*.log;*.iml` 后缀排除、前置/后置命令、前置 / 后置工作目录开关（`preUseUploadPath` / `postUseUploadPath`）、常用标记 |
| 部署服务、并行部署 | 部署分组 + 任务控制台 | 分组内多主机多配置，顺序或并行（并行度 1–6），失败策略、进度、流式日志、取消、详情 |
| 上传进度条 | 日志文本进度条 + 任务行百分比 | 大文件（≥ 1 MiB）单独成步并轮询远端大小，日志打印 `[########------------] 42% · 18.0 MB / 43.2 MB · 6.0 MB/s · app.jar`，任务行百分比按字节推进；小文件分批上传，每批起止各打印一条进度条；失败 / 取消保留当前进度 |
| 打开终端 | 主机操作 / 工具栏 | 通过 IDE 终端会话执行系统 `ssh`，可指定远端起始目录；已保存密码 / 私钥口令时（Windows）自动输入凭据，否则在终端中手输 |
| SFTP 传输面板 | SFTP 页 | 远端 / 本地双窗格：上传、下载、新建目录、重命名、删除、改权限、当前目录开终端、最近路径历史 |
| 密钥登录、跳板机 | 主机认证方式 + 代理链 | `ProxyJump` 生成；密码 / 私钥口令在 Windows 上通过 OpenSSH 内置 askpass 自动输入（无需 sshpass），也可用 sshpass；可选“记住密码”（Windows DPAPI 加密保存） |
| Run/Debug Configuration（Deploy profile 表格、并行上传、Before launch） | **Easy Deploy 运行配置**（`runConfigTypes`）+ 部署分组 | 在 IDE 的 运行/调试配置 中新增 Easy Deploy 类型：Deploy profile 表格（Active/Server/Profile/Local/Remote/Command）、Allow parallel upload、IDE 内置 Before launch（Run Maven Goal / Run Gradle Task / Run Shell Command / Build Project 等）；Run 时启动部署任务并把日志与退出码输出到 Run 控制台。部署分组仍用于面板内一键部署，并可通过“存为运行配置”转为运行配置 |
| 插件设置 | 设置页（14 项） | 传输方式、连接、界面、导入导出四组，键名与 `settings.schema.json` 一致 |
| 导出 / 导入 / 清理配置 | 顶栏导入 / 导出 / 清理 | AES-128-CBC 加密 JSON，字段对齐原版 `ConfigImportExport`；清理需输入确认短语 `Clean All Configuration` |
| Arthas 热更新 | 热更新页 | 下载/上传/初始化 Arthas 工具包 → `jps` 进程列表 → Attach → 搜索编译产物 class → `retransform` 热更新 |
| 中英文 i18n | 内置文案 + `locales/zh-CN.json` | 面板文案为简体中文，清单中的命令 / 设置项标题通过语言包翻译 |

---

## 2. 目录结构

```
easy-deploy-openidea/
├─ .github/workflows/ci.yml   CI：单元测试、wasm 构建、前端语法检查、打包
├─ .gitignore / .gitattributes
├─ Cargo.toml                 插件 crate（cdylib + rlib，edition 2024）
├─ Cargo.lock
├─ plugin.toml                OpenIDEA 清单：能力、设置、视图、命令、菜单、运行配置类型
├─ settings.schema.json       设置项 schema（IDE 设置页渲染用）
├─ icons/                     插件与命令图标（SVG，currentColor）
├─ locales/zh-CN.json         设置项 / 命令标题的中文语言包
├─ web/                       Web 视图（无外部 CDN、无网络请求）
│  ├─ index.html
│  ├─ style.css               基于 --openidea-* 变量的跟随主题样式
│  ├─ app.js                  面板逻辑（约 2800 行，原生 JS）
│  ├─ runconfig.html          运行/调试配置表单页（[[contributes.runConfigTypes]]，使用 openidea.runConfig）
│  ├─ runconfig.css           运行配置表单样式（跟随 IDE 主题变量）
│  └─ runconfig.js            运行配置表单逻辑：Deploy profile 表格 + 选择上传配置对话框 + 并行开关
├─ src/
│  ├─ lib.rs                  插件入口：Plugin / Views、Web 消息分发、SFTP 操作、导入导出、界面状态
│  ├─ engine.rs               任务引擎：部署/上传/命令步骤编排、长任务轮询、日志与通知、上传进度条与远端大小探针
│  ├─ hotreload.rs            Arthas 下载（流式分片）、上传解压、jps/attach/retransform、class 搜索
│  ├─ model.rs                配置模型：SshServer / Command / UploadProfile（含前置、后置工作目录开关）/ DeployGroup / 导入导出
│  ├─ runconfig.rs            Easy Deploy 运行配置：表单数据解析、prepareCommand 启动任务、等待脚本（Run 控制台回显日志）
│  ├─ store.rs                持久化（storage 键）、设置读取与钳制、内存会话密钥
│  ├─ vault.rs                “记住密码”：Windows DPAPI 加密保存 / 解密（PowerShell ProtectedData，CurrentUser）
│  ├─ ssh_args.rs             把主机/代理链/认证/用途拼成 ssh、sftp、scp 命令及参数（sshpass / 内置 askpass）
│  ├─ sftp.rs                 SFTP 批处理脚本生成、ls / 进度探针大小解析、远端路径工具
│  ├─ filter.rs               排除后缀（ExtExcludeFilter）与整名正则（RegexFileFilter）
│  ├─ crypto.rs               AES-128-CBC（SHA-1 截断密钥 + 固定 IV），与原版 EncryptionUtil 一致
│  ├─ localfs.rs              fs.read 范围之外的本机目录访问（Windows：经 PowerShell 读取元数据 / 目录列表 / 递归遍历 / 盘符）
│  └─ localpath.rs            Windows / POSIX 路径处理、shell 引号、时间格式化（wasm 下 std::path 为 POSIX 语义）
├─ scripts/pack.py            无 CLI 时的打包脚本：生成未签名 .oiplugin（布局同官方 pack）
├─ LICENSE                    MIT 许可证
├─ vendor/openidea-plugin/    OpenIDEA Rust SDK 副本（与 IDE 0.1.62 的 SDK 一致，离线可构建）
└─ dist/
   └─ plugin.wasm             构建产物（v1.5.11，清单 `wasm` 字段指向此处，1,285,750 字节）
```

发布用的签名插件包 `moyisuosheng.easy-deploy-1.5.11.oiplugin` 作为 GitHub Release 附件发布（`dist/*.oiplugin` 不入库，可随时用 `scripts/pack.py` 或 `openidea-plugin pack` 重新生成）。

---

## 3. 环境要求与安装

### 3.1 运行环境

- 已安装 OpenIDEA（支持插件 API 1.21+，本插件按 1.25 SDK 构建）。
- `PATH` 中可找到系统 OpenSSH 客户端：`ssh`、`sftp`、`scp`。
  - Windows 10/11 可在“可选功能”中安装 OpenSSH 客户端（通常位于 `C:\Windows\System32\OpenSSH`）。
  - Linux / macOS 一般自带。
- 可选：`sshpass`（Linux / macOS 上优先使用）。**Windows 上不需要 sshpass**：插件使用 OpenSSH 自带的 `SSH_ASKPASS` 机制自动输入密码 / 密钥口令（见 4.1）。
- 可选（仅 Windows）：Windows PowerShell（`powershell.exe`，Windows 10/11 自带）与 `process:powershell` 权限，用于：① “记住密码”的 DPAPI 加解密；② 读取 `fs.read` 声明范围之外的本地目录（例如被重定向到其他盘的“下载”文件夹）；③ 运行配置（Run/Debug Configurations）在 Run 控制台等待部署任务并实时回显日志。非 Windows 上运行配置改用可选的 `process:sh` 权限。
- 远端（仅 Arthas 热更新需要）：`java`、`jps`、`curl`、`awk`、`bash`，以及 `unzip` 或 JDK 自带的 `jar` 之一用于解压工具包。

### 3.2 安装

**从插件市场安装（推荐）**

插件以 id `moyisuosheng.easy-deploy` 提交到 OpenIDEA 社区插件注册表（[l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins)）；注册表 PR 合并后（每小时同步一次索引）即可在 IDE 内直接安装：

1. 打开 OpenIDEA，按 `Ctrl+Alt+S` 打开 **设置 → 插件**，切到 **Available / 市场** 页（IDE 每天自动刷新一次市场索引）。
2. 搜索 **Easy Deploy**，点安装并审核权限：必需权限 `storage`、`project.read` 默认保留；按需勾选可选权限 `process:ssh`、`process:sftp`、`process:scp`、`process:sshpass`、`process:powershell`（Windows：记住密码 / 任意本地目录浏览 / 运行配置）、`process:sh`（仅非 Windows，运行配置用）、`clipboard`、`net:arthas.aliyun.com`、`net:maven.aliyun.com`、`fs.read:~`（单个权限，覆盖用户目录下的桌面 / 文档 / 下载等），然后点 **Allow**。

**从插件包文件安装（本地 / 离线）**

GitHub Release 为 v1.5.11 提供签名包 `moyisuosheng.easy-deploy-1.5.11.oiplugin`（发布者 `moyisuosheng` 的 Ed25519 签名，用于市场索引与正式分发）。OpenIDEA 从磁盘安装签名包时会校验发布者是否已登记在市场索引中；若发布者尚未在索引中会报 `refusing moyisuosheng.easy-deploy: unknown publisher "moyisuosheng"`。需要本地离线测试未签名包时，可按 3.3 节方式 A 自行生成（`moyisuosheng.easy-deploy-1.5.11-unsigned.oiplugin`，没有 `SIGNATURE.json`，安装页会显示“未签名 / unsigned”警告，确认继续即可）。

安装步骤：

1. 打开 OpenIDEA，按 `Ctrl+Alt+S` 打开 **设置 → 插件**。
2. 点插件页右上角的齿轮菜单 → **从插件包文件安装…**（Install Plugin from Package File…），选择要安装的 `.oiplugin` 文件（官方签名包，或按 3.3 节方式 A 自行生成的未签名包）。
3. 安装页会列出全部能力与签名信息；官方签名包显示发布者 `moyisuosheng`，未签名包显示“未签名 / unsigned”警告，确认继续即可。
4. 确认权限后安装（授权项同上面的市场安装说明）。
5. 市场审核合并后，建议改为从市场安装/更新（若当前装的是未签名包，切换到签名包时 IDE 会要求确认发布者变更；或等下一个版本发布后更新）。

打开面板：右侧栏的 **Easy Deploy** 工具窗口（`header = none`，面板自带顶栏），或在命令面板（`Ctrl+Shift+A`）执行 `Easy Deploy: Open Panel` / `Easy Deploy: Add Host` / `Easy Deploy: Deploy Default Group`。若没看到面板，在 设置 → 插件 里重载插件或重启 IDE。

面板禁用了 webview 默认的右键菜单（右击不再弹出 返回 / 刷新 / 另存为 / 打印 / 更多工具），需要复制内容请用面板自带的复制按钮（如“复制日志”“复制地址”）。

说明：

- 当前版本 **v1.5.11**（混合认证代理链密码隔离）：代理链同时包含密码认证主机与私钥认证主机时，不再自动填充共享密码（askpass 与 sshpass 两条路径都禁用）：`-J` 的跳板连接与目标共用同一个 askpass 辅助脚本 / sshpass 伪终端，跳板机的密码可能被另一跳（例如被拒后回退到密码认证的私钥主机）的密码提示接收，反之亦然；非交互任务直接报 `password_proxy_unavailable`（提示在交互式终端手动输入，或让链上各跳使用同一种认证方式），交互式终端仍正常打开但由用户手动输入全部凭据。交互式终端中只要链上还有未缓存密码的密码主机，也不再使用 sshpass（或 askpass）做部分注入。直连主机、全部密码认证且使用同一密码的代理链、全部私钥的代理链行为不变。上一版 v1.5.10（凭据安全加固 + 任务标签关闭）：① 编辑主机时修改 IP / 端口 / 用户名后再点“测试连接”，不会复用原主机已保存 / 缓存的密码或私钥口令，只使用表单中新输入的凭据（密码认证未填新密码时会提示重新输入）；② 私钥口令自动填充仅用于直连主机，并强制仅公钥认证（`PreferredAuthentications=publickey`、`PasswordAuthentication=no`、`KbdInteractiveAuthentication=no`，同时用 `ProxyCommand=none` / `ProxyJump=none` 阻止 ssh_config 引入额外跳转），避免密钥被拒后 OpenSSH 回退到远端密码 / 键盘交互提示而把本机私钥口令发往服务器；经过代理链时不自动填充私钥口令（`passphrase_proxy_unavailable`），请在交互式终端手动输入或改用 ssh-agent；③ 底部任务区已完成（成功 / 失败 / 已取消）的任务标签右侧显示 × 关闭按钮：点击关闭该任务标签并从引擎（`close-job`）与面板缓存中释放该任务的日志，关闭当前任务时自动切到相邻任务标签（没有任务时切到“操作日志”）；运行中的任务不显示关闭按钮；“操作日志”标签常驻不可关闭；“清除”按钮保留为一键清除全部已完成任务。上一版 v1.5.9（终端自动登录已保存密码）：打开已保存密码 / 私钥口令的主机终端时，Windows 上通过内置 askpass（`SSH_ASKPASS` + `SSH_ASKPASS_REQUIRE=force`）自动输入凭据，无需手动输入；未保存凭据、非 Windows，或代理链中存在未保存密码的密码主机时，仍在终端中提示手动输入。上一版 v1.5.8（面板、SFTP 与部署体验）：① 禁用面板 webview 右键菜单（右击不再弹出 返回 / 刷新 / 另存为 / 打印 菜单）；② SFTP 不再自动连接远端：进入 SFTP 页 / 切换主机 / 刷新都不再发起连接，工具栏拆为「连接（连接后变断开）」与独立的「⟳ 刷新」，未连接时远端窗格提示先连接；③ SFTP 远端窗格参照 OpenIDEA“远程主机”工具窗口实现树形交互：目录前有 16px SVG 箭头（`▸/▾`），点击箭头或双击目录原地展开/折叠并懒加载子目录（缓存；折叠时同时折叠全部后代）；条目按“目录优先 + 名称”排序、按层级缩进、无权限/大小列，使用与 IDE 类似的 16px SVG 类型图标（文件夹 / 配置 / JSON / 脚本 / 文本 / 压缩包 / 代码 / Java / 图片）；工具栏有「折叠全部」，刷新会重载根目录和所有已展开目录并保留展开状态与仍存在的选中项；支持 `Shift+点击` 区间多选、`Ctrl/Cmd+点击` 切换多选、`↑/↓`、`Home/End`、`←/→`、`Enter` 键盘导航；路径栏顺序为 上级 `↑`、主目录 `~`、路径输入框、转到；本地窗格改为与远端窗格完全一致的树形样式与交互（同样的路径栏 / 工具栏 / 树行，点击箭头或双击目录原地展开/折叠并懒加载，支持 `Ctrl/Cmd`、`Shift` 多选与键盘导航；磁盘根以树行展示，双击盘符进入该磁盘根，`~` 解析为用户主目录）；远端 / 本地之间改为单一分隔条比例布局：默认 50/50 平分并填满 SFTP 区域，拖动按比例分配高度（每窗格至少 120px，随容器自适应），双击复位 50/50，支持 `↑/↓`/`Home` 键盘调整，比例持久化到 `sftpSplitRatio`；底部任务窗口顶部新增拖拽把手可手动调整高度（双击复位、`↑/↓` 键盘微调，持久化到 `consoleHeight`）；修复文件夹与文件行高不一致的问题（占位箭头曾误用 `.empty` 类命中空状态样式，现统一为 24px 行高）；任意层级的选中项都可下载 / 删除 / 重命名 / 权限；单击仅选中、双击远端文件下载；在 SFTP 中 Ctrl+点击多选文件时保留窗格滚动位置，不再每次点击都跳回顶部（v1.5.6 起恢复双击进入目录）；④ 修复 Windows OpenSSH `sftp` 远端目录显示为空的问题：其 `ls -la` 输出权限位用 `*` 掩码（`drwx******`）且名字带当前目录前缀（`./name`、`/tmp/name`），解析器现在兼容掩码与路径前缀；⑤ 编辑主机弹窗右侧新增「测试连接」，用当前表单值（含未保存修改）测试且不落盘；⑥ 部署分组可配置本机“启动前任务”（`preTasks`，每行一条命令，部署前在本机按顺序执行，失败则中止并跳过全部目标；Windows 用 PowerShell，其他系统用 `sh`）；⑦ `Finished at:` 改为按本机时区输出（面板 / 运行配置页上报时区偏移，未上报时回退 UTC）；⑧ 运行/调试配置表单跟随 IDE 界面语言（中文 / 英文，`host::locale()`）；⑨ 移除右下角“Easy Deploy”状态栏按钮（原仅用于打开面板与显示运行中数量，与右侧栏工具窗口按钮重复）；⑩ 部署页不再展示部署分组，改为只展示插件登记的 Easy Deploy 运行配置（`easy-deploy-run`）：工具栏提供「＋ 新建运行配置」（在 IDE 中创建空配置、登记并打开编辑）与「运行配置…」，卡片展示名称、来源、并行/串行、条目明细，支持「在 IDE 中打开…」与「移除记录」（仅删登记记录不删 IDE 配置）；SDK 没有枚举已保存运行配置的接口，IDE 中手动新建且从未运行过的配置不会出现在列表，可在 IDE 运行一次后由运行快照自动登记（登记后通过视图消息推送到面板即时刷新）；旧版部署分组数据与 `deploy-default` / `deploy-group` 命令仍保留可用；⑪ 热更新本地工具包状态文案改为“已缓存（约 17 MB，N 个临时分片，上传时自动合并）”；⑫ 标签系统改为 GitHub Labels 风格：① 主机支持多标签（配置字段 `tags` 数组替代原 `tag`），主机卡片、部署 / 运行配置卡片、任务目标行、导入预览与运行配置表单都显示该主机的全部彩色标签；主机卡片第一行固定为“地址（过长省略）+ 代理徽章 + 右侧认证徽章（密码 / 密钥）”，标签独占第二行整行宽度（放不下折叠为 +N），认证徽章位置与卡片高度不再随标签长短漂移；② 主机编辑弹窗使用「单行标签栏 + 全量选择面板」：已选标签以单行彩色 chip 展示（带移除按钮，超长名称省略，放不下的折叠为 +N 并始终给输入框留位置），字段高度固定为一行；点击输入框或 +N 展开限高可滚动面板，列出全部真实标签（彩色圆点 + 勾选 + 完整名称换行展示），不提供“无标签”选项，全部取消即回到无标签；支持输入筛选与回车创建新标签，支持 ↑/↓/Enter/Escape/Backspace 与点击外部关闭；新主机默认无标签，标签库为空时面板显示创建提示；悬停已选 chip 用气泡换行展示全部已选标签；③ 标签颜色保存在 `tagColors`（标签 → `#rrggbb`），“管理标签”每个标签带取色器、新增标签提供 12 色预设调色板与自定义取色器，颜色随导出 / 导入保留；④ “管理标签”支持内联重命名（✎，Enter 保存 / Esc 取消；改为已存在标签名会被拒绝并提示），删除标签会把它从所有主机上移除；⑤ 没有标签的主机显示灰色“无标签”，界面语言为中文时显示“无标签”、其他语言显示“Untagged”（主机卡片、筛选、编辑下拉、管理标签行、部署卡片、任务行、导入预览、SFTP 远端窗格标题栏与运行配置表单均同步），主机筛选改为自定义标签筛选下拉（固定 156px 宽触发按钮：彩色圆点 + 当前标签名省略 + 数量 + ▾；点击展开限宽 300px、限高 260px 的可滚动面板，完整标签名换行显示、选中打勾，含“全部标签 (N)”与“无标签 (N)”行，支持 ↑/↓/Enter/Esc 与点击外部关闭；不再用原生 select，超长标签不会撑宽工具栏或触发横向滚动）；⑥ 不再有内置 `Default` 标签：出厂状态与“清理全部配置”后标签库为空，旧配置不做迁移；⑦ SFTP 页的主机选择框与“连接 / 断开”按钮移入远端窗格顶部的主机栏（去掉顶部工具栏及“主机”文字），标签展示区位于主机下拉框与连接按钮之间；主机下拉框与标签区默认按 85/15 固定百分比分配（主机选择框 85%、标签区 15%，每侧拖动下限 90px），可拖动两者之间的竖向分隔条调整（双击恢复默认 85/15，聚焦后 ←/→ 微调，Home 复位，连接 / 断开按钮宽度固定、不参与分配，比例保存为 `sftpHostRatio`），主机下拉选项不再重复标签文字；标签按可用宽度动态折叠，不设最高展示数量（放得下的全部显示，放不下的折叠为 +N 徽标，正常间距不叠层遮挡），悬停气泡换行展示该主机全部彩色标签；主机卡片、部署 / 运行配置卡片、任务行、导入预览、SFTP 主机栏、管理标签与运行配置表单中的标签一律单行显示，超长名称以省略号截断以保持行高固定（仅悬停气泡与主机编辑选择面板换行展示完整文本）。此前版本的关键变化保持不变：v1.5.4 修复进度条不显示的根因（日志行 `ln progress` 与任务列表 `.progress` CSS class 冲突，样式限定到 `.target-row .progress`，进度条用纯 ASCII `#`/`-`）；v1.5.2 关闭 SSH / SFTP / SCP 本地命令（选项）注入漏洞（主机身份校验 + `--` 选项终止符 + scp 相对路径 `./` 前缀）；v1.5.1 移除主工具栏“部署默认分组”；v1.5.0 把 `useUploadPath` 移回上传配置并拆分为前置 / 后置两个独立开关（`preUseUploadPath` / `postUseUploadPath`，兼容旧字段并迁移），去掉主工具栏重复的“打开面板”图标。建议在 **审核权限** 中确认 `process:powershell` 已勾选（启动前任务与运行配置等待脚本、Windows 目录访问、DPAPI 凭据需要；SSH/SFTP/SCP 需要 `process:ssh` / `process:sftp` / `process:scp`）。
- **插件 id 说明**：插件市场要求插件 id 以发布者前缀开头，因此 id 为 `moyisuosheng.easy-deploy`。早期本地开发时使用过无前缀 id `easy-deploy` 的未签名包；两者是不同插件，存储、授权互不影响（不会自动迁移旧配置），如仍装有旧开发包建议先卸载再安装本包。
- 官方签名包由 `openidea-plugin pack --key … --publisher moyisuosheng` 生成并写入 `SIGNATURE.json`（Ed25519，签名内容为插件 id、版本与文件摘要），并通过 `openidea-plugin check` 校验；这与 OpenIDEA 0.1.62 的打包规则（`crates/ide-extension/src/package.rs`）一致。插件 SDK（`vendor/openidea-plugin`）与 IDE 0.1.62 源码中的 `sdk/rust/openidea-plugin` 一致（API 1.25.0）。

### 3.3 自己重新编译并打包

**方式 A：不装 CLI（本机可直接执行）**

```bash
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/easy_deploy_openidea.wasm dist/plugin.wasm
python scripts/pack.py --out dist/moyisuosheng.easy-deploy-1.5.11-unsigned.oiplugin
```

产出未签名的 `dist/moyisuosheng.easy-deploy-1.5.11-unsigned.oiplugin`（不指定 `--out` 时默认文件名不带 `-unsigned`，会与签名包同名，注意不要覆盖正式签名包）。`scripts/pack.py` 会读取 `plugin.toml`，自动收集 `wasm`、`settings.schema.json`、`icons/`、`web/` 整个目录（含视图与 `runConfigTypes` 的页面及其同目录脚本 / 样式）、`locales/*.json`、`README.md`、`LICENSE`，按路径排序写成 Deflate zip（`--out` 可指定其他输出文件）。每次改了代码或静态文件，重新执行上面四步，再在 IDE 里用“从插件包文件安装…”选择新包覆盖安装即可（同 id 同版本会替换已安装版本）。

**方式 B：官方 `openidea-plugin` CLI（推荐）**

Linux x64 可直接从 OpenIDEA Release 获取 `openidea-plugin-linux-x86_64.gz`（无需自己编译），也可以从源码安装：

```bash
rustup target add wasm32-wasip2
cargo install --locked --git https://github.com/l0ng-ai/openidea ide-host --bin openidea-plugin --tag v0.1.62

openidea-plugin build                                         # cargo 编译 wasm + 复制到 dist/plugin.wasm + check
openidea-plugin pack . --out dist/moyisuosheng.easy-deploy-1.5.11-unsigned.oiplugin   # 先 check，再输出未签名包
openidea-plugin check dist/moyisuosheng.easy-deploy-1.5.11-unsigned.oiplugin           # 可选：按安装时的方式解包校验插件包
```

- `--tag v0.1.62` 用于对齐本机 IDE 版本（不写则取 `main` 分支最新版）；若本机没有 MSVC/完整构建环境（或不在 Linux 上），用方式 A 即可。
- `openidea-plugin pack` 不带 `--key/--publisher` 时生成的就是未签名包；`--out` 决定输出位置（默认是当前目录的 `<id>-<version>.oiplugin`）。
- 开发调试可以用 `openidea-plugin link`：把当前目录登记为开发插件（写入 `%APPDATA%\ai.l0ng.openidea\plugins\links.json`），在 设置 → 插件 的 *Linked for development* 中审核权限后即可加载；之后改代码只需 `openidea-plugin build`（或方式 A 的前三步）并在插件详情点 **Reload from disk**，不必反复装包。`openidea-plugin links` 查看已登记目录，`openidea-plugin unlink` 取消。
- 改完 `plugin.toml` 或 `dist/plugin.wasm` 后若用 `link` 方式，直接重载即可；用安装包方式则需要重新 `pack` 并再次安装。

**方式 C：带发布者签名的正式包（发布用）**

本次发布包使用发布者 `moyisuosheng` 的 Ed25519 密钥签名：

```bash
openidea-plugin keygen ~/.openidea-keys/moyisuosheng.key   # 仅首次；私钥文件务必保存在仓库之外并做好备份
openidea-plugin build
openidea-plugin pack . --key ~/.openidea-keys/moyisuosheng.key --publisher moyisuosheng \
  --out dist/moyisuosheng.easy-deploy-1.5.11.oiplugin
openidea-plugin check dist/moyisuosheng.easy-deploy-1.5.11.oiplugin
```

签名要求插件 `id` 以 `<publisher>.` 开头（本仓库为 `moyisuosheng.easy-deploy`）。私钥文件（`*.key`）已在 `.gitignore` 中排除，请勿提交或泄露；一旦丢失将无法为已安装用户提供免确认的更新（需要通过注册表的 `endorsements` 轮换密钥）。发布流程见 [§8.1 插件注册表](#81-发布到-openidea-插件注册表)。

### 3.4 权限（Capabilities）

`plugin.toml` 声明的能力如下，安装 / 首次启用时 IDE 会逐项展示并询问：

| 能力 | 级别 | 用途 |
| --- | --- | --- |
| `storage` | 必需 | 保存主机、命令、上传配置、部署分组、界面偏好、热更新工具位置 |
| `project.read` | 必需 | 读取项目文件索引：按相对路径上传构建产物、查找已编译 class、本地窗格回退浏览 |
| `process:ssh` | 可选 | 执行远程命令、前置/后置命令、连接测试、热更新、交互式终端 |
| `process:sftp` | 可选 | SFTP 模式下的上传（批处理脚本）、远程目录浏览、下载、权限/重命名等；大文件上传时另起一次性 `sftp ls -l` 探针读取远端文件大小以更新进度条 |
| `process:scp` | 可选 | SCP 模式上传，以及无法枚举本地目录时回退为 `scp -r` 整目录上传 |
| `process:sshpass` | 可选 | 当本机有 sshpass 时，用 `SSHPASS` 环境变量把**会话内存中的密码**传给 ssh/sftp/scp（Windows 没有也可用，插件会改用内置 askpass） |
| `process:powershell` | 可选（仅 Windows） | ① 勾选“记住密码 / 私钥口令”时调用 Windows PowerShell 的 DPAPI（`ProtectedData`，`CurrentUser`）加密 / 解密凭据；② 浏览或上传 `fs.read` 范围之外的本地目录（如被重定向到 `D:\Downloads` 的“下载”文件夹）时，用 PowerShell 读取目录列表、文件元数据、递归文件列表与盘符，并在本地窗格中把 `~` 解析为用户主目录的绝对路径；③ Easy Deploy 运行配置执行时运行等待脚本，把部署日志实时输出到 Run 控制台并返回任务退出码 |
| `process:sh` | 可选（仅非 Windows） | Easy Deploy 运行配置在 Run 控制台等待部署任务并回显日志时，调用系统 `sh` 运行等待脚本（Windows 改用 `process:powershell`） |
| `clipboard` | 可选 | “复制”按钮（地址、命令、日志） |
| `net:arthas.aliyun.com` | 可选 | 下载 Arthas 工具包（官方地址 `https://arthas.aliyun.com/download/latest_version?mirror=aliyun`） |
| `net:maven.aliyun.com` | 可选 | 跟随 302 重定向从阿里云 Maven 镜像下载 `arthas-packaging-*.zip` |
| `fs.read:~` | 可选 | **一个权限覆盖整个用户目录**（`~`，含桌面、文档、下载等）供 SFTP 本地窗格与其他本地读取使用；在权限页只显示一项，不再分别列出 `~/Desktop`、`~/Downloads`、`~/Documents`。`~` 固定为用户目录，不跟随 Windows 文件夹重定向（例如“下载”被移到 `D:\Downloads` 时由 `process:powershell` 回退覆盖） |

说明：

- 能力全部可以在授权对话框里拒绝；缺少某项时对应功能会返回带中文说明的错误（例如跳过 `process:ssh` 后无法执行远程命令），其他功能不受影响。
- 读写插件私有目录（`host::fs::plugin_dir()`，用于暂存 Arthas 分片与内置 askpass 辅助脚本 `easydeploy-askpass.cmd`）不需要额外授权。辅助脚本只回显子进程环境变量，不含任何密码。
- OpenIDEA 的 `fs.read` 能力必须带具体路径，**没有**“读取项目外任意文件”的无路径权限，也不能在运行时对任意路径申请授权；`~/...` 只会按用户目录（Windows 上是 `C:\Users\<你>`）展开。为了减少权限项，v1.3.0 把原来的 `fs.read:~/Desktop`、`fs.read:~/Downloads`、`fs.read:~/Documents` 合并为**单个 `fs.read:~`**：权限页只出现一项“读取项目外 ~ 下的文件”，覆盖整个用户目录（桌面、文档、下载等都在其中）。
- 代价是授权范围比原来的三个子目录更大（包含用户目录下的其他文件）；如果你更希望最小授权，可以把 `plugin.toml` 中的 `fs.read:~` 换回具体目录（例如 `fs.read:~/Desktop` 等）后重新打包安装。`~` 仍不覆盖被重定向到其他盘的文件夹（例如 `D:\Downloads`），这些路径由 `process:powershell` 回退覆盖。
- 因此本地路径分三种情况：
  1. **当前项目内**：走 `project.read`，无需额外授权；
  2. **上传配置中直接填写的普通文件条目**：即使路径在 `fs.read` 范围之外（且未授予 `process:powershell`）也能上传——只有规划阶段要做元数据检查，真正读取文件的是 `sftp`/`scp` 子进程；插件会把路径直接交给 `sftp`/`scp` 并记一条警告；
  3. **SFTP 本地窗格浏览任意目录、上传项目外目录、正则条目匹配**：Windows 上授予 `process:powershell` 后自动回退到 PowerShell 读取目录（`localfs.rs`，路径只通过环境变量传递，脚本固定）；未授予时只能浏览 `fs.read` 覆盖的路径，或按上面的说明在 `plugin.toml` 追加具体目录后重新打包。

---

## 4. 使用指南（对应 easy-deploy 流程）

### 4.1 主机（Hosts）

“＋ 主机”打开编辑器：描述、IP / 主机名、端口（默认 22）、用户名、标签（GitHub Labels 风格的多标签：每台主机可同时选择多个标签；标签字段固定单行高度，已选标签以单行彩色 chip 展示并可逐个移除，超长名称省略、放不下的折叠为 +N（悬停已选 chips 用气泡换行展示全部已选标签）；点击字段或 +N 展开限高可滚动面板，列出全部真实标签（彩色圆点 + 勾选 + 完整名称换行显示，没有“无标签”选项，全部取消即回到无标签）；输入新名称回车即可创建并选中；新主机默认无标签，标签库为空时面板显示创建提示。标签可在“管理标签”中新增、改色、删除与内联重命名（✎，Enter 保存 / Esc 取消；重命名不能与已有标签同名）；每个标签带取色器，新增时可从 12 色预设调色板选择或自定义颜色；所有标签都可以删除，删除后该标签会从所有主机上移除；没有标签的主机显示灰色“无标签”（英文界面为 Untagged），可按“无标签”筛选；“无标签 / Untagged”为系统保留名称，不能用作真实标签名）、认证方式、代理（`ProxyJump`，可选其他主机，支持链式但会检测循环；自定义代理主机选择器：触发按钮与下拉选项都显示 `用户名@地址:端口` + 该主机的单行彩色标签组（放不下折叠 +N，悬停气泡展示全部标签），面板限高滚动，支持 ↑/↓/Esc 与点击外部关闭，选择结果保存在隐藏输入 `#he-proxy` 并随保存提交；选项不再用浏览器原生 `title` 黑框重复整串标签，仅当地址被截断时地址自身才显示 `title`，标签完整内容由主题气泡展示）、命令成功退出码（默认 0：SSH 退出码等于该值才算成功；填写其他值时只有等于该值的退出码视为成功，其余均视为失败）。编辑器底部与“取消 / 保存”同排还有“测试连接”按钮：按**当前表单里填的值**（包括尚未保存的 IP / 端口 / 用户名 / 密码或口令）直接发起一次 SSH 探测（`echo EasyDeploy-connected`），不落盘；成功后提示延迟（ms），失败显示原因。修改 IP / 端口 / 用户名后，测试连接不会复用原主机已保存 / 缓存的密码或口令，只使用表单里重新输入的凭据（密码认证未填新密码时会提示重新输入）。

- **密码认证**：密码输入框在保存时提交，默认只保存在当前会话内存（`SessionSecrets`），不写入 `storage` 或配置文件。自动执行按以下顺序选择认证辅助方式：
  1. 本机有 `sshpass` 且授予了 `process:sshpass`：使用 `sshpass -e`（`SSHPASS` 环境变量，密码不出现在命令行）；
  2. 否则在 Windows 上：使用 **OpenSSH 内置 askpass**——插件在私有目录生成 `easydeploy-askpass.cmd`，为 `ssh`/`sftp`/`scp` 子进程设置环境变量 `SSH_ASKPASS=<辅助脚本>`、`SSH_ASKPASS_REQUIRE=force`、`EASYDEPLOY_ASKPASS_SECRET=<密码>`；辅助脚本只回显该环境变量，密码仅在子进程环境里，不落盘、不进命令行；打开交互式终端时同样使用该 askpass 自动输入已保存的密码（未保存密码时终端照常提示手输）；
  3. 都没有（例如没有 sshpass 的 Linux/macOS）：自动任务返回 `auth` 错误，面板引导改用私钥或打开交互式终端手动输入密码。
  - 标签页右侧徽标会显示 `sshpass 可用`、`askpass 可用` 或 `未检测到 sshpass`。
- **记住密码（可选，仅 Windows）**：主机编辑器中有“记住密码 / 私钥口令（Windows DPAPI 加密保存）”复选框（需授予 `process:powershell`）。勾选并输入密码（或私钥口令）后：
  - 明文只通过子进程环境变量传给 PowerShell，经 Windows DPAPI（`ProtectedData.Protect`，`CurrentUser` 作用域）加密为密文后存入插件 `storage`（键 `easydeploy.secrets.v1`），磁盘与导出文件中都没有明文；
  - 之后重开插件 / 重启 IDE，首次使用该主机时自动用 DPAPI 解密到会话内存；解密失败只记日志并按“未输入密码”处理，仍可手动输入；
  - 取消勾选并保存、点击密码旁的“清除”、修改主机的 IP / 端口 / 用户名、删除主机或清理全部配置，都会删除已保存的密文（与原版按 `user@ip:port` 绑定密码的行为一致）；
  - 已保存的密文**不会**随“导出配置”导出，也不会被导入。没有 `process:powershell` 权限或非 Windows 时，该复选框不显示。
- **私钥认证**：私钥文件路径（可点“浏览”）+ 可选口令。无口令密钥全自动；有口令时仅在直连主机（无代理链）上自动输入口令——有 `sshpass` 时用 `sshpass -P passphrase -e`，否则在 Windows 上用内置 askpass（含打开终端时）；自动填充口令时强制仅公钥认证（`PreferredAuthentications=publickey`、`PasswordAuthentication=no`、`KbdInteractiveAuthentication=no`，并禁用 ssh_config 的 `ProxyCommand` / `ProxyJump`），确保密钥被拒后不会回退到远端密码 / 键盘交互提示而把本机口令发往服务器。经过代理链时不自动填充私钥口令（跳板连接不继承 `-o` 选项且共享同一个 askpass，无法按跳隔离），请在交互式终端手动输入或改用 `ssh-agent`；其他系统也需在终端手动输入口令。
- 主机卡片支持：上传、命令、终端、SFTP、更多（编辑 / 测试连接 / 复制地址 / 删除）。双击行为由设置 `doubleClickAction` 决定（默认打开 SFTP）。
- 一台主机同时只能有一个密码；纯密码代理链中多台密码主机需要使用同一密码（不同密码报 `multiple_passwords`）。**混合认证代理链**（密码主机 + 私钥主机）不会自动填充密码：`-J` 的跳板连接与目标共享同一个 askpass 辅助脚本 / sshpass 伪终端，共享密码可能被另一跳的密码提示接收（例如私钥被拒后回退到密码认证），非交互任务会明确报错 `password_proxy_unavailable`，请改用交互式终端手动输入，或让链上各跳使用同一种认证方式；交互式终端中只要有密码主机未缓存密码，也不会做部分注入，全部由用户手动输入。

### 4.2 命令（Commands）

每台主机可创建多条命令：标题、工作目录（必填）、Shell 内容、是否共享给其他主机。执行时按原版规则拼成：

```
cd <工作目录>; <内容>
```

执行在目标主机上通过 `ssh` 完成，输出实时回流到任务控制台；成功与否以 `exitCode == successCommandExitCode` 判定。共享命令会出现在其他主机的命令面板里，可查看所属主机、复制、编辑（仅所属主机）、删除。

- **工作目录**：命令始终以 `cd 工作目录; 命令内容` 的形式在目标主机上执行，命令本身不区分“本地 / 远程”。如果希望某条命令作为上传配置的前置 / 后置命令时改用本次上传的远端目录作为工作目录，请到**上传配置**编辑弹窗中勾选对应开关（前置、后置各一个，见 §4.3）。
- **旧配置兼容**：原版 easy-deploy 与 v1.2.0 之前上传配置上的 `useUploadPath`、v1.3.0–v1.4.0 命令上的 `Command.useUploadPath` 仍然生效，并作为新开关的默认值；在 v1.5.0 的上传配置弹窗里保存后会按预填状态写入 `preUseUploadPath` / `postUseUploadPath`，之后由这两个新开关决定（旧命令字段保留但不再影响已保存的新配置）。

### 4.3 上传配置（Upload Profiles）

在主机卡片的“上传”对话框或部署分组中维护：

| 字段 | 说明 |
| --- | --- |
| 配置名称 | 必填 |
| 远端目录 Location | 必填，上传目标根目录 |
| 要上传的本地文件 / 目录 | 每行一个条目，保存为 `file` 字段（`\n` 分隔）。支持 `path` 和 `path::1` 两种形式 |
| 排除的文件后缀 | 以 `;` 分隔，如 `*.log;*.iml;*.tmp`；比较时去掉 `*`、`.` 后取文件名最后一个 `.` 之后的后缀，**大小写敏感**（与原版一致） |
| 前置命令 | 可选取本主机的命令；上传前同步执行，退出码不等于成功退出码则中止本次上传 |
| 前置命令工作目录 `preUseUploadPath` | 勾选后，前置命令忽略自身的工作目录，改用本配置的远端目录（Location）执行（`cd 远端目录; 命令内容`）；未选择前置命令时开关不可用 |
| 后置命令 | 上传全部成功后执行；前置与后置都未选时，兼容原版的旧字段 `commandId` |
| 后置命令工作目录 `postUseUploadPath` | 勾选后，后置命令（含兼容旧字段 `commandId` 对应的后置命令）忽略自身工作目录，改用本配置的远端目录（Location） |
| 旧版 `useUploadPath` | 兼容字段：原版 / v1.2.0 之前的上传配置级开关，以及 v1.3.0–v1.4.0 的命令级 `Command.useUploadPath`。仍生效并作为新开关的默认值；重新保存上传配置时迁移为上面两个开关 |
| 常用标记 `isSelected` | 在列表中高亮显示 |

条目解析规则（与 `CommandUtil.executeUpload` 对齐）：

- **普通路径**：绝对路径（`/opt/app.jar`、`D:\build\app.jar`）、`~/` 开头路径（交给远端/本地 shell 展开规则处理本地路径），或相对于当前项目根目录的路径。
- **文件**：上传到 `location/文件名`。
- **目录**：递归上传到 `location/目录名`，并自动创建远端不存在的各级目录。
- **正则条目 `path::1`**：`path` 的父目录作为来源目录，末尾文件名部分作为 Java 风格整名正则（等价 `Pattern.matches`，即整串匹配），对父目录下的**直接子文件**逐个匹配；命中的文件按原相对路径放到 `location` 下，**不会**自动创建远端同名目录。原本“上传父目录”的日志会标记 `regex: true`。
- **排除后缀**只作用于普通文件条目及其目录递归产生的文件；正则条目按原版逻辑只做正则过滤。
- 上传协议由设置 `transferMode` 决定：SFTP（默认，批处理脚本，上传前对不存在的目标执行 `-mkdir`，逐级建目录）或 SCP（先 `mkdir -p`，再按远端父目录分组执行 `scp`，目录递归 `-r`）。
- **本地路径不在 `fs.read` 声明范围内时**（例如 `D:\Downloads\XTerminal-5.12.66-win-x64-installer.exe`）：
  - 普通文件条目：即使没有 `process:powershell`，也会把路径直接交给 `sftp`（`put`）或 `scp` 读取并上传（`sftp`/`scp` 子进程以当前用户身份运行，不受 `fs.read` 限制）；日志会提示“无法预读本地信息（缺少 fs.read），将路径直接交给 SFTP 作为文件读取并上传”。
  - 已授予 `process:powershell`（Windows）：规划阶段通过 PowerShell 获取文件 / 目录元数据，普通文件、目录递归与后缀排除、SFTP / SCP 两种模式都按正常流程执行。
  - 正则条目 `path::1` 需要枚举父目录内容：Windows 上依赖 `process:powershell`（或父目录在 `fs.read` 范围内）；否则会失败并给出提示。
  - 目录能否递归枚举失败时的旧回退（`scp -r` / `put -r` 整目录、不应用排除规则）仍保留，作为最后兜底。

### 4.4 部署页（Deploy）与旧版部署分组

v1.5.5 起“部署”页**只展示插件登记的 Easy Deploy 运行配置**（`easy-deploy-run`）卡片（数据与操作见 §4.10「部署页的运行配置列表」），不再展示部署分组：

- 工具栏：「＋ 新建运行配置」调用 `new-runconfig`——在 IDE 中创建一个空的 Easy Deploy 运行配置（`deployProfiles=[]`、`parallelExec=0`），登记到列表并打开「运行/调试配置」对话框定位编辑；「运行配置…」打开 IDE 的运行/调试配置对话框。
- 每张卡片：名称、`Easy Deploy 运行配置` 徽标、来源（`由分组创建` / `最近运行同步`）、并行或串行、条目数、条目明细（`●/○ 上传配置 → user@ip`）与「在 IDE 中打开…」「移除记录」。
- 页面底部说明：运行配置由 IDE 的「运行/调试配置」编辑与执行（「启动前（Before launch）」由 IDE 在点运行时先执行）；手动新建且从未运行过的配置不会出现在列表中。

原**部署分组**为旧版功能：`DeployGroup` 模型（含 `preTasks` 本机启动前任务）、导入导出、配置存储，以及 `deploy-default` / `deploy-group` 命令仍保留并可用（可在工具菜单、项目树 / 编辑器右键菜单或快捷键触发已保存的分组；默认分组取 `active` 的分组或第一个分组），但部署页不再显示分组列表、新建/编辑入口；此前保存的分组继续保留在配置中。分组执行引擎的行为与之前一致：

运行分组时：

- 若配置了启动前任务：先在**本机**按顺序执行这些命令（Windows 通过 PowerShell，其他系统通过 `sh`，需要 `process:powershell` / `process:sh` 权限），任务里会出现一个“启动前任务（本机）”目标显示每条命令的输出与退出码；全部成功后才开始上传，任一命令失败则中止并把所有上传目标标记为“已跳过”。旧配置没有 `preTasks` 字段时默认空列表。
- 只执行启用的条目；条目引用的主机或配置已被删除时生成失败目标并给出原因。
- **顺序模式**：逐个条目执行“前置命令 → 上传 → 后置命令”；任一目标失败或取消后，后续尚未开始的目标标记为“已跳过”。
- **并行模式**：同时最多执行 `parallelism` 个目标（设置项，1–6），某个目标失败不影响其他目标。
- 每个目标、每个任务都有进度与状态（等待 / 运行中 / 成功 / 失败 / 已取消 / 已跳过），取消任务会终止正在运行的子进程。
- 任务历史最多保留 12 条，每个目标最多缓存 4000 行日志。

### 4.5 任务控制台与日志

面板底部是可折叠的“任务”区：任务 chips、目标进度条、日志窗口（输出 / 错误着色）、取消、详情、复制日志、清除已完成任务。已完成的任务 chip 带 × 关闭按钮（点击即移除该任务并从引擎与面板缓存释放日志；运行中不可关闭），关闭当前任务时自动切到相邻任务或“操作日志”；“清除”按钮用于一次清除全部已完成任务。日志文案尽量与原版保持一致，便于对照排查：

**上传进度条（v1.4.0）**：每个 SFTP / SCP 传输步骤都会在日志中打印文本进度条，任务行的进度条与 `正在执行：` 文本同步更新：

- 大文件（本地大小 ≥ 1 MiB 且能读取到大小）单独成为一个传输步骤；步骤执行期间插件每隔约 0.5 秒用一次性 `sftp ls -l <远端文件>` 探针读取远端文件大小，日志按每 5% 追加一行进度条（最多 20 行），同时在任务行显示 `SFTP transfer · 42% · 18.0 MB / 43.2 MB · 6.0 MB/s`；完成时打印 `100% · … · 用时 4.2s`。
- 小文件（< 1 MiB）合并成批次（每批最多 64 个文件或 8 MiB），每批开始时打印 `0% · 0/N 个文件 · 0 B / …`，批次结束时打印 `100% · N/N 个文件 · …`，任务行百分比在批次边界推进。
- 目录 / 正则条目：文件数不超过 200 时会逐个探测大小以区分大文件，超过 200 时跳过大小的逐个探测（只按文件数分批显示进度）。
- 读取不到本地大小（例如路径在 `fs.read` 之外且未授予 `process:powershell` 的单个文件）时，仍会打印进度条，但只能显示文件个数 / 起止状态，无法显示字节百分比。
- 失败时追加一条带当前进度的 `失败` 行并保留错误日志；取消时追加 `已取消` 行；使用 SFTP / SCP 面板上传、上传配置、部署分组或运行配置均适用。
- 进度条是对远端文件大小的**轮询近似**（探针失败会自动停用，不影响上传本身）；覆盖已存在的同名远端文件时第一次探针值只作为基线，避免误报 100%。`sftp` 在非终端环境下会把输出整块缓冲，所以无法直接使用 OpenSSH 自带的进度表，这也是采用插件侧探针的原因。

| 场景 | 日志 |
| --- | --- |
| 模式提示 | `Transfer in SFTP/SCP mode` |
| 上传条目 | `Upload [x] to [y]`；正则条目追加 `, regex: true` |
| 排除 / 正则命中 | `[绝对路径] excluded by 'exts' (后缀)`、`[绝对路径] matches pattern '正则'` |
| 前置命令 | `Execute pre-upload command on ip:port : {cd dir; content}` |
| 普通命令 | `Execute command on ip:port : {cd dir; content}` |
| 后置命令 | `Execute post-upload command on ip:port : {cd dir; content}` |
| 命令结果 | `Command completed successfully`、`pre-upload command completed successfully`、`post-upload command completed successfully`、`Command exited with code N`、`pre-upload command failed: exit code N`、`post-upload command failed: exit code N`、`{label} failed: exit code N` |
| 上传进度 | `[########------------] 42% · 18.0 MB / 43.2 MB · 6.0 MB/s · app.jar`（运行中每 5% 一条）、`[…100%…] · 用时 4.2s`、失败 / 取消行带 `失败` / `已取消` |
| 目标结束 | `Finished at: YYYY-MM-DD HH:MM:SS`（按插件设置中的“默认时区”输出；留空 / 自动时使用面板 / 运行配置页上报的本机时区，未上报时回退为 `… UTC`） |

成功 / 失败 / 取消同时会弹出 IDE 通知（如 `Command execution successful: user@host`）。

### 4.6 SFTP 面板

> 兼容说明：Windows OpenSSH 的 `sftp` 在 `ls -la` 中会把无法映射的权限位显示为 `*`（如 `drwx******`、`-rw-******`），并在每个名字前加当前列出目录前缀（`./name`、`/tmp/name`、`/name`）。v1.5.5 的目录解析已同时兼容这两种格式（以及 POSIX 未屏蔽格式），因此远端窗格能正常列出目录与文件；权限列对掩码位显示为 `0`（如 `700`），不影响上传 / 下载 / chmod。

进入 SFTP 页**不会自动连接**远端：远端窗格顶部是主机栏，依次为主机选择框、可拖动的竖向分隔条（调整主机下拉框与标签区宽度比例，默认 85/15（主机选择框 85%、标签区 15%，每侧拖动下限 90px）；双击恢复默认 85/15，聚焦后 ←/→ 每次 5%（Shift 10%）、Home 复位；连接 / 断开按钮宽度固定不参与分配；比例保存在界面偏好 `sftpHostRatio` 中，留空 = 85/15）、当前主机标签区与“连接 / 断开”按钮（主机下拉选项只显示 `用户名@地址:端口` 与描述，不再重复标签文字；无标签时标签区显示灰色“无标签 / Untagged”，切换主机即时更新；标签按可用宽度动态折叠，不设最高数量，放不下的折叠为 +N 徽标（正常间距、不再叠层遮挡），悬停气泡展示全部彩色标签；未连接时远端窗格显示“未连接”提示，点击“连接”后才读取远端目录，已连接时按钮变为“断开”，点击会清空远端列表回到未连接状态；切换主机下拉也不会自动连接）；刷新与折叠全部按钮位于各自窗格的工具栏右侧。

- **双窗格统一树形交互（远端与本地一致，对齐 OpenIDEA 远程主机窗口）**：两个窗格的头部、工具栏与树行采用完全相同的结构——路径栏顺序为上級 `↑`、主目录 `~`、路径输入框（回车跳转，远端留空 = 主目录）、转到；工具栏右侧为「⟳ 刷新」与「⇈ 折叠全部」。目录前有 16px SVG 箭头，**点击箭头或双击目录**原地展开/折叠（子目录懒加载，结果缓存；折叠节点会同时折叠所有已展开的后代）；条目按目录优先、名称排序，按深度缩进，使用 16px SVG 图标（文件夹及配置 / JSON / 脚本 / 文本 / 压缩包 / 代码 / Java / 图片），不显示权限/大小列。**单击仅选中**；`Ctrl/Cmd+点击` 切换多选；`Shift+点击` 按可见行区间多选；树获得焦点后支持 `↑/↓`、`Home/End`、`←`（折叠或跳到父目录）、`→`（展开或进入首个子项）、`Enter`（展开/折叠目录；远端文件则下载）。**刷新**会重新加载该窗格的根目录与所有已展开目录，保留展开状态与仍存在的选中项；双击远端文件直接下载到本地当前目录。任意层级选中项都可用于下载 / 删除 / 重命名 / 权限或上传（包括本地已展开子目录里的文件）。未连接时远端操作会提示先连接。
- **本地窗格**：与远端窗格相同的树形交互与样式。路径输入支持系统绝对路径、`~/` 开头（`~` 解析为用户主目录的绝对路径）与项目内路径；工具栏提供「项目根目录」「磁盘根」「浏览…（系统目录选择）」。磁盘根视图以同样的树行列出盘符，双击盘符进入该磁盘根目录，**双击目录同样只是展开/折叠**（不切换根，切换根用路径栏 / `↑` / `项目根目录` / `磁盘根` / `浏览…`）。Windows 上授予 `process:powershell` 后，路径输入、`~`、子目录展开与磁盘根都通过 PowerShell 回退，可浏览任意本地目录（包括重定向到其他盘的 `D:\Downloads`）并选中文件上传；未授予时只能浏览项目目录与已授权的 `fs.read:~`（用户目录）范围。
- **单一分隔条比例布局（默认填满）**：远端 / 本地之间只有一条分隔条（`role="separator"`），默认 50/50 平分并填满整个 SFTP 可用高度；拖动分隔条按比例分配高度（每个窗格至少保留 120px，窗口缩放或任务窗口高度变化时自动按比例伸缩，不保存像素），双击分隔条恢复 50/50，聚焦后 `↑/↓` 每次调整 5%（按住 `Shift` 为 10%）、`Home` 复位；比例保存在界面偏好 `sftpSplitRatio` 中（留空 = 50/50），重启后恢复。文件夹行与文件行统一为 24px 行高。
- **主机栏比例**：SFTP 主机栏中主机下拉框与标签区宽度比例单独保存在界面偏好 `sftpHostRatio` 中（留空 = 85/15，即主机选择框 85%、标签区 15%；拖动时每侧最小 90px，拖动范围允许约 5%~95%），可拖动竖向分隔条调整；连接 / 断开按钮固定宽度不参与分配。
- **任务窗口高度可调**：底部“任务”窗口顶部新增拖拽把手（折叠时隐藏）：向上/向下拖动调整高度（120px 至「窗口高度 - 200px」，上限 900px），双击恢复默认；聚焦后 `↑/↓` 每次 16px（`Shift` 为 40px）、`Home` 复位；手动高度保存在界面偏好 `consoleHeight` 中（留空 = 默认），折叠后再展开会恢复该高度。任务条中每个普通标签是一个任务（圆点表示任务状态，点击查看该任务的执行日志）；任务执行完毕后（成功 / 失败 / 已取消）标签右侧显示 × 关闭按钮，点击关闭标签并释放后端任务与面板日志缓存，关闭当前标签自动切到相邻任务或“操作日志”，运行中的任务不可关闭；原先的“输出”标签改名为“操作日志”，常驻不可关闭，展示上传 / 下载 / 删除 / 终端等面板操作记录；当前选中的标签以蓝色高亮显示；右上角“清除”按钮可一键清除全部已完成任务。操作日志的描述跟随 IDE 界面语言：OpenIDEA 为中文时输出中文（如“主机已保存：…”“已在主机 #1 删除 1 个远端路径”“已下载 1 项到 …”“Arthas 工具包已在主机 #1 就绪”），其他语言输出英文；日志行的时间戳与任务时间同样按“默认时区”设置显示。
- 操作：上传所选（位于本地窗格工具栏，把选中的本地文件 / 目录上传到当前远端目录）、下载所选（位于远端窗格工具栏，把选中的远端文件 / 目录下载到当前本地目录）、新建文件夹、重命名（单项）、删除（`rm -rf -- ...`，拒绝删除 `/`、`.`、`~`，受 `confirmBeforeDelete` 控制）、权限（如 `755`，`chmod`）、终端（在远端当前目录打开终端）。SFTP 页底部不再显示提示语，两个窗格完整占用 SFTP 可用区域。
- 路径历史：成功访问过的远端 / 本地目录会记录在输入框下拉列表（`datalist`）中，条数由设置 `historyPathSize` 控制（0 关闭），持久化在界面偏好里；每个主机的最近远端目录另外在会话内记忆。
- 本地目录读取被拒时，错误区会给出“查看磁盘根目录 / 打开项目根目录”的快捷按钮和授权提示。
- 操作日志与默认时区：操作日志描述随 IDE 界面语言切换（中文界面输出中文，否则英文）；设置中的“默认时区”可固定日志与任务时间戳使用的时区（自动 = 跟随本机）。

### 4.7 Arthas 热更新

“热更新”页分三步：

1. **Arthas 工具包**
   - “下载工具包”：Rust 侧流式请求 `https://arthas.aliyun.com/download/latest_version?mirror=aliyun`，跟随最多 5 次重定向（实际落到 `maven.aliyun.com` 的 `arthas-packaging-<version>-bin.zip`，约 16 MiB），按 8 MiB 分片写入插件私有目录。
   - 或“选择本地压缩包”：支持 `zip`、`tar.gz` / `tgz`。
   - “上传并初始化”：分片按 SFTP 传到 `/tmp/EasyDeploy/tool/` 后 `cat` 合并，或直接上传压缩包；远端解压（`unzip` 或 `jar xf` / `tar -xzf`）并整理为 `/tmp/EasyDeploy/tool/arthas-bin/arthas-boot.jar`。成功/失败通知为 `Arthas Pack` / `Tool kit initialization successful`（或 `failed`）。
2. **Java 进程**：远程执行 `bash -lc 'jps -l'` 列出进程及 `/tmp/EasyDeploy/proc/<pid>` 中记录的端口；对未 Attach 的进程点“Attach”，输入 HTTP 端口（默认 3658，可用范围 1024–60000，telnet 端口自动取 `端口+1`）。执行 `java -jar arthas-boot.jar -attach-only <pid> --telnet-port <p+1> --http-port <p>`，随后通过 `curl -Ss -XPOST http://127.0.0.1:<port>/api -d '{"action": "exec","command": "session"}'` 校验 `javaPid`。已 Attach 的进程直接复用端口。
3. **类热更新**：搜索当前项目构建输出中的 `.class`（`**/target/classes/**/*.class`、`**/build/classes/**/*.class`、`**/classes/**/*.class`，最多返回 200 个），选中后“热更新选中类”：
   - 通过 SFTP 上传到 `/tmp/EasyDeploy/classes/<module>/<package>/<File>.class`（module 由构建输出路径推导，Maven 多模块取模块目录名，项目根即构建前缀时为 `root`）；
   - 执行 `curl ... -d '{"action": "exec","command": "retransform <remote file>"}'`，校验返回包含 `SUCCEEDED` 且不含 `"FAILED"`；
   - 通知 `Arthas` / `Class update successfully`，操作记录显示在页面底部。

远端目录布局（`/tmp/EasyDeploy/tool`、`/proc/<pid>`、`/classes`）与原版 `HotReloadServiceImpl` 保持一致。

### 4.8 导入 / 导出 / 清理

- **导出**：顶栏“导出” → 输入两次密码（可留空但建议设置）→ 选择包含内容（命令 / 上传配置 / 标签）→ `openidea.saveFile` 保存二进制文件，默认文件名 `EasyDeploy@1.5.7.json`（设置 `defaultExportPath` 可改文件名）。导出不包含部署分组（与原版格式一致）。内容为 `ExportConfig` JSON 的 AES-128-CBC（PKCS#7 padding）密文：密钥 = `SHA-1(password)` 前 16 字节，固定 IV `776fa302d5f475520c2845de4e569f5f`，与原版 `EncryptionUtil` 完全一致，字段（`options`、`version`、`serverTags`、`hostInfos[].server/commands/uploadProfiles`）与原版模型对齐。
- **导入**：顶栏“导入” → 选文件（`openidea.openFile`）→ 输入密码解密 → 展示预览（版本、选项、主机数、标签、命令数、上传配置数、将跳过的条目与警告）→ 确认导入。导入会为服务器、命令、上传配置重新分配 ID 并重建引用关系；已存在的同名标签会去重；按原版规则跳过无效或冲突项并计入 `skipped` / `warnings`。
- **清理**：顶栏或命令面板中的清理入口（`clean` 命令）会打开面板的确认框，必须原样输入 `Clean All Configuration` 才会清空全部配置（主机、命令、上传配置、标签、部署分组）、内存中的密钥以及待确认的导入数据；清理后标签库为空（不再自动创建 `Default`）。任务记录、界面偏好（含 SFTP 最近路径）与热更新工具包状态不在清理范围内。

### 4.9 IDE 命令与菜单

`contributes.commands` 注册的命令（`run_command` 用短 ID 匹配）：

| 命令 ID | 说明 |
| --- | --- |
| `open-panel` | 打开 Easy Deploy 右侧面板 |
| `deploy-default` | 部署当前默认（或第一个启用的）分组 |
| `deploy-group` | 参数为分组 ID，部署指定分组 |
| `upload` | 参数 `hostId@profileId`，执行一次上传配置 |
| `run-command` | 参数 `hostId@commandId`，执行命令 |
| `terminal` | 参数 `hostId[@远端目录]`，打开交互式终端 |
| `sftp` | 参数可选 `hostId`，打开 SFTP 页并选择主机 |
| `hot-reload` | 参数可选 `hostId`，打开热更新页 |
| `add-host` / `import-config` / `export-config` / `clean` | 打开面板并弹出对应对话框 |
| `settings` | 打开插件设置页 |
| `run-configs` | 打开 IDE 的“运行/调试配置”对话框（可在其中新增 Easy Deploy 类型的配置） |
| `run-config-run` | Easy Deploy 运行配置的 `prepareCommand`：由 IDE 在点击 Run 时调用，启动部署任务并返回 Run 控制台的等待命令（无需手动调用） |

菜单：不再使用 `mainToolbar`（主工具栏不放 Easy Deploy 动作；右侧栏的 Easy Deploy 工具窗口按钮打开面板）、`tools`（面板、部署、热更新、SFTP、运行配置…、新增主机、导入、导出、设置）、`projectView.context` / `editor.context`（部署默认分组、打开面板、热更新）。**不再提供状态栏条目**（原右下角 `Easy Deploy` 按钮 `easy-deploy.status` 已移除——它只用于打开面板并在任务运行时显示 `N 运行中`，与右侧栏工具窗口图标重复；从 v1.5.5 起右下角不再有该按钮）。

### 4.10 运行/调试配置（Run/Debug Configurations）

v1.3.0 通过 OpenIDEA 的 `[[contributes.runConfigTypes]]` 提供了原版 easy-deploy 的 **Easy Deploy 运行配置**，可直接出现在 IDE 的 Run/Debug Configurations 对话框中。

**打开与创建**

- 打开 Run/Debug Configurations：点击 IDE 顶部运行控件 → **Edit Configurations…**；或点击 Easy Deploy 面板“部署”页工具栏的 **运行配置…** 按钮，或命令面板 / Tools 菜单的 `Easy Deploy: Run Configurations`。
- 点左上角 `＋` → **Easy Deploy** → 命名（例如“部署”）→ 在下方表单中维护配置。
- 从已有部署分组迁移：在“部署”页的某个分组卡片上点击 **存为运行配置**，会以该分组的条目与并行开关创建一个 Easy Deploy 运行配置并直接打开编辑对话框（之后可在 Before launch 里加 Maven 等任务）。

**表单内容（对应原版截图）**

- **Deploy profile 表格**：列与原版一致——`Active`、`Server`（`ip:port`）、`Profile`（上传配置名称）、`Local`（上传文件列表）、`Remote`（远端目录）、`Command`（后置命令标题，共享命令前带 `*`）。
  - **语言跟随 IDE**：表单页通过 `runconfig-state` 返回的 `locale`（`host::locale()`）自动切换文案——IDE 为中文（`zh` / `zh-CN` 等）时显示“部署配置：/ 启用 / 主机 / 上传配置 / 本地 / 远端 / 命令 / 选择上传配置”等中文；其他语言回退英文（`Deploy profile: / Active / Server / Profile / Local / Remote / Command / Select Upload Profile`），不区分具体英文地区。运行时与选择器内的提示、报错、空状态文案同样切换。
  - 右上角 `＋` 打开 **Select Upload Profile** 对话框：左侧搜索并选择主机，右侧列出该主机下的上传配置（支持搜索），点击“确定”或双击上传配置添加；`－` 移除当前选中行，行尾 `✕` 直接移除该行；`Active` 勾选决定是否参与本次运行。
  - 条目以 JSON `[{ "active": true, "sshId": 1, "profileId": 2 }]` 存在运行配置的 `params.deployProfiles` 中；也兼容原版的 `active@sshId@profileId` 字符串格式。引用的主机或上传配置被删除、或上传配置不属于所选主机时，表单会标红并阻止保存。
- **Allow parallel upload（并行上传）**：勾选后所有 Active 条目同时执行，并发数取设置中的 `parallelism`（1–6）；不勾选则按表格顺序逐个执行。存在 `params.parallelExec`（`"1"` / `"0"`）。
- **Before launch（前置任务）**：由 IDE 自带的运行配置界面提供（本类型未设置 `ownsBeforeLaunch`，同时隐藏了无用的 Working directory / Environment 字段）。点 `＋` 可添加 **Run Maven Goal**（如 `clean package` 或 `clean package -DskipTests`）、**Run Gradle Task**、**Run Shell Command**、**Build Project**、**Run Another Configuration** 等；任务按顺序执行，失败会中止本次运行（不会开始上传）。这些任务运行在本地项目环境中，与上传配置里的远端“前置命令”（通过 SSH 在上传前执行）互不冲突，可同时使用。

**运行流程**

1. 点击 **Run**（绿色三角）：IDE 先执行 Before launch 列表中的任务（例如 Maven `clean package`），输出显示在对应的 Build / Run 面板；失败则停止。
2. 前置任务成功后，IDE 调用本插件的 `run-config-run` 命令（`prepareCommand`），把运行配置快照（含 `params`、`name`、`mode` 等）作为参数传入。插件会：
   - 解析并校验 Active 条目（主机、上传配置、归属关系），检查各主机认证（缺少密码 / 口令时与面板部署一样返回 `auth` 提示流程；若在此步骤报“缺少密码”，请先到 Easy Deploy 面板对相应主机输入一次密码，或启用“记住密码”/ 私钥）；
   - 按与部署分组相同的 `upload_steps` 生成步骤：远端前置命令 → SFTP/SCP 上传（含日志文案）→ 远端后置命令（例如重启服务）；同时启动一个普通的 Easy Deploy 任务（在面板底部“任务”区也会出现，可取消、查看详情）；
   - 返回一个启动补丁：`command = powershell`（Windows）或 `sh`（非 Windows），运行插件私有目录里的等待脚本 `easydeploy-run-wait.ps1` / `.sh`，参数为本次任务的日志文件与完成标记文件。
3. 等待脚本持续把任务日志文件的新增内容原样输出到 Run 控制台（UTF-8；多目标时每行前带 `[主机标签] `），任务完成后按结果退出：全部成功 → 退出码 `0`；失败或取消 → 退出码 `1`。因此 Run 控制台会显示实时部署日志，结束时显示 `Process finished with exit code 0/1`。v1.4.0 起，上传步骤的文本进度条（含 100% 与失败 / 取消状态）也会随日志输出到 Run 控制台；由于日志文件按行追加，进度条是每 5% 一行的历史记录，而不是原地刷新的单行。
4. 日志文件与完成标记位于插件私有目录（`run-<时间戳>-<序号>.log` / `.done`），运行结束后可保留用于排查，也可手动清理；它们不包含密码等会话密钥。

**权限与限制**

- Windows 上需要可选的 `process:powershell` 权限（运行等待脚本）；非 Windows 上需要 `process:sh`。未授权时点击 Run 会得到明确提示（`运行配置需要可选权限 process:powershell …`）。`process:powershell` 同时也用于“记住密码”和 `fs.read` 范围外的本地目录浏览。
- 只支持 **Run**；本类型没有声明 `debugAdapter`，Debug 按钮不会进入部署流程。
- 在 Run 控制台点 **Stop** 只会终止等待脚本（Run 标签页结束），插件里的部署任务会继续在后台执行；需要中止时请到 Easy Deploy 面板的任务区点“取消”。任务完成后 Run 标签页正常结束。
- Before launch 的任务类型与能力由 OpenIDEA 自身提供（与是否有本插件无关）；本插件只负责上传与远端命令阶段。

**部署页的运行配置列表（插件登记制）**

OpenIDEA 的 SDK（`run.wit`，API 1.25）只提供 `upsert-configuration` / `open-edit-configurations` / `start` / `stop`，**没有列出已保存运行配置的接口**，因此部署页无法直接枚举 IDE 里的全部运行配置。v1.5.5 起部署页**只展示**「运行配置（easy-deploy-run）」列表，数据来自插件自己的登记表：

- 部署页「＋ 新建运行配置」创建空配置时（`new-runconfig`），登记 IDE 返回的配置 id 与名称（来源标记“由分组创建”，卡片“在 IDE 中打开”会定位到该配置）；
- 旧版分组卡片「存为运行配置」创建时，同样登记 IDE 返回的配置 id、名称、条目与并行开关（来源标记“由分组创建”）；
- 在 IDE 中运行 Easy Deploy 运行配置时（`run-config-run` / `prepareCommand` 收到快照），按快照的名称、部署项与并行开关登记/更新记录（来源标记“最近运行同步”，按名称合并到已有记录，保留已登记的 IDE 配置 id 与“由分组创建”标记）；
- 卡片展示：名称、Easy Deploy 运行配置徽标、并行/串行、条目数、来源、条目明细（`● 上传配置 → user@ip`，未启用为 `○`）；操作：「在 IDE 中打开」（`open-edit-configurations`，有 id 时定位，无 id 时仅打开对话框）与「移除记录」（仅移除登记表记录，不删除 IDE 中的运行配置）；
- 同步：在 IDE 中运行配置时，`run-config-run` 会把最新登记表通过视图消息 `run-configs` 推给面板，部署页立即刷新（无需手动点刷新）；切到「部署」页时也会再拉取一次最新状态，因此之前移除的记录只要在 IDE 中运行一次就会自动回到列表（来源为“最近运行同步”，不恢复 IDE 配置 id）。
- 局限：在 IDE 里手动新建、且从未运行过的 Easy Deploy 配置不会出现在列表里；要纳入列表，运行一次即可自动登记（列表最多保留 50 条，按最近更新时间排序）。「清理全部配置」会同时清空登记表。

---

## 5. 设置项

设置存放在 IDE 设置页 **Settings › Easy Deploy**（schema 见 `settings.schema.json`，中文标题由 `locales/zh-CN.json` 提供）：

| 键 | 分组 | 默认 | 说明 |
| --- | --- | --- | --- |
| `transferMode` | Transfer | `sftp` | 上传协议：`sftp` / `scp` |
| `parallelism` | Transfer | `4` | 并行分组同时执行的目标数（1–6） |
| `sftpShowHidden` | Transfer | `true` | SFTP 面板显示点开头的隐藏项 |
| `hostKeyPolicy` | Connection | `accept-new` | `StrictHostKeyChecking`：`accept-new` / `strict` / `off` |
| `connectTimeout` | Connection | `10` | `ConnectTimeout` 秒数（1–120） |
| `sshKeepalive` | Connection | `true` | 是否传 `ServerAliveInterval` / `ServerAliveCountMax` |
| `heartbeatInterval` | Connection | `30` | `ServerAliveInterval` 秒数（5–3600，`sshKeepalive` 为真时显示） |
| `doubleClickAction` | Interface | `sftp` | 主机行双击行为：`sftp` / `terminal` / `properties` / `none` |
| `confirmBeforeDelete` | Interface | `true` | 删除主机、命令、上传配置、分组、远端文件前确认 |
| `historyPathSize` | Interface | `10` | SFTP 窗格每个窗格保存的最近路径数（0–100，0 关闭） |
| `defaultExportPath` | Import & Export | 空 | 导出时建议的文件名 |
| `exportCommands` | Import & Export | `true` | 导出包含命令 |
| `exportProfiles` | Import & Export | `true` | 导出包含上传配置 |
| `exportTags` | Import & Export | `true` | 导出包含服务器标签 |

连接类设置会转换为 OpenSSH 参数（`-o ConnectTimeout=...`、`-o StrictHostKeyChecking=...`、`-o ServerAliveInterval=...`、`-o ServerAliveCountMax=...`）；SFTP / SCP 使用 `-P`（大写）端口。

---

## 6. 与原版的差异与限制

1. **密码 / 口令的自动输入方式**。原版内置 SSHJ 库，能在 JVM 进程内直接用密码认证，密码从 IntelliJ 的 `PasswordSafe` 读取；本插件调用系统 OpenSSH，因此用 `sshpass`（若可用）或 OpenSSH 的 `SSH_ASKPASS` 机制（Windows 内置，无需额外程序）把内存中的密码交给 `ssh`/`scp`/`sftp`（交互式终端同样通过 askpass 自动输入已保存的密码 / 口令）。SFTP 批处理命令通过标准输入传给 `sftp`，不再使用 `-b batchfile`（`-b` 会强制 `BatchMode=yes`，导致密码 / 口令认证被跳过）。密码默认仅在会话内存中；Windows 上可选择“记住密码”，由 DPAPI 加密后保存在插件存储中，仅同一 Windows 用户可解密——这是本插件自己的加密存储，不等同于 IntelliJ PasswordSafe。POSIX 系统既无 sshpass 又无 askpass 时请使用密钥或交互式终端。私钥口令只在直连时自动填充并强制仅公钥认证，经过代理链时不填充（防止本机口令被发往远端密码 / 键盘交互提示或跳板机）；测试连接在修改主机身份（IP / 端口 / 用户名）后不会复用旧凭据。
2. **`bash` 远端环境假设**。组合命令（`mkdir -p`、解压、`/tmp/EasyDeploy` 相关脚本）与原版一样按 Linux 远端设计；Windows 远端主机只适合纯 `ssh` 命令执行与上传，热更新不可用。
3. **本地文件访问受 wasm 沙箱限制，但已合并为单个权限并提供回退**。OpenIDEA 没有无路径的“读取项目外任意文件”权限，`fs.read` 必须带具体路径且不能声明整盘；v1.3.0 将原版三个子目录权限合并为单个 `fs.read:~`（覆盖整个用户目录，不跟随 Windows 文件夹重定向：例如“下载”被移到 `D:\Downloads` 时不在 `~` 范围内）。当前行为：① 上传配置里的普通文件路径无需 `fs.read`（缺少时直接交给 `sftp`/`scp` 子进程读取）；② Windows 上授予 `process:powershell` 后，SFTP 本地窗格、盘符枚举、目录递归与正则条目通过 PowerShell 回退覆盖任意本地路径；③ 未授予 `process:powershell` 时，项目外目录浏览仍可在 `plugin.toml` 增加具体 `fs.read:<路径>` 并重新打包，目录无法枚举时回退为 `scp -r` / `put -r` 整目录（不应用排除规则）。`process:powershell` 是可选权限，拒绝后只会失去上述回退能力，以及“记住密码”和运行配置的 Run 控制台等待脚本。
4. **交互式终端自动输入密码（Windows）**。终端由 IDE 终端会话承载；已保存密码 / 私钥口令时，插件把内置 askpass（`SSH_ASKPASS` + `SSH_ASKPASS_REQUIRE=force`）注入终端里的 `ssh` 进程，登录时自动完成密码 / 口令输入。未保存凭据或非 Windows（无 askpass 辅助脚本）时仍在终端提示中手动输入。代理链中只要有密码主机未保存密码，就不做部分注入（避免把同一密码误答给其它提示），改由用户手动输入。私钥口令在直连终端里自动填充时强制仅公钥认证（`PreferredAuthentications=publickey`、`PasswordAuthentication=no`、`KbdInteractiveAuthentication=no`），不会回退到远端密码 / 键盘交互提示；经过代理链的终端不自动填入口令，需手动输入。
5. **界面与交互形态不同**。原版是 Swing 对话框；本插件是右侧 Web 面板 + IDE 命令 / 菜单 + 原生 Run/Debug Configurations 自定义类型。Easy Deploy 运行配置的表单以 Web 页面嵌入配置对话框（`openidea.runConfig`），字段与交互对齐原版（Deploy profile 表格、Select Upload Profile 两栏选择、Allow parallel upload）；运行配置表单的文案跟随 IDE 语言（中文 / 英文），而右侧面板本身仍为中文界面；Before launch 使用 IDE 自带任务列表（与 IntelliJ 的 Maven 目标选择器外观不同）。
6. **后置命令在任务内顺序执行**。原版上传成功后异步触发后置命令；本插件把后置命令作为该目标的最后一步执行，因此任务“完成”时后置命令的输出与结果也一并可见（失败同样会反映在任务状态中）。
7. **时间显示时区（默认跟随本机，可在设置中固定）**。WASI 的 wasm 组件没有时区数据库，因此默认情况下本机时间由打开的面板 / 运行配置页面在启动时把浏览器时区偏移（`Date.getTimezoneOffset()`）上报给插件，插件按该偏移格式化（如 UTC+8 下 `2026-12-22 23:31:35`）；若部署是在从未打开过这两个页面的情况下触发的，则回退为 `YYYY-MM-DD HH:MM:SS UTC`。也可以在 **设置 → Easy Deploy → 界面 → 默认时区** 中选择固定偏移（`UTC`、`UTC+08:00`、`UTC-05:00` 等，支持整点与半小时偏移，范围 UTC-12:00 至 UTC+14:00）；设置后始终按该时区输出 `Finished at:` 及面板内日志 / 任务时间戳，优先于页面上报的本机时区，并在设置变更时立即生效、推送到已打开的面板。
8. **热更新实现细节**。工具包下载走流式分片（8 MiB/片）再在远端合并，解压优先 `unzip`、其次 `jar xf`、`tar.gz` 用 `tar -xzf`；class 的 module 名根据构建输出路径（`target/classes`、`build/classes`、`classes`）推导，对非标准目录结构的项目可能与原版手写 module 名不同。搜索只索引当前项目内由 `find_files` 返回的 `.class`，最多 4000 个候选、返回 200 个。
9. **导入导出未在真实原版导出文件上做往返验证**。字段名、结构与加密算法均按原版源码对齐，但由于当前环境没有 IntelliJ 与原版插件，只用单元测试验证了加解密与导入导出逻辑；如遇到原版文件字段差异，请保留原文件反馈。
10. **DPAPI“记住密码”未在工具环境实际执行**。验证环境的安全规则禁止从命令行加载 .NET 程序集，因此 PowerShell 的 DPAPI 加解密脚本只做了静态检查（PowerShell 语法解析无错误、脚本内容、`-EncodedCommand` UTF-16LE 编码、存储结构），没有实际跑通加密 / 解密；需要在 IDE 中首次勾选“记住密码”后确认。若 PowerShell 调用失败，密码仍会保存在本次会话内存中，且界面会提示保存失败。
11. **未在 IDE 图形界面内做完整端到端验证**。底层 SSH / SFTP / SCP 与运行配置等待脚本已在本机验证（见下节），但 v1.3.0 的运行配置类型 / Before launch / `prepareCommand` 集成尚未在 IDE 中实际点测。
12. **运行配置（Run/Debug Configuration）的实现边界**。`prepareCommand` 在点击 Run 时启动面板同一套任务引擎，并用 `powershell` / `sh` 等待脚本把任务日志镜像到 Run 控制台；因此 Windows 需要 `process:powershell`、非 Windows 需要 `process:sh`。只支持 Run（未接 Debug / 调试器）。Run 控制台的 Stop 只结束等待脚本，不会取消插件内的任务；需要中止请用面板任务区的“取消”。任务日志文件 `run-*.log/.done` 写在插件私有目录，保留最近记录并可能累积，可手动清理。多个运行配置同时运行时各自使用独立的日志与任务。
13. **`useUploadPath` 的模型变化**。原版把 `useUploadPath` 存在上传配置上；v1.3.0 曾按需求移到命令（`Command.useUploadPath`）；**v1.5.0 起移回上传配置并拆分为 `preUseUploadPath` / `postUseUploadPath` 两个独立开关**（分别为前置、后置命令选择是否使用本次上传的远端目录作为工作目录）。旧导出文件/旧配置里的上传配置级 `useUploadPath` 与命令级 `useUploadPath` 仍兼容生效（作为显式开关缺省时的回退），新导出的上传配置会携带两个新字段；不识别这两个字段的旧插件会忽略它们并按原有方式执行。
14. **上传进度条是文件级 / 轮询近似**。OpenSSH `sftp` / `scp` 在非终端管道下不输出自带进度表（`sftp.c` 在 `!isatty(STDERR_FILENO)` 时关闭 `showprogress`，且 stdout 整块缓冲），因此进度条由插件实现：① 单个大文件（≥ 1 MiB）上传期间，每隔约 0.5 秒另起一个一次性 `sftp` 进程执行 `ls -l` 读取远端大小，属额外一次 SSH 连接；探针进程启动失败、超时或认证失败时自动停用，只保留起止进度条，不影响上传结果；② 小文件与目录批次只在批次起止更新（每批最多 64 个文件 / 8 MiB，避免逐文件建立连接）；③ 远端文件大小是近似值（SFTP 服务器写入缓冲、覆盖已有文件时首次值作为基线），运行中最高显示 99%，步骤成功退出后才打印 100%；④ 进度百分比取决于本地文件大小是否已知（`fs.read` 之外的单个文件需要 `process:powershell` 才能读取大小；目录超过 200 个文件时不做逐文件大小探测）；⑤ SCP 单文件步骤同样用 SFTP 探针轮询大小，要求远端提供 SFTP 子系统（OpenSSH 默认提供），不提供时仅显示起止条。
15. **主机身份校验与选项注入防护（v1.5.2 起）**。主机地址 / 用户名（目标与每一跳代理）在保存和导入时都经过校验，不能以 `-` 开头，也不能包含空格、控制字符、`,`、`@`（用户名还不允许 `:`；IPv6 地址的 `:` 与域名中的连字符仍被放行）；SSH 命令构建器还会在 destination 前、scp 的 sources/target 前插入 `--` 选项终止符，并对以 `-` 开头的相对本地 scp 路径加 `./` 前缀，从执行层杜绝 OpenSSH 把主机名或路径解析为本地选项并执行命令。导入到含非法主机身份的导出文件时，对应主机会被跳过并计入导入报告。

13. **部署页无法枚举全部运行配置**。SDK 没有“列出已保存运行配置”的接口，部署页的「运行配置（easy-deploy-run）」列表是插件登记制：只包含通过「＋ 新建运行配置」/「存为运行配置」创建或曾在 IDE 中运行过的配置；IDE 中手动新建且从未运行过的配置不会显示，名称/条目改动要在 IDE 中运行一次或重新创建/保存后才会同步。

---

## 7. 验证情况

在当前环境（Windows，Rust 1.100.1 `x86_64-pc-windows-gnu`，Node v22）实际执行并通过的检查：

| 检查 | 结果 |
| --- | --- |
| `cargo test --lib`（mock 宿主） | **104 passed, 0 failed**，无编译警告。覆盖：模型校验与导入导出、ID 重映射、加密往返与密钥派生、排除后缀、整名正则、SSH/SCP/SFTP 参数与代理链/认证错误码、askpass 环境变量（含交互式终端自动输入、缺密码代理链不注入、私钥口令仅直连并强制仅公钥认证、代理链禁用口令自动填充、混合认证代理链禁用密码自动填充（密码/私钥两种顺序，askpass 与 sshpass 均不注入，交互式终端不注入）与交互式不完整密码链不注入 sshpass）、任务关闭（关闭已完成任务移除记录、拒绝关闭运行中任务）与 SFTP 不再带 `-b`、SFTP 批处理与 `ls` 解析、**远端大小探针行解析（POSIX 与 Windows 掩码 `-rw-******` 格式）**、SFTP 提示噪音过滤、路径工具、设置钳制（含 SFTP 主机栏比例在 85/15 与 90px 下限下的 0.05..=0.95 钳制）、任务辅助函数（mkdir 链、行切分、SCP 分片与元数据分片、进度状态）、**上传进度条格式化 / 大文件拆分 / 小文件分批 / 未知大小回退 / 任务百分比随字节进度推进**、类路径识别、热更新状态、路径历史去重裁剪、DPAPI 存储结构与编码、本地目录回退脚本与 JSON 解析（`localfs`）、运行配置条目解析（JSON 与旧版 `active@sshId@profileId`）、等待脚本常量、**上传配置前置 / 后置 `useUploadPath` 开关独立性与旧版回退（含导入旧 JSON 的 null 容忍）**、**主机身份校验（save_server / import 拒绝前导 `-`、空白、控制字符、逗号、`@` 的 username/ip，IPv6 与域名连字符仍放行）、SSH 命令构建插入 `--` 选项终止符与 scp 相对本地路径 `./` 前缀、非法主机身份返回 `invalid_host_identity`、测试连接在身份变更后不复用旧凭据**、dist 组件校验 |
| `node --check web/app.js`、`node --check web/runconfig.js` | 通过 |
| 上传配置弹窗交互（无头 Chrome 自动测试 `target/panel_test.html`，模拟面板 RPC） | 通过 12 项：旧版上传配置卡片同时显示“前置：上传目录 / 后置：上传目录”徽标、编辑弹窗按旧值预填两个开关并显示旧版提示、取消前置后保存得到 `preUseUploadPath=false / postUseUploadPath=true / useUploadPath=false`、保存后卡片仅保留“后置”徽标、切换前置命令后开关可用并可重新勾选、新建配置未选命令时开关禁用、选择后置命令后可单独勾选并保存正确载荷 |
| 运行配置表单交互（无头 Chrome 自动测试 `target/runconfig_test.html`，模拟 `openidea.runConfig` 与插件 RPC） | 通过 28 项（中英文各 28）：初始行渲染与 Server/Profile/Local/Remote/Command 列展示、并行开关回填、`setHeight`/`setErrors` 调用、打开 Select Upload Profile、左右两栏切换主机 / 选择上传配置、确定后追加行并写回 `params.deployProfiles`、Active 复选框写回、并行开关写回 0（`parallelExec` 为 `0`）、Server 列标签按宽度动态折叠为 +N 并与 `rc-tag-tip` 悬停气泡展示全部标签（不设最高数量）、重复项提示、Esc 关闭、行尾 ✕ 删除、选中后 `－` 删除、空表状态 |
| 任务标签关闭交互（无头 Chrome 自动测试 `target/v172_jobtest.html`，模拟任务 RPC 与视图消息） | 通过 9 项：已完成任务标签显示 × 关闭按钮（运行中与“操作日志”无关闭按钮）、关闭按钮 18×18 位于单行标签内且标签高度 ≤26px、运行中任务不可关闭、收到 `job-done` 后关闭按钮出现、关闭当前任务调用 `close-job` 并移除标签、关闭当前标签切到相邻任务、关闭后台已完成标签保持当前选中、点击“清除”移除全部已完成任务并切回“操作日志” |
| `cargo build --release --target wasm32-wasip2` | 成功，v1.5.11 产物复制为 `dist/plugin.wasm`（1,285,750 字节） |
| 组件校验（`wasmparser 0.262` 作为 dev-dependency） | `dist/plugin.wasm` 通过 `Validator` 校验；组件导出包含世界函数 `activate` / `deactivate` / `run` / `render` / `handle`，以及接口 `openidea:plugin/lifecycle@1.25.0`、`commands@1.25.0`、`event-handler@1.25.0`、`view-provider@1.25.0` |
| `openidea-plugin check .` 与 `openidea-plugin check dist/moyisuosheng.easy-deploy-1.5.11.oiplugin`（官方 CLI 0.1.62，Linux x64 运行于 Debian 12 容器） | 通过（`ok`）：清单结构、15 个命令、14 个菜单、1 个运行配置类型、1 个视图、设置 schema、组件导出与全部能力均校验通过 |
| `openidea-plugin pack . --key … --publisher moyisuosheng` | 生成 `dist/moyisuosheng.easy-deploy-1.5.11.oiplugin`（15 个条目：清单与引用的 14 个文件 + `SIGNATURE.json`；Ed25519 签名发布者 `moyisuosheng`，公钥 `1pWtPtszPL8iUobj1I5A8RwQfLzZ+9MtzcbIRTqUjws=`）；`zipfile.testzip()` 通过，`plugin.toml` 位于包根目录，所有路径均为安全的相对路径，清单引用的文件全部在包内 |
| `python scripts/pack.py --out dist/moyisuosheng.easy-deploy-1.5.11-unsigned.oiplugin`（以及 `openidea-plugin pack` 不带密钥） | 生成未签名的 `dist/moyisuosheng.easy-deploy-1.5.11-unsigned.oiplugin`（14 个条目，无 `SIGNATURE.json`）；`openidea-plugin check` 通过（unsigned）；本轮不发布未签名包，仅用于本地离线测试（官方 Release 只附签名包） |
| 清单与资源静态检查（Python） | `plugin.toml` 可解析；清单引用的 `wasm`、图标、schema、视图与运行配置表单页面均存在；菜单命令与 `runConfigTypes.prepareCommand` 引用的命令 ID 均已注册；12 项能力均有 `reasons` 且无多余说明；14 个设置键全部在 `src/store.rs` 中被读取；`web/index.html` / `runconfig.html` / `style.css` 无外部 URL；`[[contributes.runConfigTypes]]` 字段按 IDE 0.1.62 `ui_points.rs` 的 `RunConfigTypeDecl` 核对 |
| 真实 WSL 目标：SSH 密码认证 + askpass | 通过。Windows OpenSSH 9.5p2 连接 `<wsl-ip>:22`（`docker-desktop` 发行版，账号 `<user>`）：`whoami` → `<user>`，`/tmp/ceshi` 存在；用与插件一致格式的 `easydeploy-askpass.cmd`（`SSH_ASKPASS_REQUIRE=force`、不设置 `DISPLAY`、密码只在环境变量）连接成功，`EXIT=0` |
| 终端 askpass 自动登录（Windows OpenSSH 9.5p2 + Debian 12 sshd 容器） | 通过：注入与插件一致的 `easydeploy-askpass.cmd`（`SSH_ASKPASS_REQUIRE=force`）后，非 pty 与 mintty 伪终端（本地 `test -t 0` 为 tty）均自动登录成功；不设 `SSH_ASKPASS_REQUIRE` 时同一 pty 下停在密码提示（timeout 退出 124）；未保存密码时终端照常手输 |
| 私钥口令回退限制（Windows OpenSSH 9.5p2 + Debian 12 sshd 容器，加密测试私钥 + 记录提示的 askpass 脚本） | 通过：正确口令下受限参数可正常公钥登录；错误口令下 askpass 只收到 `Enter passphrase for key ...` 提示（3 次），从未出现 `Password:` / `password:` 等远端密码或键盘交互提示；对照旧参数（无 `PreferredAuthentications=publickey` 等）在密钥失败后出现 `(test@127.0.0.1) Password:` 与 `test@127.0.0.1's password:` 提示并收到同一 dummy 口令，证明补齐限制可阻断回退泄漏 |
| 混合认证代理链密码隔离（Rust 单测，mock） | 通过：跳板机密码（已缓存）+ 目标无口令私钥、以及跳板机无口令私钥 + 目标密码（已缓存）两种顺序下，`ssh_args::build` 对 Exec / Sftp / Scp 在 askpass 与 sshpass 两种路径均返回 `password_proxy_unavailable`，不生成带 `SSH_ASKPASS` / `EASYDEPLOY_ASKPASS_SECRET` / `SSHPASS` 的命令；测试连接入口（`adhoc_test_secrets` + `build`，表单目标 id=0）同样拒绝；交互式终端仍可打开且不注入 askpass / sshpass；纯密码同密码代理链仍正常自动填充，而纯密码但有一跳未缓存密码的交互式终端不注入 sshpass |
| 真实 WSL 目标：SFTP stdin 上传 / 下载 | 通过。1 MiB 随机测试文件经 `sftp` 标准输入命令上传到 `/tmp/ceshi/easydeploy-upload-test.bin`（`EXIT=0`），远端 `wc -c` = 1048576、`sha256sum` = 本地 `e9459aeb…597f`；`sftp get` 下载回本地逐字节一致；用 v1.1.0 同款 askpass 脚本再次走 stdin 上传 `askpass-sftp-test.bin` 同样哈希一致（临时文件已清理） |
| 真实 WSL 目标：SCP 上传（补充） | 通过。`scp -P 22` 上传同一文件成功（`EXIT=0`），远端 SHA-256 一致，临时 SCP 副本已删；最终 `/tmp/ceshi` 仅保留 `easydeploy-upload-test.bin` |
| 真实 WSL 目标：上传进度探针（v1.4.0） | 通过。上传 24 MiB 文件期间用与插件相同的 `sftp` 参数 + askpass 运行一次性 `ls -l /tmp/ceshi/progress-test.bin` 探针：本地回环每次约 0.25–0.5 s；返回 `-rw-******    ? user     user      25165824 …`，`parse_remote_size_line` 解析出 25,165,824；对不存在的文件探针约 0.5 s 返回 `sftp>` 提示且退出码 0（按“无样本”处理，不算连接失败） |
| 运行配置等待脚本（本机 PowerShell 5.1 实测） | 通过。边写日志边运行 `easydeploy-run-wait.ps1`：新增的 UTF-8 中文 / 英文行按顺序实时输出（无重复、无丢失），`done=0` 退出码 0；`done=1` 时输出剩余日志并退出码 1；脚本为纯 ASCII（避免 Windows PowerShell 5.1 无 BOM 脚本按 ANSI 解析的问题） |
| `localfs` 回退脚本（Windows PowerShell 5.1 实测） | 通过。对含中文与空格的临时目录：`stat` 返回 `file`/`dir`/大小/时间戳，缺失路径返回 UTF-8 JSON 错误“找不到路径…”（可被映射为 not_found）；`list` 正确返回中文目录名与文件、对文件返回 `notDir: true`；`walk` 返回 `子目录/数据 文件.bin` 等相对路径；`roots` 返回 `C:\`、`D:\`；`list D:\Downloads` 成功列出 274 个条目 |
| 用户在 OpenIDEA 中安装 v1.1.0 实测 | 反馈：`C:\Users\<user>\Desktop\log.txt` 经 SFTP 上传到 `/tmp/ceshi/log.txt` 成功；`D:/Downloads/XTerminal-5.12.66-win-x64-installer.exe` 因 `fs.read:D:\Downloads\...` 被拒（属于“下载”文件夹被重定向到 D 盘）。v1.2.0 已修复该问题；v1.3.0 合并了 fs.read 权限、迁移 useUploadPath 并新增运行配置；v1.4.0 新增上传进度条并改为签名发布；v1.5.0 把 useUploadPath 移回上传配置并拆分为前置 / 后置两个开关、移除主工具栏重复图标；v1.5.1 再移除主工具栏的“部署默认分组”动作；v1.5.2 修复 SSH/SCP/SFTP 选项注入漏洞；v1.5.3 把上传进度条改用 ASCII 字符（未解决根因）；v1.5.4 修复进度条真正根因——日志进度行的 `ln progress` class 与任务列表小进度条的 `.progress` 样式冲突，整行被压成 64×5 小条、文字被裁掉，现把 `.progress` 组件样式限定到 `.target-row` 下，本地已重新安装验证通过；v1.5.5 经未签名包本地验证后完成以下改动：面板右键禁用、SFTP 不自动连接与连接/断开/刷新拆分、Ctrl+点击多选保持滚动位置、编辑主机测试连接（未保存表单值）、部署分组本机启动前任务、`Finished at:` 本机时区、运行配置表单中英文切换、移除状态栏按钮、部署页只展示登记的 Easy Deploy 运行配置（新建 / 打开 / 移除记录、运行后推送刷新）、Windows OpenSSH sftp 目录解析修复、热更新缓存文案；v1.5.6 将 SFTP 交互恢复为单击仅选中、双击目录进入（双击远端文件下载）；v1.5.7 远端窗格对齐 OpenIDEA 远程主机树交互（双击/箭头展开折叠、折叠级联、刷新保留展开与选中、折叠全部、目录优先排序、SVG 类型图标、Shift 区间与键盘导航）、本地窗格与远端统一树形、单分隔条比例布局、任务窗口高度把手、操作日志按 IDE 语言中英文输出、设置中新增“默认时区” |

未完成的验证（受环境限制）：

- `openidea-plugin` CLI 仅以 Linux x64 二进制在 Debian 12 容器内运行（本机 Windows 没有独立 CLI 安装）；`check` 与签名打包已通过，但未执行 `openidea-plugin link`，也未在 IDE 中点测 linked 模式。
- 本机装有 OpenIDEA 0.1.62（数据目录 `%APPDATA%\ai.l0ng.openidea`）；v1.1.0 已通过 GUI 实际安装并运行了上传任务（见上表），后续版本（包括 id 改为 `moyisuosheng.easy-deploy` 的 v1.4.0 / v1.5.2 / v1.5.4 / v1.5.5 / v1.5.6 / v1.5.7 签名包）尚未重新安装验证。`plugin.toml` 的字段、能力、设置 schema、菜单命令引用、`runConfigTypes` 声明是参照 IDE 0.1.62 源码规则（`ui_points.rs`、`manifest.rs`、`runConfigForm.tsx` 等）逐项核对的；运行配置与上传配置弹窗的表单逻辑用无头 Chrome 模拟桥接做了交互测试，但 `openidea.runConfig` 真实宿主桥接、Before launch 与 `prepareCommand` 返回等待命令的完整链路尚未在 IDE 中实际运行。
- WSL 验证中的 WSL 内命令由用户在 `docker-desktop` 终端执行（本工具环境禁止直接调用 `wsl.exe`）；SSH / SFTP / SCP 均由 Windows OpenSSH 客户端真实发起。`docker-desktop` 是 Docker Desktop 的内部发行版，更新 / 重置 Docker Desktop 可能清掉其中的 sshd 配置与 `/tmp/ceshi`。
- 尚未通过 IDE 面板验证：Arthas 热更新下载（阿里云 / Maven 网络能力）、部署分组 / 命令任务在 IDE 内的流式日志与通知、导入导出文件对话框、DPAPI 实际加解密（见第 6 节第 10 条）、**v1.3.0 运行配置在 IDE 中的完整链路**（Run/Debug Configurations 对话框渲染、Before launch Maven 任务、`prepareCommand`、Run 控制台日志与退出码、`process:powershell` 等待脚本）、**v1.4.0 上传进度条在 IDE 面板中的实际日志刷新、跨网络大文件探针节奏**以及 **v1.5.0 上传配置前置 / 后置开关的实际执行链路**（包括旧配置迁移与主工具栏图标变化）。建议在 IDE 中的验证顺序：审核权限（确认 `fs.read:~` 与 `process:powershell`）→ 主机（密码 / 记住密码 / 测试连接）→ 命令执行 → 上传配置（编辑弹窗中勾选前置 / 后置“使用本次上传的远端目录作为工作目录”并保存；旧配置重新保存确认开关预填；上传一个 ≥1 MiB 文件观察 `[########------------]` 进度条，或上传 `D:\Downloads\…exe`）→ 并行分组 → **运行配置：添加 Easy Deploy 类型 → 添加部署项 → Before launch 添加 Run Maven Goal（如 `clean package`）→ Run 并检查控制台日志与退出码** → 导出 / 导入 → 热更新。
- 插件市场上架：注册表 PR #968（1.5.2 + 1.5.4）已于 2026-12-21 合并，1.5.4 已进入市场索引；v1.5.7 的注册表 PR #1032 已于 2026-12-23 合并；v1.5.8 的注册表 PR #1061 已于 2026-12-24 合并；**v1.5.11 的注册表 PR #1232 已更新提交（替换原 1.5.10 条目，见 §8.1）**，需等待 `l0ng-ai/openidea-plugins` 维护者审核合并后才会出现在 设置 → 插件 → Available 中（在此之前本地安装请用签名包或按 §3.3 自行打包）。

---

## 8. 开发与调试

```bash
# 单元测试（mock 宿主，不需要 wasm 目标）
cargo test --lib

# 构建 wasm 组件并更新 dist
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/easy_deploy_openidea.wasm dist/plugin.wasm

# 前端语法检查
node --check web/app.js
node --check web/runconfig.js

# 重新生成未签名插件包（dist/moyisuosheng.easy-deploy-1.5.11.oiplugin）
python scripts/pack.py
```

发布签名包（需要官方 `openidea-plugin` CLI 与仓库外的发布者私钥，见 [§3.3 方式 C](#方式-c带发布者签名的正式包发布用)）：

```bash
openidea-plugin pack . --key ~/.openidea-keys/moyisuosheng.key --publisher moyisuosheng \
  --out dist/moyisuosheng.easy-deploy-1.5.11.oiplugin
openidea-plugin check dist/moyisuosheng.easy-deploy-1.5.11.oiplugin
```

- 调试面板：在 IDE 中打开插件面板后，Rust 侧日志通过 `host::log` 输出；任务日志与操作记录同时保存在面板内“任务”区。
- 修改 `plugin.toml` 中视图、命令、能力或 `runConfigTypes` 后需要重新构建；修改 `web/` 下静态文件后按 IDE 的插件重载方式刷新即可（清单中的 `wasm` 路径保持不变）。运行配置表单页 `web/runconfig.html` 由 IDE 以 `?openidea=run-config` 加载，脚本通过 `window.openidea.runConfig` 与 IDE 通信，通过 `window.openidea.postMessage` 与插件的 `Views::handle`（view = `easy-deploy-run`）通信。
- 运行配置的临时日志 / 完成标记位于插件私有目录（`host::fs::plugin_dir()` 管理的目录下的 `run-*.log` / `run-*.done`，与 `easydeploy-askpass.cmd`、Arthas 工具分包同处），排查后可安全删除。
- `Cargo.toml` 中 `wasmparser` 仅用于主机侧测试（校验 `dist/plugin.wasm`），不参与 wasm 产物。
- CI（`.github/workflows/ci.yml`）在 Ubuntu 上运行 `cargo test --lib`、wasm 构建、前端语法检查与打包，不执行签名（私钥不进入仓库）。

### 8.1 发布到 OpenIDEA 插件注册表

OpenIDEA 的默认插件市场索引来自 [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins)。上架步骤：

1. 发布者密钥：`openidea-plugin keygen ~/.openidea-keys/moyisuosheng.key`（只做一次；公钥用于注册，私钥保存在仓库之外并做好备份）。
2. 构建并签名打包（见 §3.3 方式 C），创建 GitHub Release（例如 `v1.5.11`）并上传 `moyisuosheng.easy-deploy-1.5.11.oiplugin`，记录 SHA-256：
   ```bash
   shasum -a 256 dist/moyisuosheng.easy-deploy-1.5.11.oiplugin
   ```
3. 向 `l0ng-ai/openidea-plugins` 提交 PR，新增两个文件：
   - `publishers/moyisuosheng.toml`（首次发布）：发布者名称、owners（GitHub 账号）、公钥；
   - `plugins/moyisuosheng.easy-deploy.toml`：`repository` 指向本仓库，`[[versions]]` 列出每个已发布版本的 `version`、`package`（Release 附件 URL）和 `sha256`。
4. 注册表 CI 会校验 TOML、下载附件核对 SHA-256、运行 `openidea-plugin check` 并验证签名；维护者审核合并后，每小时同步到 OpenIDEA 市场索引，用户在 设置 → 插件 → Available 中即可看到并安装。后续版本只需追加一个 `[[versions]]` 表（保留旧版本以兼容旧 IDE）。

本仓库当前注册表条目格式：

```toml
# publishers/moyisuosheng.toml
name = "moyisuosheng"
owners = ["moyisuosheng"]
keys = ["<openidea-plugin keygen 打印的公钥>"]
revoked-keys = []

# plugins/moyisuosheng.easy-deploy.toml
repository = "https://github.com/moyisuosheng/easy-deploy-openidea"

[[versions]]
version = "1.5.2"
package = "https://github.com/moyisuosheng/easy-deploy-openidea/releases/download/v1.5.2/moyisuosheng.easy-deploy-1.5.2.oiplugin"
sha256 = "4e1e65e5c5641bedbf326a8249097b47cca63e40f4afa0ef0255e978e4c502d0"

[[versions]]
version = "1.5.4"
package = "https://github.com/moyisuosheng/easy-deploy-openidea/releases/download/v1.5.4/moyisuosheng.easy-deploy-1.5.4.oiplugin"
sha256 = "02d1273e4aa00efcf159a58bed003868d7c77907371dd599dffb7bcd24831c80"

[[versions]]
version = "1.5.6"
package = "https://github.com/moyisuosheng/easy-deploy-openidea/releases/download/v1.5.6/moyisuosheng.easy-deploy-1.5.6.oiplugin"
sha256 = "1c1c25fc1e5ee4ee4791ddae63cd999d4f37a9e41049ca7196522ee50796bd95"

[[versions]]
version = "1.5.7"
package = "https://github.com/moyisuosheng/easy-deploy-openidea/releases/download/v1.5.7/moyisuosheng.easy-deploy-1.5.7.oiplugin"
sha256 = "90458781ca27e0d97102668f4b92d0794e0407c9111cdf435cb0afed0fc59b41"
```

（v1.5.8 的条目已随注册表 PR #1061 合并；v1.5.10 因评审指出的混合认证代理链密码隔离问题由 1.5.11 修复，1.5.11 的条目已更新到注册表 PR #1232 中；签名包 `moyisuosheng.easy-deploy-1.5.11.oiplugin` 的 SHA-256 为 `0304de77dcea3d40ec6cfdee3ddadc2dbbf7c3c5befa450c12ca8cbe54bb9790`，见 §8.1。）

上架规则要点：源码仓库公开且使用开源许可、包由该仓库构建、README 说明每个 `process:` / `net:` / 高风险权限的用途、不包含无法由源码构建的混淆或压缩代码。

---

## 9. 许可与致谢

- 本插件以 MIT 许可发布；功能设计、配置模型、日志文案与加密格式来自 [lin2j/easy-deploy](https://github.com/lin2j/easy-deploy)，致谢原作者。
- `vendor/openidea-plugin` 为 OpenIDEA 插件 SDK 副本（Apache-2.0），仅用于离线构建。
- 问题反馈与贡献：<https://github.com/moyisuosheng/easy-deploy-openidea/issues>。
