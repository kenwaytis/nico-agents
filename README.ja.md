# Nico Agents

[English](README.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | 日本語

**記憶力のよい小さなエージェント。**

1 つのバイナリで動く、あなた専用の常駐パーソナルエージェント。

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

Nico はあなた自身のサーバーで動く小さなパーソナルエージェントです。WeChat で会話をし、覚えたことをすべて 1 つのディレクトリ内のファイルとして保管し、あなたが離れているあいだに記憶を自律的に整理します。

Rust ネイティブ · 単一バイナリ · データベース不要 · Docker 不要 · テレメトリなし。
静的リンクされた軽量 Linux バイナリで、待機時のメモリ使用量はごく小さく、CPU 消費もほぼゼロです。

> いつもそばにいて、ときどき夢を見て記憶を整理する。

## インストール

> このワンライナーは**公開済みリリース**をインストールします。リリースがまだ存在しない場合、インストーラーはその旨を伝えて停止します（[README.md](README.md#releasing) を参照）。

```sh
curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
```

環境を自動判定し、対応アーカイブをダウンロードして公開 SHA-256 を検証したうえで `nico` を配置し、対話形式の初期設定ウィザードを起動します。Rust ツールチェインやコンテナランタイム、`sudo` は不要です。

新規の対話インストールでは、最初に表示言語を選択できます（`en`、`zh-CN`、`zh-TW`、`ja`。デフォルトは英語で、OS のロケールによる自動切り替えは行いません）。選択後はその言語でインストールを進め、`nico setup` にも引き継がれます。

インストール先の優先順位は次のとおりです。

| 状況 | インストール先 |
| --- | --- |
| `--dir` / `NICO_INSTALL_DIR` を指定 | 指定されたディレクトリ |
| 既存の Nico を検出（systemd ユニット、`PATH`、`~/.local/bin`、`/usr/local/bin`） | 既存と同じディレクトリを上書き更新 |
| `root` ユーザーでの新規インストール（実効 UID 0） | `/usr/local/bin` |
| 一般ユーザーでの新規インストール | `~/.local/bin` |

インストール後、`nico` が新しく入れたバイナリを指しているか確認します。`PATH` に通っていない場合は、絶対パス・現在のシェル用の `export PATH=...` コマンド・設定ファイルへの追記例を表示します（シェル設定を自動で書き換えることはありません）。`root` の既存インストールが `/root/.local/bin` にある場合は、バイナリやサービスの `ExecStart` を動かさずに `/usr/local/bin/nico` へシンボリックリンクを作成します。

```sh
# 表示言語を指定してインストール
curl -fsSL .../install.sh | bash -s -- --lang ja

# 初期設定を起動せずインストールのみ実行（自動化向け）
curl -fsSL .../install.sh | bash -s -- --no-setup

# インストールのみ行い、言語設定を保存
curl -fsSL .../install.sh | bash -s -- --lang ja --no-setup

# バージョンを指定してインストール
curl -fsSL .../install.sh | bash -s -- --version v0.6.2

# 指定ディレクトリへインストール
curl -fsSL .../install.sh | bash -s -- --dir /opt/nico/bin
```

環境変数 `NICO_LANG` でも表示言語を上書きできますが、`--no-setup` 実行時は現在のインストール出力にのみ適用され、設定ファイルには保存されません。既存の環境をアップグレードする場合は、`config.toml` に保存されている言語がそのまま引き継がれます。

対応プラットフォーム：**Linux x86_64 / aarch64**（静的 musl ビルド、主要検証環境）、および CLI・フォアグラウンド動作向けの **macOS x86_64 / aarch64**。Windows には対応していません。

## 接続が制限されたネットワークでのインストールと更新

GitHub Release のダウンロードがタイムアウトする場合は、信頼できるプロキシを使用してください。`ghfast.top` は例で、既定値ではありません。v0.4.1/v0.4.2 からの移行にも使えます。旧アップデーターは配信ミラーを正しく使えないため、元の配備ユーザー（root のシステムサービスなら root）で **v0.6.1 のインストーラー**を一度実行し、現在の HOME、XDG、`NICO_CONFIG` を引き継ぎます。新規インストールでは `--no-setup` を外すか、後で `nico setup` を実行します。プロキシからスクリプトを取得できない場合は、信頼できる経路で `install.sh` を転送し、同じ引数で実行してください。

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

`--mirror` は公式配信 URL にプロキシの接頭辞を付けます。ファイルを直接配信するサーバーには `--download-url <ベース URL>`（`/<tag>/<asset>` の前まで）を使います。API は別に指定できます。GitHub API も使えない場合は `--api-url <リポジトリのベース URL>` または `nico config set update.api_url '<リポジトリのベース URL>'` を使います。Nico は `/releases/latest` または `/releases/tags/<tag>` を付けます。上のバージョン指定インストールは API にアクセスしません。アップデーターに配信元を指定しない場合は、従来どおり API が返す URL を使います。

`--save-release-source` は、明示した HTTP(S) 配信元だけを既存設定の `[update]` にアトミックに保存します。対話型インストールでの保存確認は「いいえ」が既定です。非対話環境では明示的な指定がなければ保存しません。保存された設定は `nico update` 用です。インストーラーを再実行する場合は配信元を再び指定してください。

各ソースの優先順は **フラグ > 環境変数（`NICO_RELEASE_API` または `NICO_RELEASE_DOWNLOAD`）> 設定 > 公式の既定値** です。公式の配信元に戻すときは、シェルや自動処理で設定した環境変数も解除してください。設定後は `nico update` だけで更新できます（端末がなければ `nico update --yes`）。

```sh
nico update --mirror https://ghfast.top/                    # 今回の更新のみ
nico config set update.download_url 'https://ghfast.top/https://github.com/kenwaytis/nico-agents/releases/download'
nico config get update.api_url
nico config get update.download_url
nico config unset update.api_url
nico config unset update.download_url
unset NICO_RELEASE_API NICO_RELEASE_DOWNLOAD
```

**信頼の境界:** バイナリと `SHA256SUMS` が同じ信頼できない配信元から来た場合、SHA-256 で一致は確認できますが、発行元の正当性は検証できません。インストーラーの入手元も確認してください。HTTPS と、自分で管理するか信頼性を確認した配信元を優先してください。Nico は TLS 検証を無効化したり無断で配信元を切り替えたりしません。このバージョンにリリース署名はありません。

## 初回セットアップ

`nico setup` は短い対話式のセットアップです。言語がまだ指定・保存されていない場合は最初に言語を選択し、続いてワークスペース、モデルと認証情報、WeChat/ターミナルチャネル、「夢」の整理設定、バックグラウンドサービスを設定します。各項目は検証後に即時かつ原子的に書き込まれます。

途中で Ctrl-C により中断しても既存の設定・認証情報・ワークスペースは壊れません。再実行すると有効な項目は自動的に再利用されます。端末がない環境では現在の構成状況と不足項目を表示し、待機せず終了コード `3` で終了します。

## コマンド一覧

| コマンド | 内容 |
| --- | --- |
| `nico setup` | ワークスペース、モデル、チャネル、サービスの設定 |
| `nico status` | 稼働状況、メモリ使用量、接続状態、「夢」の状態を表示 |
| `nico doctor` | 環境と設定を診断（`--network` で軽量な接続テストを実行） |
| `nico config` | 有効な設定の表示と変更（`path`、`edit`、`get`、`set`） |
| `nico auth` | 認証情報の管理（`deepseek`、`openai`、`ilink`、`status`） |
| `nico chat` | ターミナルで Nico と対話（対話モードまたは単発メッセージ） |
| `nico serve` | WeChat 受信ループをフォアグラウンドで実行 |
| `nico start` / `stop` / `restart` | バックグラウンドサービスの起動・停止・再起動 |
| `nico logs` | サービスログを表示（`--follow`、`--lines N`） |
| `nico service` | サービスのインストール・有効化・無効化・削除（`install`、`enable`、`disable`、`uninstall`、`status`、`logs`） |
| `nico update` | 最新安定リリースへ更新（`--check`、`--version`、`--yes`） |
| `nico uninstall` | プログラムを削除（データは保持、`--purge` で全削除） |
| `nico dream` | 「夢」の記憶整理を今すぐ 1 回実行（`--force`） |
| `nico model` | Awake／Dreaming／Compaction のモデルを選択（`set`、`inherit`、`--role`、`--json`） |
| `nico effort` | 思考の強さを確認・変更（`<レベル>`、`auto`、`--role`、`--json`） |
| `nico skills` | Agent Skills の管理（`list`、`show`、`validate`、`install`、`enable`、`disable`、`remove`、`migrate`） |
| `nico workspace` | ワークスペースの表示と初期化 |
| `nico quarantine` | 送信結果が不確かな隔離メッセージを確認 |

すべてのコマンドが `--help` に対応しており、`--lang <code>`、`--no-color`、`--ascii` を共通オプションとして利用できます。`status` と `doctor` は `--json` による機械可読出力にも対応しています。
終了コード：`0` 成功、`1` 実行時エラー、`2` 使い方エラー、`3` セットアップ必要。

## モデル選択と思考の強さ

Awake・Dreaming・Compaction はそれぞれ独立してモデルと思考の強さを解決します。どのモデルが存在し、どのレベルを受け付けるかはプロバイダーのモデル一覧が唯一の根拠で、Nico がレベルを勝手に作ることはありません。

```sh
nico model                               # Awake のモデルと思考の強さを選ぶ
nico model --role dream                  # Dreaming 用に選ぶ（compaction も同様）
nico model set deepseek/deepseek-flash --effort high
nico model set openai/gpt-6.2-sol --effort max --role compaction
nico model inherit --role dream          # Awake のモデル継承に戻す
nico effort                              # Awake の思考の強さを確認・選択する
nico effort max                          # 明示的なレベル
nico effort auto                         # モデル自身の既定方針
nico model --json                        # 全用途の機械可読な状態
```

`provider`、`model`、`effort` は**1 回の原子的な設定変更**として書き込まれるため、読み手が新しいモデルと古いプロバイダーの組み合わせを見ることはありません。一覧にないモデルやレベルは、対応する値とともに報告され、書き込みや送信は行われません。能力情報が不明なモデルでは手動設定を続けられます。`auto` はプロトコルのフィールドを送らず、プロバイダー自身の既定方針を使います（判明している場合は実際の値も表示します）。

Nico の実行中にも、ターミナル対話と認可された WeChat オーナーの両方から切り替えられます。

```text
/model                     現在のモデル + 番号付きのモデル一覧
/model 2                   一覧の 2 番へ切り替え（その一覧のスナップショットに固定）
/model openai/gpt-6.2-sol  プロバイダーをまたいで切り替え
/effort                    現在の値 + このモデルが受け付けるレベル
/effort high               明示的なレベル（DeepSeek は `none` = 思考オフも可）
/effort auto               モデル自身の既定方針
```

実行時コマンドは Runtime が直接解析し、モデルを呼びません。推論枠を消費せず、現在のモデルが利用できない場合や枠が尽きた場合でも動作し、会話履歴や Dreaming の経験にも入りません。既定では Awake のみを変更し、次のメッセージから反映され、再起動後も保持されます。実行中のターンは開始時のモデルを維持し、クラッシュから回復したタスクも元のモデルを引き継ぐため、復元されたツール結果が別のプロバイダーに帰属することはありません。

`nico status` と `nico config` は設定された思考の強さと、オフラインで判明する場合の実際の値を表示します。`nico doctor` は選択中のモデルが提供しないレベルを、修正コマンドとともに報告します。環境変数（`NICO_PROVIDER`、`NICO_MODEL`、`NICO_REASONING_EFFORT`、および `NICO_DREAM_*` / `NICO_CONTEXT_COMPACTION_*`）は引き続きファイル設定より優先され、ファイルの値として誤って表示されることはありません。

## 言語の優先順位と境界

表示言語は次の優先順位で決まります。

1. CLI オプション `--lang <code>`（このプロセスのみ有効）
2. 環境変数 `NICO_LANG`（このプロセスのみ有効）
3. `config.toml` の `language`（永続設定）
4. デフォルトの英語 `en`（OS ロケールは参照しません）

`nico config set language <en|zh-CN|zh-TW|ja>` で設定を保存すると、直後の確認メッセージから新しい言語で表示されます。設定ファイルが不完全または破損している場合でも、`nico --help`、`config path`、言語修正コマンドは利用可能です。

**言語境界の原則：** 表示言語が切り替わるのは人間が読む CLI、インストーラー、状態表示、エラー、システム通知に限られます。ワークスペース内のドキュメント（`AGENTS.md`、`SOUL.md`、`USER.md`、`MEMORY.md`、`DREAM.md`）、スキル、会話履歴、モデルの応答言語、および JSON スキーマやプロトコル項目が勝手に翻訳・改変されることはありません。

## 設定例

`~/.config/nico-agents/config.toml`（または `$XDG_CONFIG_HOME` / `NICO_CONFIG`）に保存されます。環境変数による上書きが優先されます。CLI・セットアップ・実行中のレシーバー（`/model`）が同時に編集する場合は、隣接する `config.toml.lock` で直列化されます。このファイルが設定として読まれることはありません。

```toml
language = "ja"                # "en"、"zh-CN"、"zh-TW"、"ja"
provider = "deepseek"          # または "openai"
model = "deepseek-chat"
reasoning_effort = "auto"      # auto はモデル自身の既定。対応レベルも指定できます
timeout_secs = 120

home = "/home/you/.local/state/nico"                        # 実行時状態ディレクトリ
workspace = "/home/you/.local/share/nico-agents/workspace"   # ドキュメントディレクトリ
# sessions = "<workspace>/sessions"                          # デフォルト

[context]
window_tokens = "auto"         # プロバイダーから動的検出；整数指定時は主モデル（Awake）のみ上書き
core_token_budget = 6000
document_bytes = 12288
skills_index_bytes = 4000

[models]
cache_ttl_secs = 86400         # モデルカタログキャッシュの更新間隔（秒、既定 24 時間）

# 任意：プロバイダー・モデルごとの明示的な能力上書き（context.window_tokens や動的検出より優先）
# [models.deepseek."deepseek-flash"]
# context_window = 1048576
# max_output_tokens = 393216

[context.compaction]
enabled = true
threshold = 0.75               # 利用可能ウィンドウの 75% 付近で自動圧縮
target_ratio = 0.30            # 圧縮後の目標占有率 30%
# provider = "deepseek"        # 任意：圧縮専用プロバイダー／モデル
# model = "deepseek-chat"
# reasoning_effort = "low"     # 任意：圧縮の思考の強さ。未設定なら継承

[dream]
enabled = true
schedule = "04:00"             # 毎日の日次ローテーション＆Dreaming 時刻（HH:MM）
timezone = "local"             # "local"、IANA タイムゾーン（例 "Asia/Tokyo"）、または "+09:00"
idle_secs = 300
experience_page_bytes = 65536  # ページ単位の読み込みサイズ（総量上限ではありません）
# reasoning_effort = "high"     # 任意：Dreaming の思考の強さ。未設定なら Awake を継承
```

`nico config set <key> <value>` は該当行のみを更新し、ファイル内のコメントや未知のキーをそのまま保持します。

## ファイル配置

| パス | 内容 | 権限 |
| --- | --- | --- |
| `~/.config/nico-agents/config.toml` | 設定ファイル（秘密情報は含めません） | 0644 |
| `~/.local/share/nico-agents/workspace/` | 人格、記憶、知識、スキル、`sessions/` | 0700 |
| `~/.local/share/nico-agents/credentials/` | API キー、OAuth トークン、iLink 状態、隔離データ | 0700 / 0600 |
| `~/.local/state/nico/` | 夢のチェックポイント、実行記録、ロック、稼働状態 | 0700 |

## 主な特徴とセキュリティ

- **モデル選択と思考の強さの制御（v0.6.2）**：`nico model` と `nico effort` で Awake・Dreaming・Compaction ごとにモデルと思考の強さを選べます。ターミナルや WeChat では `/model` と `/effort` による実行中の切り替えも可能で、モデル呼び出しを消費せず、再起動も新しいセッションも不要です。利用できるレベルはプロバイダーのモデル一覧に従い、`auto` はモデル自身の既定方針を使います。他のモデルから継承した思考の強さが、対応していないモデルへそのまま送られることはありません。詳しくは [モデル選択と思考の強さ](#モデル選択と思考の強さ) を参照してください。
- **動的モデル検出とローカルカタログキャッシュ（v0.6.1）**：**The provider is the source of truth for model capabilities** に基づき、DeepSeek `GET /models` と OpenAI ChatGPT/Codex サブスクリプション `GET /codex/models` からモデル能力を動的取得し、`<state>/models/<provider>.json` へ原子的・認証情報非含有でキャッシュします（既定 24 時間 TTL、失敗バックオフ、破損回復、エンドポイント／アカウントスコープ分離）。Awake・Dreaming・Compaction がそれぞれのモデル能力を独立解決し、`nico models`（`--refresh`、`--provider`、`--json`）と対話セットアップでの動的選択を提供します。v0.6.0 で `context.window_tokens` を手動固定した場合は `nico config set context.window_tokens auto` で自動検出へ戻せます。
- **継続実行ランタイムと自動 Context Compaction（v0.6.0）**：**Bound the context, not the agent** の原則に基づき、モデル／ツール呼び出し回数や固定コンテキスト上限を撤廃。Awake と Dreaming が共通の自動コンテキスト圧縮（追記型 Compaction Record で生履歴を完全保持、独立圧縮モデル・`nico compact`・`/compact` 対応）、副作用を保護する増分クラッシュ回復、クロスプロセスキャンセル（`nico task cancel`）、および現地時刻ベースの日次 Session Rotation（既定 `04:00`）を備えます。
- **Everything is Doc**：すべての記憶・設定・履歴をオープンな Markdown と JSONL で管理し、Nico を停止した状態でも直接閲覧・編集・バックアップできます。
- **標準 Agent Skills と手続き学習（v0.5.0）**：`skills/` はオープンな [Agent Skills 仕様](https://agentskills.io/specification) に準拠した Nico の手続き記憶です。3 段階の段階的開示、`/skill <名前>` による明示的起動、読み取り専用の外部スキル（`imported-skills/` と `[skills].extra_dirs`）に加え、Dreaming と連携して実経験から継続的に習得・改善・統合・分化・復元可能アーカイブ（`skills/.archived/`）を行います。詳細は [SKILLS.md](SKILLS.md) を参照してください。
- **4 つの汎用ツール（v0.4.0）**：`bash`、`read`（テキストページングおよび画像入力）、`write`（既存ファイルを上書きしない原子的作成）、`edit`（複数箇所の厳密置換、改行コード・BOM・権限を保持）。
- **OS アカウント単位の明示的な信頼境界**：ツールは実行ユーザーの OS 権限で動作し、認証情報はワークスペース外に分離して子シェルの環境変数から除去されます。各コマンドは独立したプロセスグループで実行し、タイムアウトやキャンセル時に確実に終了させます。
- **systemd 連携と安全な更新**：Linux では root 用システムユニットと一般ユーザーユニットの双方に対応し、`nico update` は SHA-256 検証・起動テスト・原子的スワップ・失敗時の `nico.prev` への自動ロールバックを備えます。

## 開発と検証

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
python3 scripts/sync-installer-i18n.py --check
cargo test --all-targets
cargo build --release
sh scripts/test-install.sh
cargo test --test live_provider_smoke -- --ignored --test-threads=1
                                 # 実プロバイダーのスモークテスト（認証情報が必要、少量の枠を消費）
```

アーキテクチャ上の設計判断や変更履歴の詳細は [ARCHITECTURE.md](ARCHITECTURE.md)、[AGENTS.md](AGENTS.md)、[CHANGELOG.md](CHANGELOG.md)、および英語版 [README.md](README.md) をご覧ください。

## ウェブツール

Awake モードでは、`web_search` と `web_fetch` が DeepSeek の公式独立 API を使用して公開ページを検索・閲覧します。モデルの提供元には依存せず、Dreaming では利用できません。DeepSeek API キーがあれば既定で有効です。OpenAI を使用する場合も `nico setup` または `nico auth deepseek` でキーを追加できます。無効にするには `nico config set web.enabled false` を実行し、サービスを再起動します。`nico status` と `nico doctor` はローカル設定だけを確認し、Web API は呼び出しません。

検索語または URL が DeepSeek に送信され、検索語、URL、結果は会話履歴とモデルのコンテキストに含まれる場合があります。個人情報や秘密のトークンを含む URL は送信しないでください。[公式料金](https://api-docs.deepseek.com/guides/search/#billing)では、検索・取得それぞれ結果のある成功リクエスト 1,000 回あたり 5 人民元で、モデル料金とは別です。
