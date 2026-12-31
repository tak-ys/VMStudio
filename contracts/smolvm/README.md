# smolvm の Windows CLI 契約
### 1.35.4 のチェックポイント操作

専用保存先の先頭 2 引数に続けて、保存は `machine checkpoint --name SOURCE -o FILE`、保存時点からの作成は `machine create --name NEW --from FILE` を渡す。`FILE` は VMStudio が生成した識別子と `.checkpoint` からなる絶対パスで、引数 1 個として渡す。復元時に元の VM は指定しない。保存時は操作種別 `Checkpoint`、別名での作成は `Create` として永続化する。

2026-11-27、Windows 11 x64。各版の JSON は実機 CLI の応答を整形したもの。一覧は今回作った行だけを抽出した。時刻・PID・名前は試行ごとに変わる。missing.json は終了コード・stdout・stderr を収めた観測記録である。

## コマンドと保存先

先頭の 2 引数は `--state-dir` と、次の保存先を展開した絶対パス。空白や日本語を含むパスも 1 引数としてシェルを介さずに渡す。LOCALAPPDATA が未設定または絶対パスでない場合は実行前に失敗する。

- 版の問い合わせ用は `%LOCALAPPDATA%\VMStudio\version-probe`。
- 1.35.4 は `%LOCALAPPDATA%\VMStudio\smolvm`。ほかの版は `%LOCALAPPDATA%\VMStudio\vm\<版>`。

| 操作 | 保存先に続く引数 |
|---|---|
| 版の確認 | `--version` の標準出力が `smolvm` に続けて半角空白 1 個と主.副.修正の形の版を返すこと。各部分は 0〜65535 の ASCII 十進整数で、0 以外に先頭の 0 は不可。末尾の改行は LF または CRLF が最大 1 個 |
| 一覧 | `machine ls --json` |
| 作成・起動・停止・削除 | `vmstudio_backend_smolvm::codec::mutation_args` が返す操作部分。1.35.4 の例は [1.35.4 の契約ベクトル](1.35.4/mutation-argv.json) を参照 |
| ターミナル接続 | `machine exec -it --name NAME -- /bin/sh` |

実機のジャーナルの `intent.argv` は保存先を含む完全な引数列を保持する。操作ログには引数を出力しない。旧版のジャーナルも読み取れ、回復時に記録からコマンドを再実行することはない。

製品の起動引数は `machine start --name NAME --branchable`。レジストリイメージを選んだ場合も、外部通信オフなら作成引数に `--net` を付けない。

## 1.18.0 の変更系コマンド

実行ファイルは照合済みの `smolvm.exe`。VMStudio は次の順序で文字列の配列を作り、シェルを経由せずに渡す。各フラグと各値がそれぞれ 1 引数となる。配列に実行ファイル名や引用符を含めない。具体的な 6 パターンは [argv 契約ベクトル](1.18.0/mutation-argv.json) にある。

| 操作 | 生成する argv（左から順） |
|---|---|
| 作成 | `machine create --name NAME`、イメージ指定時だけ `--image IMAGE`、常に `--cpus CPUS --mem MIB`、ネットワークをオンにした場合だけ末尾に `--net` |
| 起動 | `machine start --name NAME` |
| 停止 | `machine stop --name NAME` |
| 確認済み削除 | `machine delete --name NAME --force` |

`NAME` は対象の検証済み VM 名、`CPUS` と `MIB` はそれぞれ CPU 数と MiB 単位のメモリ容量を表す十進整数の文字列。イメージを省略すると組み込み rootfs を使う。レジストリのイメージを指定してネットワークをオフにした要求も発行する(1.35.4 は初回の起動時にホスト側でイメージを取り込む。2026-11-29 確認)。削除は利用者の確認と直前の状態照合を経て発行する。

2026-11-28 に Windows の smolvm 1.18.0 で `machine create/start/stop/delete` それぞれの `--help` を実行した。4 コマンドの `--name`、create の `--image`・`--cpus`・`--mem <MiB>`・`--net`、delete の確認を省く `--force` を確認した。さらにベクトルのサンプル名を試行ごとの専用名に置き換え、次の結果を得た。

| 作成条件 | `machine status --json` の作成後の値 | 後続操作と `machine ls --json` の照合 |
|---|---|---|
| 組み込み・ネットワークオフ | `created`、1 CPU、512 MiB、`image=null`、`network=false` | start で `running`、stop で `stopped`、削除後は行なし |
| 組み込み・ネットワークオン | `created`、2 CPU、768 MiB、`image=null`、`network=true` | 起動前に削除し、行なし |
| `alpine:3.20`・ネットワークオン | `created`、1 CPU、512 MiB、`image="alpine:3.20"`、`network=true` | 起動前に削除し、行なし |

表の作成・起動・停止・削除はいずれも終了コード 0。イメージ指定の試行で確認した範囲は構成の作成と削除までで、ゲスト起動やイメージ取得の成否は未確認。イメージ指定とネットワークオフの組み合わせは 1.18.0 で終了 1、1.35.4 では受け付けた。

リポジトリのルートで `cargo test --locked -p vmstudio-backend-smolvm --test contracts` を実行すると、実装の `vmstudio_backend_smolvm::codec::mutation_args` とベクトルの全要素・順序を VM を起動せずに照合できる。

## 出力の契約

| 操作 | 1.18.0 / 1.37.7 の出力 |
|---|---|
| machine ls --json | 配列。空配列だけを正常な「0 台」として扱う。 |
| machine status --name NAME --json | 単一オブジェクト。name, state, cpus, memory_mib などがある。created と stopped は区別される。 |
| create / start / exec / stop / delete | 両版のサブコマンドのヘルプに --json はない。操作の結果を別の status / ls で照合する。 |
| 存在しない名前を status | 両版とも exit 1、stdout は空。1.18 は stderr のテキスト。1.37 は --error-format json を指定すると stderr に NOT_FOUND が入る。 |

1.37.7 では credentials、disk_durability、state_reason 等が加わる。未知のキーを許容し、未知の状態、unreachable、部分的に壊れた出力は操作不能とする。中断後に stopped と非 null の pid が同時に返った例がある。PID 単独では稼働や同一性を判定できない。両版の公開 delete 引数は名前で指定し、観測した一覧・状態には再作成をまたぐ世代 ID がない。created_at や PID を削除の原子的な前提条件として指定する機能も確認できなかった。

## 稼働中の VM に対する delete

検証には独立した使い捨て VM を使用。stdin は非 TTY。以下の NAME は試行ごとの固有名を置換したもの。

| 版と操作 | 終了コードと標準出力・標準エラー | 再照合 |
|---|---|---|
| 1.18.0、通常削除 | 1。stdout に `Stopping machine 'NAME'...`。stderr に下記の確認エラー | running → **stopped**。削除の失敗にも副作用がある |
| 1.18.0、別の running VM に直接 --force | 0。stdout に `Stopping machine 'NAME'...`、`Cleaning up data directory for vm: NAME`、`Deleted machine: NAME` | 一覧から消失。稼働中でも削除される |
| 1.37.7、通常削除 | 1。stdout は空、stderr に下記の確認エラー | この試行は起動後の観測が unreachable。削除後も unreachable |
| 1.37.7、--force | 1。stdout は空、stderr に `Error: io operation failed: ファイルにアクセスできません。 (os error 1920)` | 別の専用 VM でも事前に running とゲスト応答を確認、削除後も running。停止時と同じ I/O エラーであり、状態ガードの証拠にはならない |

通常削除の stderr （両版）：

```text
Error: agent operation failed: delete: machine 'NAME' needs confirmation but stdin is not a terminal; pass --force to delete it, or --cascade to remove it together with any machines branched from it
```

1.37.7 の CLI は内部の削除処理に stop_if_running: true を渡す。両版の delete -h に「停止済みの場合だけ削除」のオプションはない。1.37 の stop --pid は停止用。GUI 内の排他、直前の一覧照合、確認ダイアログでは外部 CLI との競合を原子的に閉じられない。[上流 CLI](https://github.com/smol-machines/smolvm/blob/v1.37.7/src/cli/machine.rs#L6790)

1.37.7 の同一試行で、直前の status は running、直後の ls は unreachable だった。両者は別時刻の観測として保存した。

### 1.35.4 のディスク上限

一覧・状態 JSON の `storage_gb` と `overlay_gb` は GiB 単位の設定上限。明示的な `null` はこの版の既定値で、順に 20 GiB と 10 GiB。正の整数はその設定値として読む。キーの欠落や不正値は不明として扱う。

### 通常作成のラベルとイメージ履歴

選択した exe の `machine create --help` が独立した `--label` オプションを示したとき、通常作成の名前の直後に `--label vmstudio.creation-id=<32桁の小文字16進乱数>` を加える。確認不能なら引数は従来どおり。ヘルプ照会もその版の保存領域を指定し、作成の再送はしない。一覧の `labels` の同じキーから値を読む。不明・不正な値は履歴上の同一 VM とみなさない。[1.35.4 実出力](1.35.4/ls-created-label.json)

### 1.38.0 の制限なしの通信設定

2026-12-01、Windows の専用 `--state-dir` に `--net` で作った未起動の VM を `machine ls --json` で確認した。`network` は `true`、`credentials` は `[]` で、`allowed_hosts`・`allowed_cidrs`・`block_private` は省略されていた。契約用に名前・状態・資源と通信関係の欄だけを実出力から抜粋した。[一覧の実出力抜粋](1.38.0/ls-created-unrestricted.json)

### 宛先に関する読み戻し

[子ドメインを含む宛先](1.35.4/network-suffix.json)と[完全一致の宛先](1.35.4/network-exact.json)は、Windows での作成直後の状態から通信の欄と状態を抜粋した。試験時に一覧と個別照会の一致を確認した。1.38.0 の[通信解除後の抜粋](1.38.0/network-off.json)は実機での読み戻しと空の認証設定配列の記録に基づく。テスト側で補う VM 名、CPU、メモリは固定の入力値。宛先を変更する直前に VM の状態、通信の有無、許可ホスト、CIDR、私設アドレスの制限と例外、取得できた認証情報の関連付けを読み直す。

### 1.46.5 の通信設定

[Windows の記録](1.46.5/network.json) は 2026-12-30 の専用保存先における一覧（対象の1行）と詳細から、名前・状態・通信の欄を抜粋した。通常のオン、完全一致、子ドメインを含む指定、許可先追加後、通信解除直後と再起動後、private 例外を外して再起動した後を比較できる。省略された欄を空配列で補っていない。拒否 CIDR は一覧・詳細から判別できないため、この記録の通常のオンと同じ欄でも制限なしとは断定できない。

[宣言・分岐の記録](1.46.5/machines.json) は同日の別試験からの抜粋。認証の宣言は予約ドメイン向けで、変数名だけを指定し値は渡していない。凍結した親と実行中の子は同じ分岐操作の後に採取した。Rust の一覧・詳細のデコード用に、上の7組にも同じ採取時の CPU とメモリを含めた。

## 拒否された通信

2026-12-30、Windows、一般ユーザー。1.46.5 で内蔵イメージの専用 VM を作成し、完全一致の `registry.npmjs.org` と `--block-private` を指定した。`machine egress-events --name NAME --json --limit 50` の出力を記録した。[作成直後](1.46.5/egress-empty.json)は空、稼働中にゲストから `nslookup pypi.org` と `nslookup files.pythonhosted.org` を行うと、どちらも終了コード 1 で、[拒否の記録](1.46.5/egress-denied.json)は計 4 件。停止後も同じ配列だった。1.35.4 でも同じ手順で 0 件、4 件、4 件。いずれも照会自体の終了コードは 0 だった。各試験後、試験用 VM を削除して空の一覧を確認した。

[境界例と負例](1.46.5/egress-cases.json)は実出力を元にした合成データ。空の時刻、同時刻、未知の種類、配列以外、必須の欄の欠落、終了コード 1 を含めた。試験に使った公開ホスト名のみを収録し、利用者の通信履歴は使っていない。
