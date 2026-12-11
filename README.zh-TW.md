# Nico Agents

[English](README.md) | [简体中文](README.zh-CN.md) | 繁體中文 | [日本語](README.ja.md)

**一隻記性很好的小助手。**

單一執行檔，一位長久陪伴你的個人助手。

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

Nico 是執行在你自己伺服器上的個人智慧助手。你透過微信與它對話，它將所有記憶以純文字檔案保存在單一工作區目錄中，並在你離開時自動整理與沉澱記憶。

Rust 原生開發 · 單一執行檔 · 無資料庫 · 無需 Docker · 零遙測。
靜態連結的輕量 Linux 執行檔，閒置記憶體佔用極低，閒置 CPU 接近於零。

> 時刻待命，適時做夢整理記憶。

## 安裝

> 此單行指令用於安裝**已發行的正式版本**。若儲存庫尚未發行版本，安裝指令碼會提示並停止（參閱 [README.md](README.md#releasing)）。

```sh
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

指令碼會自動偵測平台、下載對應發佈套件、驗證官方 SHA-256 校驗碼、原子安裝 `nico` 並啟動互動式設定精靈。無需 Rust 工具鏈、容器環境或 `sudo`。

首次進行互動式安裝時，安裝程式會最先詢問介面語言（支援 `en`、`zh-CN`、`zh-TW`、`ja`，預設英語，絕不依作業系統語系自動切換），之後全程採用所選語言並交棒給 `nico setup`。

安裝目錄依以下優先順序決定：

| 情境 | 安裝目錄 |
| --- | --- |
| 指定了 `--dir` / `NICO_INSTALL_DIR` | 使用指定目錄 |
| 偵測到既有安裝（透過 systemd 單元、`PATH`、`~/.local/bin`、`/usr/local/bin`） | 原地升級，不產生重複副本 |
| 以 `root` 全新安裝（有效 UID 0） | `/usr/local/bin` |
| 以一般使用者全新安裝 | `~/.local/bin` |

安裝完成後，指令碼會確認 `nico` 是否可解析到新版執行檔。若尚未加入 `PATH`，會顯示絕對路徑、目前 shell 可執行的 `export PATH=...` 指令與設定檔建議，絕不自動改動你的 shell 設定檔。若 `root` 使用者的舊版安裝位於 `/root/.local/bin`，會於 `/usr/local/bin` 建立符號連結，不搬移原檔亦不更動服務的 `ExecStart`。

```sh
# 指定介面語言進行安裝
curl -fsSL .../install.sh | bash -s -- --lang zh-TW

# 僅安裝程式，不啟動設定精靈（適合自動化）
curl -fsSL .../install.sh | bash -s -- --no-setup

# 僅安裝並將介面語言寫入設定檔
curl -fsSL .../install.sh | bash -s -- --lang zh-TW --no-setup

# 安裝指定版本
curl -fsSL .../install.sh | bash -s -- --version v0.6.2

# 安裝至自訂目錄
curl -fsSL .../install.sh | bash -s -- --dir /opt/nico/bin
```

環境變數 `NICO_LANG` 亦可於安裝或執行時暫時覆寫語言，但在 `--no-setup` 模式下僅影響該次安裝輸出，不會寫入設定檔。既有安裝升級時會自動沿用 `config.toml` 原先設定的語言。

支援平台：**Linux x86_64 與 aarch64**（靜態 musl 建置，主要驗證目標），以及供 CLI 與前景執行使用的 **macOS x86_64 / aarch64**。目前不支援 Windows。

## 受限網路下的安裝與更新

若下載 GitHub Release 逾時，可使用信任的代理。`ghfast.top` 僅為範例，不是預設來源。以下命令也適用於 v0.4.1/v0.4.2：舊版更新程式無法可靠使用下載鏡像，請以原部署帳號（root 系統服務用 root）執行一次 **v0.6.1 安裝程式**，沿用現有 HOME、XDG 或 `NICO_CONFIG`。首次安裝可省略 `--no-setup` 執行精靈，或稍後執行 `nico setup`。若代理無法提供指令稿，請從可信管道傳入 `install.sh`，並使用相同參數。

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

`--mirror` 為官方下載網址加上代理前綴；若鏡像直接託管檔案，使用 `--download-url <基本網址>`（不含 `/<tag>/<asset>`）。查詢 API 可獨立設定：若 GitHub API 無法連線，使用 `--api-url <儲存庫基本網址>` 或 `nico config set update.api_url '<儲存庫基本網址>'`。Nico 會附加 `/releases/latest` 或 `/releases/tags/<tag>`。上述指定版本安裝不需查詢 API。更新程式未指定下載來源時仍使用 API 提供的資產網址。

`--save-release-source` 僅將明確指定的 HTTP(S) 來源以不可分割的方式寫入現有設定的 `[update]`，不儲存預設。互動安裝會詢問是否儲存（預設否）；非互動流程不會擅自寫入。已儲存的設定供 `nico update` 使用，重新執行安裝程式時仍需指定覆寫來源。

每個更新來源的優先順序獨立：**命令列 > 環境變數（`NICO_RELEASE_API` 或 `NICO_RELEASE_DOWNLOAD`）> 設定檔 > 官方預設**。恢復官方來源也要清除 shell 或自動化環境的覆寫。設定完成後可直接執行 `nico update`，無終端機時用 `nico update --yes`。

```sh
nico update --mirror https://ghfast.top/                    # 只套用於本次更新
nico config set update.download_url 'https://ghfast.top/https://github.com/kenwaytis/nico-agents/releases/download'
nico config get update.api_url
nico config get update.download_url
nico config unset update.api_url
nico config unset update.download_url
unset NICO_RELEASE_API NICO_RELEASE_DOWNLOAD
```

**信任範圍：** 二進位檔和 `SHA256SUMS` 若都出自不可信鏡像，SHA-256 只能確認兩者相符，無法獨立證明發布者。也請確認安裝指令稿的來源。優先使用 HTTPS 和自行管理或已審核的鏡像；Nico 不會停用 TLS 驗證，也不會擅自更換來源。本版本沒有發布簽章。

## 首次執行

`nico setup` 以簡短對話引導你完成設定。若尚未指定或保存語言，會先提示選擇語言，隨後依序設定工作區、模型與憑證、通訊管道、做夢整理與背景服務；每步驟於驗證後立即原子寫入。

按下 Ctrl-C 中斷不會損毀既有設定、憑證或工作區，重新執行會自動沿用已通過驗證的項目。於無終端機環境執行時，精靈會印出目前狀態與待補項目並以結束碼 `3` 結束，絕不阻塞。

## 常用指令

| 指令 | 說明 |
| --- | --- |
| `nico setup` | 互動式設定工作區、模型、通訊管道與服務 |
| `nico status` | 檢視運行狀態、記憶體佔用、連線與做夢進度 |
| `nico doctor` | 診斷安裝與設定；加入 `--network` 發送一次輕量測試請求 |
| `nico config` | 檢視有效設定（另有 `path`、`edit`、`get`、`set`） |
| `nico auth` | 管理憑證（`deepseek`、`openai`、`ilink`、`status`） |
| `nico chat` | 於終端機與 Nico 對話（互動模式或單筆訊息） |
| `nico serve` | 於前景啟動微信接收迴圈 |
| `nico start` / `stop` / `restart` | 控制背景服務 |
| `nico logs` | 檢視服務記錄（`--follow`、`--lines N`） |
| `nico service` | 安裝、啟用、停用或移除服務（`install`、`enable`、`disable`、`uninstall`、`status`、`logs`） |
| `nico update` | 更新至最新穩定版本（`--check`、`--version`、`--yes`） |
| `nico uninstall` | 解除安裝程式並保留資料（`--purge` 一併清除資料） |
| `nico dream` | 立即執行一次做夢記憶整理（`--force`） |
| `nico model` | 為 Awake/Dreaming/Compaction 選擇模型（`set`、`inherit`、`--role`、`--json`） |
| `nico effort` | 檢視或修改思考強度（`<檔位>`、`auto`、`--role`、`--json`） |
| `nico skills` | 管理 Agent Skills（`list`、`show`、`validate`、`install`、`enable`、`disable`、`remove`、`migrate`） |
| `nico workspace` | 檢視或初始化工作區 |
| `nico quarantine` | 檢視結果未確認的隔離訊息 |

所有指令均支援 `--help`；`--lang <code>`、`--no-color` 與 `--ascii` 為全域選項；`status` 與 `doctor` 提供 `--json` 機器可讀輸出。
結束碼：`0` 成功、`1` 執行期錯誤、`2` 用法錯誤、`3` 尚需初始化設定。

## 模型選擇與思考強度

Awake、Dreaming 與 Compaction 各自解析自己的模型與思考強度。有哪些模型、每個模型接受哪些檔位，完全以供應商模型目錄為準，Nico 不會憑空發明檔位。

```sh
nico model                               # 為 Awake 選擇模型與思考強度
nico model --role dream                  # 為 Dreaming 選擇（compaction 同理）
nico model set deepseek/deepseek-flash --effort high
nico model set openai/gpt-6.2-sol --effort max --role compaction
nico model inherit --role dream          # 恢復繼承 Awake 的模型
nico effort                              # 檢視或選擇 Awake 的思考強度
nico effort max                          # 明確檔位
nico effort auto                         # 沿用模型自身預設
nico model --json                        # 機器可讀的全部用途狀態
```

`provider`、`model` 與 `effort` 會作為**一次原子設定變更**寫入，讀取方絕不會看到新模型配舊供應商的中間狀態。目錄未列出的模型或檔位會連同支援清單一起回報，而不是被寫入或送出；能力中繼資料未知的模型仍允許手動設定。`auto` 不送出協定欄位，由供應商套用自身預設策略（已知時會在狀態中顯示實際生效值）。

Nico 執行期間同樣可以切換，終端機對話與已授權的微信 owner 均可使用：

```text
/model                     目前模型 + 帶編號的可用模型清單
/model 2                   切換到清單中的 2 號（綁定該次清單快照）
/model openai/gpt-6.2-sol  跨供應商切換
/effort                    目前值 + 該模型支援的檔位
/effort high               明確檔位（DeepSeek 另支援 `none` = 關閉思考）
/effort auto               沿用模型自身預設
```

執行時指令由 Runtime 直接解析，不經過模型：不消耗推理額度，在目前模型不可用或額度耗盡時仍然有效，也絕不會進入對話歷史或 Dreaming 經驗。預設只修改 Awake，下一則訊息生效，重新啟動後仍然有效。執行中的任務保持啟動時的模型；崩潰恢復的任務沿用原模型，恢復的工具結果絕不會被歸到未產生它的供應商名下。

`nico status` 與 `nico config` 顯示設定的思考強度，並在可離線確定時顯示實際生效值；`nico doctor` 會回報所選模型不支援的檔位並給出修復指令。環境變數（`NICO_PROVIDER`、`NICO_MODEL`、`NICO_REASONING_EFFORT` 以及 `NICO_DREAM_*` / `NICO_CONTEXT_COMPACTION_*`）仍然優先於檔案設定，並會被明確標註，而不會被誤報為檔案設定。

## 語言優先順序與邊界

介面語言依以下優先順序解析：

1. CLI 參數 `--lang <code>`（僅限目前行程）
2. 環境變數 `NICO_LANG`（僅限目前行程）
3. `config.toml` 中的 `language`（持久化設定）
4. 預設英語 `en`（不依系統 Locale 自動決定）

執行 `nico config set language <en|zh-CN|zh-TW|ja>` 變更設定後，確認訊息會立即以新語言顯示。即使設定檔不完整或損毀，`nico --help`、`config path` 與修復指令依然可正常操作。

**明確邊界：** 介面語言僅涵蓋人類可讀的 CLI、安裝程式、狀態面板、錯誤與系統通知；絕不會更改或翻譯工作區文件（`AGENTS.md`、`SOUL.md`、`USER.md`、`MEMORY.md`、`DREAM.md`）、技能（Skills）、對話紀錄、模型回覆內容或 JSON 欄位與協定名稱。

## 設定檔範例

預設位於 `~/.config/nico-agents/config.toml`（或 `$XDG_CONFIG_HOME` / `NICO_CONFIG`），環境變數優先於設定檔。CLI、安裝精靈與執行中的接收器（`/model`）同時修改時，會透過相鄰的 `config.toml.lock` 依序處理，該檔案絕不會被當作設定讀取。

```toml
language = "zh-TW"             # "en"、"zh-CN"、"zh-TW" 或 "ja"
provider = "deepseek"          # 或 "openai"
model = "deepseek-chat"
reasoning_effort = "auto"      # auto 表示沿用模型自身預設；也可填該模型支援的檔位
timeout_secs = 120

home = "/home/you/.local/state/nico"                        # 執行期狀態目錄
workspace = "/home/you/.local/share/nico-agents/workspace"   # 工作區文件目錄
# sessions = "<workspace>/sessions"                          # 預設位置

[context]
window_tokens = "auto"         # 動態發現模型視窗；明確整數僅覆蓋主模型（Awake）
core_token_budget = 6000
document_bytes = 12288
skills_index_bytes = 4000

[models]
cache_ttl_secs = 86400         # 模型目錄本機快取更新週期（秒，預設 24 小時）

# 可選：依供應商與模型 ID 覆蓋能力（優先順序高於 context.window_tokens 與動態目錄）
# [models.deepseek."deepseek-flash"]
# context_window = 1048576
# max_output_tokens = 393216

[context.compaction]
enabled = true
threshold = 0.75               # 上下文接近可用視窗 75% 時自動壓縮
target_ratio = 0.30            # 壓縮後目標占用約 30%
# provider = "deepseek"        # 選填：獨立壓縮模型
# model = "deepseek-chat"
# reasoning_effort = "low"     # 可選：壓縮思考強度；未設定時繼承

[dream]
enabled = true
schedule = "04:00"             # 每日日切與 Dreaming 本機時間（HH:MM）
timezone = "local"             # "local"、IANA 時區（如 "Asia/Taipei"）或 "+08:00"
idle_secs = 300
experience_page_bytes = 65536  # 分頁讀取大小（不再限制單次總量）
# reasoning_effort = "high"     # 可選：Dreaming 思考強度；未設定時繼承 Awake
```

`nico config set <key> <value>` 僅就地更新目標欄位，完整保留註解與未知欄位。

## 檔案與目錄位置

| 路徑 | 內容 | 權限 |
| --- | --- | --- |
| `~/.config/nico-agents/config.toml` | 設定檔（絕不存放機密金鑰） | 0644 |
| `~/.local/share/nico-agents/workspace/` | 人格、記憶、知識、技能與 `sessions/` | 0700 |
| `~/.local/share/nico-agents/credentials/` | 模型金鑰、OAuth 權杖、iLink 狀態與隔離區 | 0700 / 0600 |
| `~/.local/state/nico/` | 做夢檢查點、執行紀錄、鎖定檔與狀態檔 | 0700 |

## 設計特性與安全性

- **模型選擇與思考強度控制（v0.6.2）**：以 `nico model` / `nico effort` 分別為 Awake、Dreaming 與 Compaction 選擇模型與思考強度，也可在終端機或微信中以 `/model`、`/effort` 執行時切換——不消耗模型呼叫、無需重新啟動、不建立新會話。可用檔位以供應商模型目錄為準，`auto` 沿用模型自身預設；從其他模型繼承的思考強度絕不會直接轉送給不支援它的模型。詳見 [模型選擇與思考強度](#模型選擇與思考強度)。
- **動態模型發現與本機目錄快取（v0.6.1）**：堅持 **The provider is the source of truth for model capabilities**，動態接入 DeepSeek `GET /models` 與 OpenAI ChatGPT/Codex 訂閱管道 `GET /codex/models`，將能力中繼資料原子快取至 `<state>/models/<provider>.json`（絕不儲存憑證，支援 24 小時自動更新、失敗退避、損毀自動重建與作用域隔離）。Awake、Dreaming 與 Compaction 各自獨立解析有效上下文視窗與能力；新增 `nico models [--refresh] [--provider ...] [--json]`，並在安裝精靈中即時顯示供應商模型目錄。若曾在 v0.6.0 手動固定 `context.window_tokens`，可執行 `nico config set context.window_tokens auto` 恢復自動識別。
- **持續執行架構與自動上下文壓縮（v0.6.0）**：遵循 **Bound the context, not the agent**，徹底移除模型／工具呼叫次數與固定上下文截斷上限；Awake 與 Dreaming 共用模型視窗感知的自動 Context Compaction（附加寫入 Compaction Record、完整保留原始歷史、支援獨立壓縮模型與 `nico compact` / `/compact`）、增量崩潰恢復（對具外部副作用操作絕不盲目重放）、跨行程取消（`nico task cancel`）以及依日曆時間運作的每日 Session Rotation（預設每日 `04:00`）。
- **Everything is Doc**：記憶、身份、技能與對話紀錄皆為開放的 Markdown 與 JSONL 檔案，無需執行程式即可檢視與備份。
- **標準 Agent Skills 與程序性學習（v0.5.0）**：`skills/` 是 Nico 遵循開放 [Agent Skills 標準](https://agentskills.io/specification) 的程序性記憶，支援三層漸進式揭露、`/skill <名稱>` 明確啟用、唯讀外部技能（`imported-skills/` 與 `[skills].extra_dirs`），並與 Dreaming 深度整合，從真實經歷中持續習得、精進、整合、分化與可恢復封存（`skills/.archived/`）。詳見 [SKILLS.md](SKILLS.md)。
- **四項通用工具（v0.4.0）**：`bash`、`read`（純文字分頁與圖片多模態輸入）、`write`（原子建立新檔，不覆寫既有內容）與 `edit`（多處精確替換並保留換行、BOM 與權限）。
- **明確的 OS 帳戶信任邊界**：工具以部署使用者權限執行；憑證獨立存放於工作區外，並自子行程環境變數中移除機密金鑰；每個 shell 指令皆於獨立行程群組中執行以便於逾時或取消時確實中止。
- **系統服務與更新回復**：支援 root 系統單元與一般使用者 systemd 單元；`nico update` 內建 SHA-256 驗證、啟動檢查、原子切換及失敗自動還原至 `nico.prev`。

## 開發與驗證

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
python3 scripts/sync-installer-i18n.py --check
cargo test --all-targets
cargo build --release
sh scripts/test-install.sh
cargo test --test live_provider_smoke -- --ignored --test-threads=1
                                 # 真實 Provider 冒煙測試（需要憑證，會消耗少量額度）
```

完整架構決策、測試與變更歷史請參閱 [ARCHITECTURE.md](ARCHITECTURE.md)、[AGENTS.md](AGENTS.md)、[CHANGELOG.md](CHANGELOG.md) 與英文原版 [README.md](README.md)。

## 網路工具

清醒模式下，`web_search` 和 `web_fetch` 透過 DeepSeek 官方獨立 API 搜尋與閱讀公開網頁，與主模型無關；Dreaming 不提供這兩項工具。已有 DeepSeek API Key 時預設啟用；使用 OpenAI 時也可在 `nico setup` 新增，或執行 `nico auth deepseek`。執行 `nico config set web.enabled false` 停用，修改後重新啟動服務。`nico status` 和 `nico doctor` 僅檢查本機設定，不發出網路工具請求。

DeepSeek 會收到搜尋詞或 URL；搜尋詞、URL 和結果可能進入本機對話及模型上下文。請勿提交私人資訊或含權杖的 URL。依 [DeepSeek 官方計費說明](https://api-docs.deepseek.com/zh-cn/guides/search/#billing)，搜尋和擷取各為每千次有結果的成功請求人民幣 5 元，與模型用量分開計費。
