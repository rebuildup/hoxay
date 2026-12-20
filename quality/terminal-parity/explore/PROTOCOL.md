# 探索的操作レビュー手順 (issue #640)

スクリプト済みシナリオは「予想できた failure」しか検出できない。本書は
**未知の欠陥** proactively に発見するための手順を固定する。期待結果は
書かない — 書くと手順が検閲になり、探索でなくなる。

## 0. 前提

- 対象: herdr TUI (baseline) と packaged hoxay。同一ホスト・同一 herdr
  バージョン・同一 fixture。
- 記録は `quality/terminal-parity/lib/catalog/findings.ts` の schema に従う。
  1 件 = 1 finding。`id` は `F-001` 形式。连番は Issue 番号と混同しない。
- severity:
  - `blocker` — 日常開発を続行できない (作業の丢失・操作不能)
  - `major` — 回避策があるが連続開発中に毎回発生するか、情報の欠落
  - `minor` — 便利さの差
  - `nit` — 体裁・文言・挙動の細部
- verdict は **hoxay 起点**で判定する:
  - `hoxay-worse` — TUI ではできて hoxay ではできない/不利
  - `hoxay-better` — hoxay の方が良い
  - `equivalent` — 差が見えない (差がないことを証明した)
  - `open` — 未確定 (追加調査が必要)

## 1. 手順

各クライアントについて以下を順に実行する。1 probe ごとに finding を
1 件記録する (差がなければ finding を作らないが、探索ログには
"差なし" の記録を残す)。

1. 隔離セッションを起動し、hoxay は packaged app、TUI は pty で attach。
2. 各 probe を実行し、**用户在操作を踏んだ順序**で記録する。
   「画面に出るまで待った」「 Tab 3 回押した」といった操作回数も記録
   (操作回数は補助情報であり、判定基準ではない)。
3. 観測できたことは「観測できたこと」と「推測」を分けて書く。
4. 既存 Issue がありそうなら番号を `existingIssue` に書く
   (`gh issue list --search ...` / `gh issue view` で確認)。
5. 重大度と verdict を決める。判断できないものは `open` にして
   追加調査をissue 化する。

## 2. Probe 一覧 (正本)

各 probe は「何を探すか」だけを書く。合格条件は書かない。

### 2.1 端末互換性

- P1 端末内 TUI アプリ (nvim) が起動し、赤・緑・反転・Unicode 罫線が
  崩れないか
- P2 `Escape` がアプリに届き、モードが解除されるか (TUI 側の prefix と
  衝突しないか)
- P3 日本語入力・全角文字・結合文字の表示
- P4 256 色 / truecolor の描画 (SGR 38;2 / 48;2)
- P5 対話式プログラム (vim / top / less) の再描画がちらつかないか
- P6 制御シーケンス (画面消去・カーソル移動) が他ペインと混ざらないか
- P7  terminals のリサイズ時に apps が壊れないか
- P8 貼り付け (bracketed paste) が大きな入力で途切れないか

### 2.2 情報視認性

- P9 現在の workspace / tab / pane が一目で分かるか
- P10 agent の状態 (working / blocked / idle / done) が色だけでなく
  文字でも分かるか
- P11 blocked の発生に通知が不来るか、来た場合は何処に表示されるか
- P12 branch / git status / ahead-behind が可視か
- P13 接続先 (local / SSH) と接続状態が見分けられるか
- P14 長い出力が読みやすいか (折り返し・行番号・検索)

### 2.3 エージェント管理

- P15 複数 agent のうち「次に何をするか」を判断できるか
- P16 agent への提问が client 内で完結するか
- P17 blocked agent への応答が agent に届くか
- P18 agent の名前変更・focus・終了ができるか
- P19 agent が終了/退室したときの表示の追随

### 2.4 作業継続性

- P20 client を終了→再起動しても agent とプロセスが残るか
- P21 入力途中 (draft) の内容は残るか
- P22 scrollback は再起動後も読めるか
- P23 接続断 (server 停止・再起動) 後に自動復帰するか
- P24 別 workspace へ移動しても対象 agent を追跡できるか

### 2.5 操作性

- P25 主要操作 (workspace 切替・tab 切替・agent focus) に到達する
  までの操作回数
- P26 キーボードだけで主要操作が成立するか (マウス必須の操作があるか)
- P27 目的が同じ操作に複数の入口がある場合、どれが自然か
- P28 破壊的操作 (close/quit) に確認があるか
- P29 現在の状態から「次に何を 할か」が分かるか (モード表示・フォーカス
  表示)

### 2.6 信頼性

- P30 応答しない pane があるとき client 全体が止まらないか
- P31 大量出力・大量 pane での安定性
- P32 client 自身のエラー表示が読めるか
- P33 入力の消失 (typo、esc 连打) が起きないか

### 2.7 応答性能

- P34 起動から操作可能までの実測 (同一ホスト・同一負荷条件)
- P35 workspace 切替・agent focus・terminal 入力の待ち時間
- P36 待ち状態の表示があるか ( busy 表示 )

## 3. 記録

- finding は `docs/design/evidence/tui-parity/<sha8>/findings.json` に
  machine-readable として残す。
- `docs/design/parity/tui.md` §8 には、重大度順の要約と
  「既存 Issue との照合」表を出す。既存 Issue があれば番号と状態を
  併記し、新規|Issue 化が必要なものは起票する。
- verdict が `open` のものは Issue 化するか、次回 probe の対象にする。
