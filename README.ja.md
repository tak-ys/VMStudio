# VMStudio

[English](README.md)(正本は英語版です)

VMStudio は、軽量 VM を動かすツール「[smolvm](https://github.com/smol-machines/smolvm)」を、Windows の画面で操作するためのアプリです。コマンドを覚えなくても使えます。smolvm の公式アプリではなく、個人で開発しています。VMware および Broadcom とは関係ありません。

**開発の初期段階です。** 今後の更新で互換性がなくなることがあります。

## ダウンロード

[最新のリリース](https://github.com/tak-ys/VMStudio/releases/latest)から `VMStudio-0.1.0-windows-x86_64.zip` をダウンロードします。インストーラーはありません。

**この exe には署名がありません。** Windows が発行元を確認できないため、起動時に警告が表示されることがあります。会社の PC や Smart App Control が有効な PC では、起動できない場合があります。Windows の保護機能は無効にしないでください。組織の設定で止められた場合は、起動せずに管理者に相談してください。

1. PowerShell で ZIP の SHA-256 を計算し、リリースページの値と同じことを確認します。違う場合は展開しないでください。

       Get-FileHash .\VMStudio-0.1.0-windows-x86_64.zip -Algorithm SHA256

2. ZIP を展開します。
3. 展開したフォルダーの `vmstudio-gui.exe` を起動します。

smolvm がなくても、展開したフォルダーで次のコマンドを実行すると、サンプルデータで画面を試せます。

    .\vmstudio-gui.exe --simulate

![VM の一覧と詳細](assets/readme/machines-ja.png)

## できること

- VM の作成・起動・停止・削除と、状態の表示
- チェックポイント: VM の状態を保存し、そこから新しい VM を作成
- 分岐: VM を凍結し、そこから子の VM を作成
- VM の設定をテンプレートとして保存
- ディスク容量の指定と、作成後の拡張
- 実行中の VM のシェルを新しいターミナルで開く
- 実行中の VM の CPU・メモリ使用状況の表示
- 停止中の VM の外部通信のオン・オフ
- 新しい VM の接続先を、選んだ項目(Claude Code・Codex・GitHub・npm・PyPI・crates.io)と追加したホストに制限し、smolvm が拒否した通信を表示
- 異常終了後の回復: 途中だった操作を、次の起動時に smolvm の状態と照合
- 日本語と英語の画面(Windows の表示言語に合わせて切り替え)

| チェックポイント | 分岐 |
|---|---|
| ![VM のチェックポイントの一覧。それぞれから新しい VM を作るボタンがある](assets/readme/checkpoints-ja.png) | ![VM を分岐する前の確認。元の VM が凍結されることを伝えている](assets/readme/branch-ja.png) |

画像にはサンプルデータを使っています。

## 設計の方針

- VMStudio 自体も軽くすることを目標にしています。待機中のメモリは 50 MB 以下を上限とし、WebView は使っていません。0.1.0 の測定値は、smolvm 1.46.5 に接続した状態で約 46 MB、サンプルの VM 50 台を表示した状態で約 49 MB です(開発用の PC 1 台で測定した Private Bytes。VM や smolvm のメモリは含みません)。exe は約 15 MB です。
- VM の状態を確認できないときは、推測せずに「不明」と表示します。
- VM を削除・分岐する前に、何が失われ、何が凍結されるかを表示します。
- VM の操作には smolvm を使うため、smolvm と同じ制限があります。VMStudio 側で無理に補うことはしません。
- VMStudio の実行に管理者権限は不要です。常駐サービスもインストールしません。

## 動作環境

| 項目 | 内容 |
|---|---|
| OS | Windows 11 x64 |
| 権限 | 一般ユーザー(管理者権限は不要) |
| 前提 | Windows Hypervisor Platform(WHP)の有効化。無効な場合は、管理者が有効にして PC を再起動する |
| smolvm | Windows 版の実行ファイルを設定で登録。1.46.5 で動作を確認 |

[smolvm のリリースページ](https://github.com/smol-machines/smolvm/releases)から Windows x86_64 の ZIP をダウンロードし、バージョンごとに別のフォルダーに展開します。次に、設定の「参照…」で実行ファイルを登録し、使うバージョンを選んで適用します。バージョンは、VMStudio が実行ファイルに問い合わせて確認します。

VM は VMStudio 専用の場所に保存されるため、最初の一覧は空です。smolvm の既定の場所にある VM は表示されませんが、これまでどおり smolvm の CLI から使えます。

VMStudio の VM に smolvm の CLI で拒否ルール(`--deny-cidr` など)を設定しても、VMStudio には表示されません。smolvm の一覧に拒否ルールが含まれないためです。その VM の外部通信を VMStudio でオフにしてからオンに戻すと、ルールが消えることがあります。このような VM の通信設定は CLI で管理してください。

## VM の中で Claude Code や Codex を使う

VM を作るときに「Claude Code」または「Codex」を選ぶと、インストール、ログイン、会話に必要な接続先が許可されます。インストールとログインは、VM の中で行います。

1. Claude Code を使う場合は、メモリを 4096 MiB 以上にします。
2. インストールに使うツールを用意します。smolvm の内蔵イメージ(Alpine)では、「追加した接続先」に `dl-cdn.alpinelinux.org` を追加し、VM のターミナルで `apk add --no-cache bash ca-certificates curl` を実行します。終わったら、この接続先は削除できます。
3. VM のターミナルで、使うほうだけをインストールします。2 行目は、新しいターミナルでもコマンド名だけで起動できるようにするためのものです。

   Claude Code:

   ```sh
   curl -fsSL https://claude.ai/install.sh | bash
   ln -s "$HOME/.local/bin/claude" /usr/local/bin/claude
   ```

   Codex:

   ```sh
   curl -fsSL https://chatgpt.com/codex/install.sh | sh
   ln -s "$HOME/.local/bin/codex" /usr/local/bin/codex
   ```

4. Claude Code は `claude` を起動し、表示された URL をブラウザーで開いてログインします。Codex は `codex login --device-auth` でログインしてから、`codex` を起動します。事前に、ChatGPT のセキュリティ設定でデバイスコードでのログインを有効にしてください。組織のアカウントでは、管理者による設定が必要な場合があります。

内蔵イメージと契約アカウントの組み合わせで、インストール、ログイン、1 回の会話ができました。API キー、プラグイン、MCP サーバーは未確認です。必要な接続先が足りないときは、「拒否された通信」に表示されるホスト名を確認してください。

ログイン情報は VM の中に残ります。ログイン後に作成したチェックポイントや分岐にも含まれるので、使い終わったらログアウトしてください。

## VM の中から GitHub を使う

VM を作るときに「GitHub」を選ぶと、`github.com` と `api.github.com` への接続を許可します。VMStudio が行うのは接続の許可だけです。ログインは VM の中で行うため、VMStudio にトークンが渡ることはありません。

1. VM に `git` と `gh` をインストールします。smolvm の内蔵イメージ(Alpine)では、「追加した接続先」に `dl-cdn.alpinelinux.org` を追加し、VM のターミナルで `apk add --no-cache git github-cli ca-certificates` を実行します。インストールが終わったら、この接続先は削除できます。ほかのイメージでは、必要な接続先が異なります。
2. GitHub で [fine-grained personal access token](https://github.com/settings/personal-access-tokens/new) を作成します。対象は使うリポジトリだけにし、有効期限は短くします。権限は、Contents と Pull requests を読み書き、Actions を読み取りに設定します。
3. VM のターミナルで `gh auth login --hostname github.com --git-protocol https` を実行し、トークンを貼り付ける方法を選んで、作成したトークンを貼り付けます。

この方法で、clone、push、PR の作成、`gh run list` による CI の結果の確認ができました。この種類のトークンでは `gh pr checks` は使えませんでした。CI のログを読むには、`results-receiver.actions.githubusercontent.com` など、ほかの接続先も必要です。ブラウザーでのログインは未確認です。

**VM の中で動くプログラムは、すべてこのログインを使えます。** `gh` はトークンを VM 内に平文で保存します。AI エージェントが悪意のある指示に従うと、トークンを漏らしたり、そのトークンで書き込めるリポジトリを変更したりするおそれがあります。被害を抑えるために、次のことを守ってください。

- トークンの対象を、必要なリポジトリだけにする。ブラウザーでログインすると、通常は自分のすべてのリポジトリにアクセスできるようになります。
- チェックポイントはログインの前に作成する。ログイン後に作成したチェックポイントや分岐には、トークンが含まれます。
- 使い終わったら、GitHub でトークンを削除する。VMStudio で GitHub のチェックを外しても、新しい接続を止めるだけで、ログアウトもトークンの無効化もされません。許可した項目が GitHub だけの場合は、チェックを外せません。

## smolvm のほかの GUI

smolvm の GUI はほかにもあり、OS や用途によってはそちらのほうが合うかもしれません。次の表は、2026-12-30 に各プロジェクトの公開リポジトリを見てまとめたものです。ほかにもある可能性があります。

| プロジェクト | 対応する OS | 内容 |
|---|---|---|
| [Smol Studio](https://github.com/smol-machines/smol-studio) | macOS(Apple Silicon)、Linux x86_64 | smolvm の開発元による公式のデスクトップアプリ。コンテナが中心 |
| [SmolVM Desktop(atomicdotdev)](https://github.com/atomicdotdev/smolvm-desktop) | macOS、Linux、Windows(ソースからビルド) | VM・イメージ・パック・ボリューム・VM 内のファイルを扱うデスクトップアプリ |
| [SmolVM Desktop(43622283)](https://github.com/43622283/smolvm-desktop) | Linux と Windows のインストーラー。macOS はソースからビルド | 上のプロジェクトをもとに、smolvm 1.45 に対応させたもの |
| [SmolVM Manager](https://github.com/evemarco/smolvm-manager) | Linux のホスト | Web ベースの管理画面 |

VMStudio は、Windows での使いやすさ、チェックポイントと分岐、日本語と英語の画面に力を入れています。

Smol Studio のフォークではなく、別のアプリとして作っています。コンテナではなく VM の管理を中心にし、将来は smolvm 以外の実行基盤にも対応できるようにしたいと考えているためです。いま対応しているのは smolvm だけで、ほかの基盤や時期は決まっていません。

## ビルド

必要なもの:

- Rust 1.100.0(`rust-toolchain.toml` で固定。rustup が自動で用意します)
- Visual Studio の C++ ビルドツール(MSVC)と Windows SDK
- Python 3(配布用のビルドスクリプトで使用)
- Node.js(契約テストを実行する場合のみ)

リポジトリのルートで実行します。

```powershell
# CI の基本的なチェック(CI では cargo deny なども実行)
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

# smolvm の出力の契約テスト
node --test contracts/smolvm/fixtures.test.cjs
```

配布用のビルド:

```powershell
# ソースのパスを置き換えてビルドし、exe に PC のパスが残っていないかを確認
python tools/release.py build
if ($LASTEXITCODE) { throw "release build or path check failed" }

.\target\release\vmstudio-gui.exe                                   # 初回起動時に smolvm.exe のパスを設定
.\target\release\vmstudio-gui.exe --smolvm C:\path\to\smolvm.exe    # 今回の起動だけこのパスを使用
.\target\release\vmstudio-gui.exe --simulate                        # シミュレーション用の VM 3 台で起動(smolvm は不要)
```

`python tools/release.py check <exe>` で、ビルド済みの exe を再確認できます。結果は分類ごとの件数で表示されます。終了コードは、パスなどが見つかった場合は 1、ビルドや確認のエラーの場合は 2 です。配布用には製品だけ(`-p vmstudio-gui`)をビルドしてください。コンポーネントギャラリーと一緒にビルドすると、Cargo が両方の Slint の feature を統合してしまいます。

開発用のコンポーネントギャラリー(製品の Slint コンポーネントをサンプルデータで表示):

```powershell
cargo run --locked -j1 -p vmstudio-gallery --features gallery
```

## データの保存先

| データ | 場所 |
|---|---|
| 設定 | `%APPDATA%\VMStudio\settings.json` |
| テンプレート | `%APPDATA%\VMStudio\templates.json`(シミュレーションでは `simulation` サブフォルダーを使用) |
| 操作記録 | `%LOCALAPPDATA%\VMStudio\journal.jsonl` |
| チェックポイント | `%LOCALAPPDATA%\VMStudio\checkpoints\`。VMStudio で VM を削除すると、チェックポイントも削除されます |
| VM | 1.35.4 は `%LOCALAPPDATA%\VMStudio\smolvm`、それ以外は `%LOCALAPPDATA%\VMStudio\vm\<バージョン>` |

接続先を制限する場合、smolvm 1.46.5 では VM の保存先のパスが UTF-8 で 69 バイトを超えると、VM を起動できません。Windows の標準のフォルダー構成では、ユーザーフォルダー名に使えるのは 27 バイトまでです。VM 名の長さは影響しません。

## リポジトリの構成

| パス | 内容 |
|---|---|
| `crates/domain` | 状態・操作・入力の検証(副作用なし) |
| `crates/app` | ユースケース、ロック、事前チェック、異常終了後の回復 |
| `crates/journal` | 操作記録(メモリ用とファイル用) |
| `crates/backend-sim` | 決定論的なシミュレーション用バックエンド(障害注入に対応) |
| `crates/backend-smolvm` | smolvm CLI のアダプター |
| `crates/proc-win` | Windows のプロセスの起動・識別・回復 |
| `crates/gui` | Slint の GUI |
| `contracts/` | テスト用のスキーマと、smolvm の出力の記録 |

## 開発の進め方

誰のためのアプリか、どこまでの機能を持たせるか、どのリスクを受け入れるか、いつリリースするかは、プロダクトオーナーの [tak-ys](https://github.com/tak-ys) が決めています。仕様・コード・テストは AI エージェント(Claude Code と Codex)が作成し、互いにレビューしています。

不具合の報告や要望は issue へお寄せください。PR は受け付けていません。脆弱性を見つけた場合は、issue には書かず、[SECURITY.md](SECURITY.md) の手順で報告してください。

## ライセンス

[Apache License 2.0](LICENSE) で公開しています。GUI には [Slint](https://slint.dev) を Slint Royalty-free License 2.0 で使っており、設定画面に `AboutSlint` を表示しています。依存ライブラリのライセンスは `cargo deny check licenses` で確認しています。

Windows 版に含まれる依存ライブラリのライセンスと著作権表示は [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) にあります。Windows で `python tools/third_party_notices.py` を実行すると再生成できます。
