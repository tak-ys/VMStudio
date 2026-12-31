# VM 操作の受け入れシナリオ

各 JSON ファイルは、初期状態と操作の列、途中で期待する結果を表す。リポジトリのルートで次のコマンドを実行すると、模擬バックエンドを使ってシナリオを再生する。実際の VM は起動しない。

    cargo test --locked -p vmstudio-app acceptance_scenarios
    cargo test --locked -p vmstudio-app quint_traces

前者はこのフォルダー直下、後者はモデルから生成して mbt/ に保存したシナリオを読む。covers は検査する規則やモデルを識別するラベル。deleteEnabled は削除の有効・無効を切り替える。

## 1. ファイル

`tests/acceptance/<ID>.json` に 1 シナリオずつ置く。

```json
{
  "id": "AC-02",
  "covers": ["R-OP-2", "R-EXT-1"],
  "title": "古い表示に基づく操作は発行されない",
  "config": { "deleteEnabled": false },
  "initial": { "vms": [ { "name": "vmstudio-a", "state": "stopped" } ] },
  "steps": [
    { "do": "refresh" },
    { "do": "external", "vm": "vmstudio-a", "op": "start" },
    { "do": "request", "vm": "vmstudio-a", "op": "start",
      "expect": { "dispatched": false, "display": { "vmstudio-a": "Running" } } }
  ]
}
```

## 2. 語彙

### `initial.vms[].state`

smolvm の `state` の値をそのまま書く(`created` / `stopped` / `running` / `unreachable` など)。created と stopped は Stopped、running は Running、unreachable や認識できない値は Unknown を表す。

### `steps[].do`

| 値 | 引数 | 意味 |
|---|---|---|
| `refresh` | `vm`(省略時は全 VM) | VMStudio が状態を取得し直す |
| `request` | `vm`、`op` | 利用者が操作を選ぶ。`op` は `create` / `start` / `stop` / `delete`。`create` は `image`(省略時は組み込みの rootfs)・`cpus`・`memoryMib`・`network`(bool、省略時は false)も取る。`image` と `network` は独立(smolvm 1.35.4。`image` を指定して `network` が false でも発行する) |
| `complete` | `vm`、`outcome` | 模擬バックエンドが、その VM で最も古い未完了の CLI 呼び出しを終える。`outcome` は `success` / `failure`。`success` でも、適用できない操作(停止中の VM の停止など)なら状態は変わらない |
| `timeout` | `vm` | VMStudio 側で、その VM の操作の待ち時間が尽きる |
| `external` | `vm`、`op` | VMStudio 以外が VM を変更する(即座に反映) |
| `crashRestart` | `at`(省略可) | `at` なし: その場で VMStudio を強制終了して再起動する。`at` あり: 終了を予約し、次の `request` が指定した段階(`afterIntent` / `afterSpawn` / `afterPid` / `afterResumeMark` / `afterResume`)に達した時点で強制終了・再起動する。期待値はその `request` の手順に書く |
| `failJournal` | `enabled` | 以降のジャーナルへの書き込みを失敗させる(`true`)/ 戻す(`false`) |
| `failList` | `kind` | 次の一覧取得を失敗させる。`kind` は `missingCli` / `nonzeroExit` / `badJson` |

### `steps[].expect`(その手順の直後に照合する。書いた項目だけを照合する)

| キー | 型 | 意味 |
|---|---|---|
| `dispatched` | bool | この `request` で CLI が再開されたか(一時停止状態での起動だけでは数えない) |
| `display` | `{vm: 表示状態}` | `Absent` / `Stopped` / `Running` / `Unknown` |
| `offered` | `{vm: [op...]}` | 画面で選べる操作。書いた VM について、集合として完全一致で照合する(順不同) |
| `locked` | `{vm: bool}` | その VM の操作がロックされているか |
| `backendCalls` | `{vm: 整数}` | シナリオ開始からの、その VM に対する変更系 CLI の再開回数(`dispatched` と同じ基準) |
| `listStatus` | 文字列 | `ok` / `empty` / `missingCli` / `nonzeroExit` / `badJson` |
| `error` | 文字列 | 利用者に示した理由のコード(`stateChanged`、`journalUnavailable`、`locked`、`invalidInput`、`backendUnavailable`) |

## 3. 規則

- ハーネスは、未知の `do` の値と未知の `expect` のキーを含むフィクスチャをエラーにする(書き間違いで照合が抜けるのを防ぐ)。
- `expect` は書いた項目だけを照合する。`display`・`locked`・`backendCalls` は書いた VM だけを照合する部分一致、`offered` は書いた VM ごとに完全一致。
- 模擬バックエンドは、異常終了の時点で残った子プロセスの状態(なし / 一時停止中 / 実行中)と、それが自分の子と証明できるかを表現できること。
