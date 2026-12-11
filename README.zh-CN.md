# Nico Agents

[English](README.md) | 简体中文 | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md)

**一只记性很好的小助手。**

单一二进制文件，一个长期陪伴你的个人助手。

```text

⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢠⡞⠕⣄⠀⠀⠀⠀⠀⠀⠀⠀⢀⡔⠝⣦⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡼⡂⠅⡚⣆⡤⠖⡋⠍⡓⠦⣄⡞⡂⠅⡺⡄⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡇⣿⡕⡊⠝⣆⠅⡂⠅⡂⢅⡞⠍⡒⣽⡇⡇⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢸⣽⠋⢹⡆⠅⡚⡅⡂⠅⡂⡝⡂⠅⣾⠉⢻⣽⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣸⣗⡋⠅⡂⠅⡂⢵⡂⠅⣲⠅⡂⠅⡂⠍⡓⠿⡀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡜⡟⠟⡂⠅⣂⣅⣂⠭⡇⠅⡯⢅⣂⣅⡂⠅⡂⠅⡟⡄⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⢨⠅⡓⠏⡋⢍⡃⠅⡂⠅⡂⠅⡂⠅⡂⠅⣋⠍⡋⠗⡃⢭⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⡃⠅⡆⠅⡂⠁⠂⠅⡂⠀⠂⠅⠂⠀⡂⠅⠂⠁⡂⠅⡆⠅⡃⠀
⠀⠀⠀⠀⠀⠀⠀⠀⢰⡃⣗⠁⠁⡂⠀⠀⠅⠀⠀⠀⠃⠀⠀⠀⠅⠀⠀⡂⠁⢑⡇⣳⠀
⠀⠀⠀⠀⠀⠀⠀⠀⢸⣒⢽⠀⡇⠲⠚⠉⠉⠓⠆⠀⠀⠀⠖⠋⠉⠙⠲⠂⡇⢸⢕⣺⠀
⠀⠀⠀⠀⠀⠀⠀⠀⡇⣺⠅⣷⢡⡶⠟⢛⡛⠻⣶⠀⠀⠠⣶⠞⢛⡳⢶⣤⢱⡇⢽⡂⡇
⠀⠀⠀⠀⠀⠀⠀⠀⡇⣺⠅⣿⠀⠑⠢⠿⠷⠚⠁⠀⠀⠀⠈⠑⠿⠗⠋⠀⢸⡇⢽⡂⡇
⠀⠀⠀⠀⠀⠀⠀⠀⡇⣺⠅⣺⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣸⡂⢽⡂⡇
⠀⠀⠀⠀⠀⠀⠀⠀⢱⡺⡅⣺⠵⡤⡄⠀⠀⠀⠀⠀⠁⠀⠀⠀⠀⠀⡤⡴⢽⡂⡽⣲⠁
⠀⠀⠀⠀⠀⠀⠀⠀⢸⡂⡇⡂⡇⣣⡀⠀⠀⠀⠙⠒⠓⠚⠁⠀⠀⠀⣠⡃⡇⡂⡇⣺⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠘⡆⢧⡂⠇⡂⠕⣄⡀⠀⠀⠀⠀⠀⠀⠀⣀⡔⠅⡂⠇⣢⠇⡞⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠱⡍⡂⠅⡂⠅⡂⠍⡓⡖⡒⠖⡒⡖⡋⠅⡂⠅⡂⠅⡊⡵⠁⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠙⠒⠅⢦⣥⠦⡥⣖⢇⡂⡅⣂⢗⡦⡥⢦⣥⠆⠕⠚⠁⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⣀⠤⠒⠉⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠉⠑⠢⢄⡀⠀
```

Nico 是运行在你自己服务器上的个人智能助手。你通过微信与它对话，它将自己记住的一切都作为文件保存在同一个工作区目录中，并在你离开期间自主整理这些记忆。

Rust 原生实现 · 单一二进制 · 无需数据库 · 无需 Docker · 无任何遥测。
静态链接的轻量 Linux 二进制文件，空闲内存极低，空闲 CPU 占用接近于零。

> 始终在线，偶尔做梦整理记忆。

## 安装

> 该一键命令用于安装**已发布的版本**。如果本仓库尚未发布版本，安装脚本会提示并停止（参见 [README.md](README.md#releasing) 的发布流程）。

```sh
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

这一条命令会自动识别运行平台、下载对应版本、校验官方发布的 SHA-256、安装 `nico` 并启动交互式初始化向导。无需 Rust 工具链、容器运行时或 `sudo`。

全新交互式安装时，安装器会首先询问界面语言（支持 `en`、`zh-CN`、`zh-TW`、`ja`，默认英语，绝不根据系统 Locale 自动切换），随后全程使用所选语言，并将其传递给 `nico setup`。

安装目录按以下优先级确定：

| 场景 | 安装目录 |
| --- | --- |
| 指定了 `--dir` / `NICO_INSTALL_DIR` | 使用指定目录 |
| 已有安装（通过 systemd 单元、`PATH`、`~/.local/bin`、`/usr/local/bin` 检测） | 原地升级，不产生第二份副本 |
| `root` 用户全新安装（有效 UID 0） | `/usr/local/bin` |
| 普通用户全新安装 | `~/.local/bin` |

安装完成后，脚本会检查 `nico` 是否已正确解析到新二进制文件。如果尚未在 `PATH` 中，会打印完整绝对路径、当前 shell 可用的 `export PATH=...` 命令以及一条配置文件建议，绝不擅自修改你的 shell 配置文件。若 `root` 用户的旧版安装位于 `/root/.local/bin`，脚本会在 `/usr/local/bin` 创建软链接，原二进制与服务 `ExecStart` 路径保持不变，且绝不覆盖已有的其他程序。

```sh
# 指定界面语言安装
curl -fsSL .../install.sh | bash -s -- --lang zh-CN

# 仅安装二进制，不启动交互式配置（适合自动化）
curl -fsSL .../install.sh | bash -s -- --no-setup

# 仅安装且持久化界面语言
curl -fsSL .../install.sh | bash -s -- --lang zh-CN --no-setup

# 安装指定版本
curl -fsSL .../install.sh | bash -s -- --version v0.6.2

# 安装到自定义目录
curl -fsSL .../install.sh | bash -s -- --dir /opt/nico/bin
```

`NICO_LANG` 环境变量同样可在安装或运行命令时临时指定语言，但 `--no-setup` 时仅作用于当次安装过程，不写入持久化配置。升级已有安装时会自动沿用 `config.toml` 中已保存的语言设置。

支持平台：**Linux x86_64 与 aarch64**（静态 musl 构建，主要验证目标），以及用于命令行和前台运行的 **macOS x86_64 / aarch64**。暂不支持 Windows。

## 受限网络下的安装与更新

中国大陆 VPS 若下载 GitHub Release 超时，可使用你信任的代理。`ghfast.top` 仅为示例，绝非默认源。以下命令也适用于从 v0.4.1/v0.4.2 迁移：旧版更新器不能可靠使用下载镜像，请以原部署账号（root 系统服务用 root）运行一次 **v0.6.1 安装器**，沿用现有 HOME、XDG 或 `NICO_CONFIG`，原地升级。首次安装可去掉 `--no-setup` 启动向导，或稍后运行 `nico setup`。若代理无法提供脚本，先从可信网络传入 `install.sh`，再使用相同安装参数。

```sh
(
  set -eu
  mirror=https://ghfast.top
  installer=$(mktemp)
  trap 'rm -f "$installer"' EXIT
  curl -fL --connect-timeout 8 --max-time 60 --retry 2 \
    "$mirror/https://raw.githubusercontent.com/kenwaytis/nico-agents/v0.6.2/install.sh" \
    -o "$installer"
  bash "$installer" --version v0.6.2 --mirror "$mirror" --save-release-source --no-setup
  nico --version
  nico config get update.download_url
  nico update --check
)
```

`--mirror` 为官方下载基址加上代理前缀；若镜像直接托管文件，用 `--download-url <基址>`（不含 `/<tag>/<asset>`）。查询 API 独立：若 GitHub API 也不可达，可用 `--api-url <仓库基址>` 或 `nico config set update.api_url '<仓库基址>'`，Nico 会追加 `/releases/latest` 或 `/releases/tags/<tag>`。上面的固定版本安装不依赖 API；更新器未配置下载源时仍使用 API 提供的资源地址。

`--save-release-source` 仅把显式指定的 HTTP(S) 源原子写入现有配置的 `[update]`，不保存默认值。交互安装会询问是否保存（默认否），非交互安装未经显式授权不会写入。此处保存的配置供 `nico update` 使用；安装器再次运行时须重新传入需要的覆盖项。

每个更新源分别按 **CLI 参数 > 环境变量（`NICO_RELEASE_API` 或 `NICO_RELEASE_DOWNLOAD`）> 配置文件 > 官方默认** 生效。下面展示临时使用、持久化、查看及清除；恢复官方源时也要清除 shell 或自动化中的临时覆盖。配置完成后，平时直接执行 `nico update`，无终端时用 `nico update --yes`。

```sh
nico update --mirror https://ghfast.top/                    # 仅本次更新
nico config set update.download_url 'https://ghfast.top/https://github.com/kenwaytis/nico-agents/releases/download'
nico config get update.api_url
nico config get update.download_url
nico config unset update.api_url
nico config unset update.download_url
unset NICO_RELEASE_API NICO_RELEASE_DOWNLOAD
```

**信任边界：** 如果二进制与 `SHA256SUMS` 均来自不可信镜像，SHA-256 只能检查两者是否匹配，不能独立证明发布者身份。安装脚本来源也必须可信。优先选用 HTTPS 和自己控制或已审核的镜像；Nico 不会关闭 TLS 验证或自行切换第三方源。本版本未实现发布签名。

## 首次运行

`nico setup` 是一段简短的对话式配置。若安装器未预先传入语言且尚未存在配置，会先询问界面语言，随后完成工作区、模型与凭据、微信/终端渠道、做梦整理及后台服务配置；每项配置在校验通过后立即原子写入。

中断配置（Ctrl-C）不会损坏已有配置、凭据或工作区，重新运行会自动复用已验证的有效项。无交互终端时，`setup` 会打印当前配置情况、缺少项与手动命令提示，并以退出码 `3` 退出，绝不挂起等待。

## 常用命令

| 命令 | 用途 |
| --- | --- |
| `nico setup` | 交互式配置工作区、模型、渠道与服务 |
| `nico status` | 查看运行状态、内存占用、渠道及做梦整理情况 |
| `nico doctor` | 检查安装与配置；传入 `--network` 发送一次轻量实时测试请求 |
| `nico config` | 查看生效配置（另有 `path`、`edit`、`get`、`set`） |
| `nico auth` | 管理模型与渠道凭据（`deepseek`、`openai`、`ilink`、`status`） |
| `nico chat` | 在终端与 Nico 对话（交互模式或单条消息） |
| `nico serve` | 在前台运行微信消息接收循环 |
| `nico start` / `stop` / `restart` | 控制后台服务 |
| `nico logs` | 查看服务日志（`--follow`、`--lines N`） |
| `nico service` | 安装、启用、停用或卸载 systemd 服务（`install`、`enable`、`disable`、`uninstall`、`status`、`logs`） |
| `nico update` | 更新到最新稳定版（`--check`、`--version`、`--yes`） |
| `nico uninstall` | 卸载程序但保留数据（`--purge` 一并清除所有数据） |
| `nico dream` | 立即手动执行一次“做梦”记忆整理（`--force`） |
| `nico model` | 为 Awake/Dreaming/Compaction 选择模型（`set`、`inherit`、`--role`、`--json`） |
| `nico effort` | 查看或修改思考强度（`<档位>`、`auto`、`--role`、`--json`） |
| `nico skills` | 管理 Agent Skills（`list`、`show`、`validate`、`install`、`enable`、`disable`、`remove`、`migrate`） |
| `nico workspace` | 查看或初始化工作区 |
| `nico quarantine` | 查看发送结果不确定的隔离消息 |

所有命令均支持 `--help`；`--lang <code>`、`--no-color` 与 `--ascii` 为全局选项；`status` 和 `doctor` 支持 `--json` 机器可读输出。
退出码：`0` 成功，`1` 运行错误，`2` 用法错误，`3` 需要初始化配置。

## 模型选择与思考强度

Awake、Dreaming 与 Compaction 各自解析自己的模型与思考强度。有哪些模型、每个模型接受哪些档位，完全以供应商模型目录为准，Nico 不会凭空发明档位。

```sh
nico model                               # 为 Awake 选择模型与思考强度
nico model --role dream                  # 为 Dreaming 选择（compaction 同理）
nico model set deepseek/deepseek-flash --effort high
nico model set openai/gpt-6.2-sol --effort max --role compaction
nico model inherit --role dream          # 恢复继承 Awake 的模型
nico effort                              # 查看或选择 Awake 的思考强度
nico effort max                          # 显式档位
nico effort auto                         # 沿用模型自身默认
nico model --json                        # 机器可读的全部用途状态
```

`provider`、`model` 与 `effort` 会作为**一次原子配置变更**写入，读取方绝不会看到新模型配旧供应商的中间状态。目录未列出的模型或档位会连同支持列表一起报告，而不是被写入或发送；能力元数据未知的模型仍允许手动配置。`auto` 不发送协议字段，由供应商套用自身默认策略（已知时会在状态中显示实际生效值）。

Nico 运行期间同样可以切换，终端对话与已授权的微信 owner 均可用：

```text
/model                     当前模型 + 带编号的可用模型列表
/model 2                   切换到列表中的 2 号（绑定该次列表快照）
/model openai/gpt-6.2-sol  跨供应商切换
/effort                    当前值 + 该模型支持的档位
/effort high               显式档位（DeepSeek 还支持 `none` = 关闭思考）
/effort auto               沿用模型自身默认
```

运行时命令由 Runtime 直接解析，不经过模型：不消耗推理额度，在当前模型不可用或额度耗尽时仍然有效，也绝不会进入对话历史或 Dreaming 经验。默认只修改 Awake，下一条消息生效，重启后仍然有效。正在运行的任务保持启动时的模型；崩溃恢复的任务沿用原模型，恢复的工具结果绝不会被归到未产生它的供应商名下。

`nico status` 与 `nico config` 显示配置的思考强度，并在可离线确定时显示实际生效值；`nico doctor` 会报告所选模型不支持的档位并给出修复命令。环境变量（`NICO_PROVIDER`、`NICO_MODEL`、`NICO_REASONING_EFFORT` 以及 `NICO_DREAM_*` / `NICO_CONTEXT_COMPACTION_*`）仍然优先于文件配置，并会被明确标注，而不会被误报为文件配置。

## 语言与边界

软件界面语言优先级：

1. CLI 参数 `--lang <code>`（仅当前进程有效）
2. 环境变量 `NICO_LANG`（仅当前进程有效）
3. `config.toml` 中的 `language`（持久化设置）
4. 默认英语 `en`（不随操作系统 Locale 自动变化）

使用 `nico config set language <en|zh-CN|zh-TW|ja>` 修改持久化界面语言后，确认提示会立即以新语言显示；`nico --help`、`config path` 及修复性命令即使在配置文件不完整或损坏时依然可用。

**严格边界：** 界面语言**只控制人类可见的 CLI、安装器、状态输出、错误与系统提示**。它绝不会改写或翻译工作区文档（`AGENTS.md`、`SOUL.md`、`USER.md`、`MEMORY.md`、`DREAM.md`）、技能（Skills）、历史会话、模型回复内容或 JSON 字段与机器协议。

## 配置说明

配置文件位于 `~/.config/nico-agents/config.toml`（或 `$XDG_CONFIG_HOME` / `NICO_CONFIG`），环境变量可覆盖文件配置。CLI、安装向导与运行中的接收器（`/model`）并发修改时会通过相邻的 `config.toml.lock` 串行化，该文件绝不会被当作配置读取。

```toml
language = "zh-CN"             # "en"、"zh-CN"、"zh-TW" 或 "ja"
provider = "deepseek"          # 或 "openai"
model = "deepseek-chat"
reasoning_effort = "auto"      # auto 表示沿用模型自身默认；也可填该模型支持的档位
timeout_secs = 120

home = "/home/you/.local/state/nico"                        # 运行时状态目录
workspace = "/home/you/.local/share/nico-agents/workspace"   # 工作区文档目录
# sessions = "<workspace>/sessions"                          # 默认位置

[context]
window_tokens = "auto"         # 动态发现模型窗口；显式整数仅覆盖主模型（Awake）
core_token_budget = 6000
document_bytes = 12288
skills_index_bytes = 4000

[models]
cache_ttl_secs = 86400         # 模型目录本地缓存刷新周期（秒，默认 24 小时）

# 可选：按供应商与模型 ID 精细覆盖能力（优先级高于 context.window_tokens 与动态目录）
# [models.deepseek."deepseek-flash"]
# context_window = 1048576
# max_output_tokens = 393216

[context.compaction]
enabled = true
threshold = 0.75               # 上下文接近可用窗口 75% 时自动压缩
target_ratio = 0.30            # 压缩目标占用约 30%
# provider = "deepseek"        # 可选：独立压缩模型
# model = "deepseek-chat"
# reasoning_effort = "low"     # 可选：压缩思考强度；未设置时继承

[dream]
enabled = true
schedule = "04:00"             # 每日日切与 Dreaming 本地时间（HH:MM）
timezone = "local"             # "local"、IANA 时区（如 "Asia/Shanghai"）或 "+08:00"
idle_secs = 300
experience_page_bytes = 65536  # 分页读取大小（不再限制单次总量）
# reasoning_effort = "high"     # 可选：Dreaming 思考强度；未设置时继承 Awake
```

通过 `nico config set <key> <value>` 修改时仅原地更新对应键值，保留文件中已有注释与未知字段。

## 目录结构

| 路径 | 内容 | 权限 |
| --- | --- | --- |
| `~/.config/nico-agents/config.toml` | 配置文件（绝不存储密钥） | 0644 |
| `~/.local/share/nico-agents/workspace/` | 人格、记忆、知识、技能与 `sessions/` | 0700 |
| `~/.local/share/nico-agents/credentials/` | 模型密钥、OAuth 令牌、iLink 状态、隔离消息 | 0700 / 0600 |
| `~/.local/state/nico/` | 做梦整理检查点、运行记录、锁与实时运行状态 | 0700 |

## 核心特性与安全模型

- **模型选择与思考强度控制（v0.6.2）**：用 `nico model` / `nico effort` 分别为 Awake、Dreaming 与 Compaction 选择模型与思考强度，也可在终端或微信中用 `/model`、`/effort` 运行时切换——不消耗模型调用、无需重启、不新建会话。可用档位以供应商模型目录为准，`auto` 沿用模型自身默认；从一个模型继承的思考强度绝不会被直接转发给不支持它的模型。详见 [模型选择与思考强度](#模型选择与思考强度)。
- **动态模型发现与本地目录缓存（v0.6.1）**：坚持 **The provider is the source of truth for model capabilities**，动态接入 DeepSeek `GET /models` 与 OpenAI ChatGPT/Codex 订阅渠道 `GET /codex/models`，将能力元数据原子缓存至 `<state>/models/<provider>.json`（绝不保存凭据，支持 24 小时自动刷新、失败退避、损坏自动重建与作用域隔离）。Awake、Dreaming 与 Compaction 独立解析各自模型的有效上下文窗口与能力；新增 `nico models [--refresh] [--provider ...] [--json]`，并在安装引导中实时展示供应商模型目录。若曾在 v0.6.0 手动固定 `context.window_tokens`，可运行 `nico config set context.window_tokens auto` 恢复自动识别。
- **持续运行架构与自动上下文压缩（v0.6.0）**：遵循 **Bound the context, not the agent**，彻底移除模型/工具调用次数与固定上下文截断上限；Awake 与 Dreaming 共用模型窗口感知的自动 Context Compaction（追加写 Compaction Record、保留完整原始历史、支持独立压缩模型与 `nico compact` / `/compact`）、增量崩溃恢复（对外部副作用操作拒绝盲目重放）、跨进程取消（`nico task cancel`）以及基于本地日历时间的每日 Session Rotation（默认每日 `04:00`）。
- **Everything is Doc（万物皆文档）**：所有长期状态与对话记录均以开放的 Markdown 与 JSONL 文件存放，无需 Nico 运行即可直接阅读与编辑。
- **标准 Agent Skills 与程序性学习（v0.5.0）**：`skills/` 是 Nico 遵循开放 [Agent Skills 标准](https://agentskills.io/specification) 的程序性记忆，支持三层渐进式披露、`/skill <名称>` 显式激活、只读外部技能（`imported-skills/` 与 `[skills].extra_dirs`），并与 Dreaming 深度整合实现持续习得、精进、整合、分化与可恢复归档（`skills/.archived/`）。详见 [SKILLS.md](SKILLS.md)。
- **四个通用工具（v0.4.0）**：`bash`、`read`（支持文本分页与图片多模态输入）、`write`（原子排他新建，不覆盖已有文件）与 `edit`（多区域精确替换并保留换行符、BOM 与权限）。
- **显式 OS 账户信任边界**：工具进程继承运行 Nico 的 OS 账户权限；敏感凭据文件存储在工作区之外并从子 shell 环境中剥离，子进程在独立进程组运行以保证超时或取消时可靠清理。
- **后台服务与安全更新**：Linux 下自动匹配 root 系统级 systemd 单元或普通用户级单元；`nico update` 进行 SHA-256 校验、运行前自检、原子切换及失败自动回滚（保留 `nico.prev`）。

## 开发与验证

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
python3 scripts/sync-installer-i18n.py --check
cargo test --all-targets
cargo build --release
sh scripts/test-install.sh
cargo test --test live_provider_smoke -- --ignored --test-threads=1
                                 # 真实 Provider 冒烟测试（需要凭据，会消耗少量额度）
```

更多架构决策与完整细节请参阅 [ARCHITECTURE.md](ARCHITECTURE.md)、[AGENTS.md](AGENTS.md)、[CHANGELOG.md](CHANGELOG.md) 与英文原版 [README.md](README.md)。

## 联网工具

清醒模式下，`web_search` 和 `web_fetch` 通过 DeepSeek 官方独立 API 搜索和读取公开网页，与主模型无关，Dreaming 不提供这两个工具。已有 DeepSeek API Key 默认启用；使用 OpenAI 时也可在 `nico setup` 中单独添加，或运行 `nico auth deepseek`。使用 `nico config set web.enabled false` 关闭，修改后重启服务。`nico status` 和 `nico doctor` 只检查本地配置，不发起联网工具请求。

DeepSeek 接收搜索词或 URL；查询、URL 和结果可进入本地会话与模型上下文。请勿提交隐私信息或带令牌的 URL。根据 [DeepSeek 官方计费说明](https://api-docs.deepseek.com/zh-cn/guides/search/#billing)，搜索和抓取各为每千次有结果的成功请求 5 元，与模型用量另计。
