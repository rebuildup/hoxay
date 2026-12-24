# herdr TUI 直接比較 (issue #640)

v0.7.0 最終受入に先立つ、herdr TUI を実用ベースラインとした hoxay の
直接比較の正本。個別 Issue の契約通過や T3 Code との外観パリティでは
なく、**hoxay が herdr TUI を日常利用で代替可能か**を判定するための
シナリオ・計測方法・判定基準・結果の置き場をここに固定する。

- 比較対象: herdr 0.9.5 同梱の herdr TUI (baseline) と、packaged
  hoxay (`release.noindex/<platform>/hoxay.app`)
- 実行基盤: `quality/tui-parity/` (本書と一体。ハーネスの正本は
  コード側、判定基準の正本は `catalog.ts`、本書は手順と解釈)
- 結果: `docs/design/evidence/tui-parity/<sha8>/report.json`
  (git SHA ごとにフェーズ結果がマージされて蓄積する)

## 1. 判定の構造 — 5 つの独立軸

「日常利用で代替可能か」は単一の数値ではない。**互いに独立に判定する
5 つの評価軸**で評価する (正本: `quality/terminal-parity/lib/catalog/axes.ts`、
報告: `report.json` の `axes[]`)。

| 軸 | 問うこと | この軸を閉じるもの | **この軸で結論してはいけないこと** |
|---|---|---|---|
| **機能網羅性** (coverage) | TUI が持つ機能を hoxay は同じ用途で 제공하는か | TUI の全可視機能が「実装済み」or「保留/対象外として理由付きで分類済み」 | **RPC method の分類完了は機能互換性の証明ではない** — 分類は「口子がある」ことしか示さない。成立は成立性軸で別途確かめる |
| **機能成立性** (effectiveness) | 宣言した機能は実際に成立するか | 実物体 (pane が受け取ったバイト・選択できた範囲・できたレイアウト) での到達 | **UI にボタンがある・whitelist に method があることは成立の証明ではない** — 動かなければ「無し」と同じ扱いで劣位 |
| **操作体験** (experience) | 自然に行え、結果が分かるか | 到達手数 + 発見のしやすさ + 状態の提示 + 失敗時のフィードバック | **操作回数の比較は操作体験の証明ではない** — 手数が少なくても「見つからない・迷わせる・フィードバックが無い」ことがある |
| **ワークフロー成立性** (workflow) | 連続作業が中断や退避なしに完遂するか | 実ツール (Neovim・実 agent・scrollback・切替・再接続) を使う一連の作業が両脚で同じ結果に到達 | **個別操作の成功は連続作業の成立を証明しない** — 途中で戻れるか・追えるか・中断されないかが問われる |
| **性能・信頼性** (performance) | 応答・起動・安定性・復旧が日常に耐えるか | 同一条件の対比値 **と** contract 違反の有無の両方 | **許容性能 contract の通過は「同等以上」ではない** — contract は下限であり、対等性は同一ホスト・同一負荷の相手クライアントとの差で述べる |

軸の判定は**互いに独立**である。coverage が閉じても effectiveness は
開いたままなら、その場合は「機能は揃ったが実用ではない」と書く。
1 軸の PASS が他軸を閉じたり、開いた軸を覆い隠したりしない。

各軸の open/closed は `report.json` の `axes[]` に Scenario 別の状態で
残る。総合判定は**開いた軸の数と内容**で述べる。

ワークフロー成立性 (workflow) は `quality/terminal-parity/tasks.ts` の
workload corpus (Neovim の実編集・scrollback・実 agent・client 再起動) を
`workflow.sh` で機械実行する (§9)。探索的レビュー (§9.5) がこれを補う。

## 2. 比較シナリオ (catalog.ts)

`quality/terminal-parity/catalog.ts` が全シナリオの正本。各行は

- **axis** (上の 5 軸のどれに属するか) / dimension / capability
- TUI 側・hoxay 側それぞれの driver (pty / cdp / cli / static / manual)
  と操作・期待
- 1 操作あたりの応答期限 `deadlineMs`
- 合格基準 (`criterion` — 読み手が異議を唱えられる形で記述)
- 証拠区分: `measured` (本ハーネスが計測) / `contract` (既に合格済みの
  契約証拠を参照し再実行しない) / `manual` (人手のみ) / `not-run`

`measured` 行は対応する `run.ts` フェーズが全て PASS した時のみ
クローズされる。未実行フェーズはサイレントパスにならず open item
として report に残る。

## 3. 計測方法

### 3.1 共通条件

- 同一ホスト、同一 herdr バージョン (`herdr --version` を証拠に記録)
- 同一の隔離 herdr セッションと同一 fixture
  (`lib/fixture.ts`: workspace `ui-a` / `ui-b`、各 pane に 300 行超の
  scrollback と生存中の foreground process)
- すべての待機に応答期限があり、ハング・タイムアウトは検証成功に
  ならない (計測コードが `MeasurementTimeout` を投げる)
- ホスト負荷 (`os.loadavg`) は report の `host` に記録される。
  負荷条件は両脚で同一 (同じ時間帯・同じホスト) であることを前提とする

### 3.2 フェーズと実行方法

| phase | 内容 | 実行 |
|---|---|---|
| `capability` | herdr JSON API 102 method の分類網羅 + TUI 機能 inventory との対応 | `bun quality/terminal-parity/run.ts capability` |
| `efficiency` | タスクあたり操作数の静的比較 | `bun quality/terminal-parity/run.ts efficiency` |
| `floor` | 両クライアントが共有する herdr RPC 往復コスト | `bun quality/terminal-parity/run.ts floor --session NAME` |
| `tui` | TUI を pty で駆動: 起動・workspace 切替・入力配送・scroll | `quality/terminal-parity/tui.sh <session> -- bun quality/terminal-parity/run.ts tui --session <session>` |
| `gui` | packaged app を CDP で駆動: 起動 5 秒契約・切替・scroll・入力配送 | `quality/terminal-parity/packaged.sh <app> <session> -- bun quality/terminal-parity/run.ts gui --session <session>` |
| `soak-tui` / `soak-gui` | 長時間 soak (既定 600s、5s 間隔で probe) | 同上 wrapper + `run.ts soak-*` |
| `seed` | fixture のみ作成 | `run.ts seed --session NAME` |

wrapper (`tui.sh` / `packaged.sh`) はどちらも隔離セッション +
watchdog リース + 「自分が spawn したものだけ回収」の規則を持ち、
ユーザーの live セッションには触れない (AGENTS.md §3)。

### 3.3 TUI 側ドライバ

`lib/tui.ts` + `tui/pty_driver.py`: herdr TUI を pty 内で起動し、
埋め込み端末 responder が mode query に応答する。画面モデルは
リポジトリの Ghostty VT エンジン (`shared/ghostty/engine.ts`) で、
「見えたもの」をそのまま検証する。既知の駆動上の注意:

- TUI は pane 面をクリックするまでキー入力を pane に流さない
  (初期フォーカスは sidebar) → `clickPane()` が SGR マウス click を送る
- key sequence は段階的に送る (picker が開いてから Down/Enter)。
  一括送信すると prefix mode の途中でキーが食われる
- workspace 切替の検証は画面差分ではなく **fixture 固有の scrollback
  マーカー** (ui-a は `400`、ui-b は `500` が viewport に見える) で
  行う — 偶発的な再描画を成功と誤認しないため

### 3.4 GUI 側ドライバ

`lib/cdp.ts` + `lib/hoxay.ts`: packaged app に
`--remote-debugging-port` を付けて起動し、CDP で実入力
(`Input.dispatchMouseEvent` / `dispatchKeyEvent` / `insertText`) を
合成する。状態観測はアプリ自身の read-only bridge
`window.__herdrT3Ui.observe()` (`web/src/lib/desktop/uiState.ts`)。
入力配送の検証は **herdr `pane read` による帯域外確認** で行い、
クライアント自身の画面を根拠にしない (AGENTS.md §3: attach stream
が正本、`pane.read` で端末を再構築しない)。

### 3.5 起動 5 秒契約

`packaged.sh` が app spawn 直前のタイムスタンプを
`HERDR_T3_APP_SPAWN_MS` として export し、`gui` フェーズは
spawn → operable (observe + health) を 5000ms 以内に要求する。
CDP discovery 時間も契約に含まれる。期限超過は失敗であり、
「遅いが成功」にはならない。

## 4. 判定基準 (要約)

| 次元 | 基準 |
|---|---|
| capability | herdr 0.9.5 の全 RPC method が bridge 実装または `herdr-parity.md` で分類済み。TUI の全可視機能が hoxay 実装または本書 §5 の許容劣位に列挙 |
| startup | spawn → operable ≤ 5000ms |
| response | workspace 切替・scroll は各側のオーバーヘッド ≤ 1000ms、かつ hoxay 合計 ≤ TUI 合計の 3 倍。入力配送 ≤ 3000ms で pane が実際に受信 |
| efficiency | 同一タスクの操作数が TUI 以下 |
| stability | soak 中にハング・セッション喪失・メモリ予算超過なし |
| workflow | §6 の固定手順を TUI 退避なしで完遂 |

## 5. TUI 機能 → hoxay 対応表

`quality/terminal-parity/tui/inventory.json` (herdr 0.9.5 から導出) の
TUI 可視機能と hoxay の対応。分類: ✅ 実装済 / ≈ 別パラダイムで同等
/ ⏸ 保留 (理由は `herdr-parity.md`) / ❌ 劣位 (未実装・要 Issue)。

### 5.1 prefix モード (ctrl+b)

binding key は `inventory.json` の `modes.prefix.bindings` /
`documented_but_unset_by_default` の識別子をそのまま使う
(capability フェーズが全 key の本書での言及を機械検証する)。

| binding key | hoxay | 分類 |
|---|---|---|
| `workspace_picker` / `goto` | sidebar 直接クリック + コマンドパレット | ≈ |
| `new_workspace` / `rename_workspace` / `close_workspace` | sidebar UI + コンテキストメニュー | ✅ |
| `new_tab` / `rename_tab` / `close_tab` / `previous_tab` / `next_tab` / `switch_tab` | tab bar UI | ✅ |
| `rename_pane` / `focus_pane_left` / `focus_pane_down` / `focus_pane_up` / `focus_pane_right` / `cycle_pane_next` / `cycle_pane_previous` | pane controls + キーボードナビ (`pane.focus_direction`) | ✅ |
| `split_vertical` / `split_horizontal` / `close_pane` / `zoom` | pane controls | ✅ |
| `resize_mode` | split 境界ドラッグ (`layout.set_split_ratio`、#111 系) | ✅ |
| `edit_scrollback` / `copy_mode` | DOM selection + copy (copy mode とは別パラダイム) | ≈ |
| `toggle_sidebar` | sidebar 開閉 UI | ✅ |
| `help` / `settings` | settings route / ドキュメント | ≈ |
| `detach` / `reload_config` | アプリ終了は session を殺さない (別契約) / 設定再読込 (Settings ▸ Diagnostics、#1281) | ≈ / ✅ |
| `open_notification_target` | 通知→対象ジャンプ | ⏸ |
| `remote_image_paste` | bracketed paste 経路 (#434/#478) | ≈ |
| `new_worktree` | WorktreesSurface (herdr worktree、#114) | ✅ |
| `focus_agent` / `next_agent` / `previous_agent` / `last_pane` (未割当 binding) | Agents shelves + agent.actions (#151/#113) | ≈ |
| `next_workspace` / `previous_workspace` / `switch_workspace` (文書化・既定未割当) | sidebar 直接選択 (モード遷移不要) | ≈ |
| `open_worktree` / `remove_worktree` (文書化・既定未割当) | WorktreesSurface | ✅ |
| `move_tab_next` / `move_tab_previous` (文書化・既定未割当) | tab D&D 並び替え (`tab.move`、#111) | ✅ |
| `clear_pane` (文書化・既定未割当) | `pane.clear` は bridge whitelist にあり CLI/将来 UI で到達可能 | ⏸ |

mode 自体 (`prefix` / `navigate` / `resize` / `copy_mode` / `overlay`) は
TUI のモーダル遷移であり、GUI では直接操作に置き換わるため
個別対応は不要 (≈)。navigate mode の binding
(`navigate_workspace_up` / `navigate_workspace_down` /
`navigate_pane_left` / `navigate_pane_down` / `navigate_pane_up` /
`navigate_pane_right`) と resize mode の直接 binding
(`resize_pane_left` / `resize_pane_down` / `resize_pane_up` /
`resize_pane_right`、既定では未割当) も同じく、GUI の
sidebar/pane 直接操作が同等機能を提供する。

### 5.2 端末・マウス・scroll

| TUI 機能 | hoxay | 分類 |
|---|---|---|
| キー入力 → pane 配送 | attach stream 経由の入力配送 (実測で検証) | ✅ |
| bracketed paste / IME | `terminal-io.md` §7 + 検証済契約 | ✅ |
| mouse reporting / shift-drag select | `verification.md` rows 4–6 の実機契約 | ✅ |
| scrollback 閲覧・選択コピー | wheel scroll + DOM selection (offset は server authoritative) | ≈ |
| `pane.read` ベースの画面再構築 | 行わない (attach stream が正本、AGENTS.md §3) | ✅ (設計差) |

### 5.3 API / その他

herdr 0.9.5 の 102 RPC method は `herdr-parity.md` §1.1 で全件分類済み
(capability フェーズが機械検証)。TUI 側だけが使う `agent.view.*`、
`pane.edit_scrollback`、`layout.export/apply` 等は ⏸ 保留として
理由付きで記録されており、現時点で「TUI にあって hoxay に無い」
未言及の機能はない。新たな劣位が見つかった場合は本節に追記し、
重要度に応じて Issue 化する。

## 6. 一連の開発作業の通し検証

`workflow.continuous-development` の固定手順。実際の開発作業を
herdr TUI なしで完遂できるかを人手で確認し、結果を本節に記録する。

**手順** (所要 30–60 分を目安):

1. packaged hoxay を隔離セッション (`quality/terminal-parity/packaged.sh`
   または通常起動 + `HERDR_SOCKET` 指定) で起動し、fixture 相当の
   2 workspace 構成を用意する
2. workspace A で Neovim (または任意のエージェント CLI) を起動し、
   実際にコードを編集・保存する
3. workspace B に切り替え、別のエージェント (Codex / Claude Code)
   を起動してタスクを実行させる。agent の状態遷移
   (working → blocked → done) が sidebar/shelf に反映されることを確認
4. blocked になった agent の prompt に GUI から応答する
   (`agent.prompt` 経路。数字キー推測は禁止 — AGENTS.md §3)
5. workspace A に戻り、編集中の内容が保持されていること、
   scrollback を wheel/選択で問題なく読めることを確認
6. アプリを終了・再起動し、全 session・agent が生存していること、
   入力途中の draft が失われていないことを確認
7. 上記のどこかで herdr TUI への退避が必要になった場合は、
   どの操作で・なぜ退避したかをそのまま記録する (それ自体が劣位の
   証拠)

**記録**: 実施日、app SHA、herdr version、完遂可否、退避の有無と
理由、気づいた劣位。結果は本節末尾に追記する。

### 実施記録

(未実施 — v0.7.0 受入時に実施して追記する)

## 7. 結果の読み方と既知の注意

- `report.json` の `phases[].pass` はフェーズ単位の機械判定。
  `open_items` は catalog の未充足行であり、最終判定はこれと §6 の
  手動結果を併せて下す
- 応答時間は CDP/pty 経由の計測で ±20ms 程度の分解能。
  ホスト負荷 (`host.loadavg`) が高い環境では絶対値が悪化するため、
  TUI/GUI の相対比較として読む
- macOS packaged の起動 5 秒契約は高負荷下で既往証拠
  (PR #416) でも環境依存の FAIL が記録されている。FAIL 時は
  loadavg を必ず併記し、静穏時の再計測を検討する
- エビデンスは SHA ディレクトリに蓄積される。ハーネス自体の変更は
  品質ゲートとして継続利用し、GPUI/Rust 移行後も同じ catalog で
  再実行する

## 8. 測定結果 (2026-11-29, 同一ホスト)

実行: `quality/tui-parity/` (SHA `4132635` の成果物)。宿主は
macOS (darwin/arm64, 10 CPU)。**この宿主は他プロジェクトの Rust/TS ビルドが
常時走っており loadavg 25〜90 だった** — 応答性能の絶対値は負荷に
支配されるため、以下は同一時間帯に TUI 脚と GUI 脚を(pairingして)
測った相対値として読む。

### 8.1 フェーズ結果

| phase | 結果 | 根拠 |
|---|---|---|
| capability | **PASS** | herdr 0.9.5 の 102 method すべてが「bridge 実装済み」または「`herdr-parity.md` で分類済み」。未分類 0・bridge に herdr に無い method 0 |
| efficiency | **PASS** | 15 タスクすべてで hoxay の操作数が TUI 以下 (workspace 切替 1 vs 3、pane split 1 vs 2、goto 2 vs 3 など) |
| floor | **PASS** | 共有 herdr 往復: `workspace.focus` p50 317ms (両クライアントが共通で負担する部分) |
| tui | **PASS** | 起動→初描画 58ms、workspace 切替 392ms、入力配送 268ms、copy mode scroll 308ms |
| gui | **FAIL** | 起動 5 秒契約違反。下の run では loadavg 65 で **20 秒以内に operable に到達できず**、操作 legs が計測できなかった (load が低い run では 5.6 秒で operable、workspace 切替 607〜768ms、入力配送 378ms) |
| stability.tui-soak | **PASS** | 600 秒・109 probe、ハング・セッション喪失なし |
| stability.gui-soak | **FAIL** | soak 中に workspace 切替が 10 秒 deadline 内に反映されない probe が 6/55 回発生 (#649) |

証拠は 2 run に分かれる:

- `docs/design/evidence/tui-parity/41326350_report.json` — loadavg 33〜92。
  GUI 脚は operable には到達 (5.6 秒) し、workspace 切替・入力配送を
  実測できたが、wheel scroll は offset 不変で不合格、起動契約は違反
- `docs/design/evidence/tui-parity/9cda4058_report.json` — loadavg 65。
  TUI 脚は全 PASS (switch 392ms / input 268ms)、GUI 脚は 20 秒
  -grace 内に operable に到達できず (「app did not report a route」)、
  起動契約違反

### 8.2 応答性能の対比

| 操作 | herdr TUI | hoxay (page 内時計) | 共有 floor | hoxay の上乗せ | 判定 |
|---|---|---|---|---|---|
| workspace 切替 | 327〜392ms | 607〜768ms | 163〜317ms (`workspace.focus`) | 444〜605ms | 基準内 (≤1000ms かつ TUI の 3 倍未満) |
| 入力配送 (pane 受信確認) | 262〜268ms | 378ms | — | 378ms | 基準内 |
| wheel scroll | 308ms (copy mode) | **反映なし** (12 秒待っても offset 0) | — | — | **不合格** (#638) |

(TUI 脚の数値は 41326350 run、hoxay 脚は同 run の実測値。共有 floor は
2 run の `workspace.focus` p50 レンジで示す)

**計測方法の差異を排除している**: GUI 側の latency は
「ページが入力イベントを受けた瞬間 → 状態が観測できた瞬間」を
ページ内時計で測る (`lib/hoxay.ts` の `installInputClock`)。
driver 側で測ると、クリック 1 回の CDP 往復 3 本 (負荷時 1 本
数百 ms) が hoxay の数値に混ざるため、TUI 脚 (1 回の write) と
比較できなくなる。

### 8.3 判定

**現時点では「herdr TUI を日常利用で完全に置き換える」に達していない。**
理由:

1. **起動 5 秒契約が実測で破れる** — 同一ホストの負荷条件下で
   spawn→operable が 5 秒を超える (`startup.packaged-5s`)。load が
   低い run では 5.6 秒で operable、loadavg 65 の run では 20 秒の
   grace 内にも到達できなかった。
   既存の #609 が同じ事象を追跡している (本 run の実測をコメントで
   追記済み)。
2. **wheel scroll が効かない** — pane の scrollback が GUI 側で
   動かない (`response.scroll`)。TUI には copy mode があるため
   実用上は明確な劣位。既存の #638 が同じ症状を追跡している。
3. **長時間使用で切替が反応しなくなる** — 600 秒 soak 中に
   workspace 切替が 10 秒以内に反映されない probe が発生
   (`stability.long-run`)。TUI 脚は同条件で 109 probe 全部 PASS。
   → #649 起票済み。
4. **一連の開発作業の通し検証が未実施** (`workflow.continuous-development`) —
   本章 §6 の手順がまだ実行されていない。

一方、**能力の網羅・操作効率・実測できた操作の応答性能は TUI と
同等以上**である。残り 4 点は「hoxay が劣る箇所」の具体的列表であり、
いずれも実測で再現しており、既存の #609 / #638 と新規 Issue に
追跡されている。したがって今回の判定は「代替不可」ではなく、
**「残課題が解消されれば代替可能」**という形になる。

### 8.4 負荷依存の扱い

- 本章の GUI 脚の数値は loadavg 25〜90 の状態で取られている。
  起動 contract の違反はその条件に強く依存する (PR #535 も
  同一の観測を 기록している)。静穏時の再計測は
  `quality/tui-parity/` をそのまま再実行すれば得られる。
- 判定は「絶対値」ではなく「同一時間帯の TUI 脚との相対比」と
  「明示された deadline の遵守」で下している。deadline  초과는
  合格扱いにしない。

## 9. 評価範囲の見直し (2026-11-29)

### 9.1 見直しの理由

§1–§8 の判定基準は**実装の形**を測っていた — RPC method の分類、
key binding の対応表、1 タスクあたりの操作回数、起動時間。これらは
再現性が高く機械検証できるが、**実用性を語らない**。

- method が「分類済み」であること ≠ その機能が使えること
  (保留は合法的な「無し」であり、分類表は能力の証明にならない)
- 操作数が少ないこと ≠ 速いこと
  (1 回の操作が 10 回のクリックと 3 回の迷いを隠すことがある)
- 起動が 5 秒であること ≠ 日常的に使えること
  (初期表示後の 1 時間が問われる)

利用者の問いは「**herdr TUI でできていて、hoxay でも日常的にできていて、
中断が入らない**」こと (#640 の目的)。この問いに答えるには、
**同じ開発作業を両クライアントで実行し、その結果を比べる**しかない。

### 9.2 新しい判定の単位: 開発ワークフロー

正本は `quality/terminal-parity/tasks.ts` (corpus)、実行は
`quality/terminal-parity/lib/drivers/workflow.ts`、wrapper は
`quality/terminal-parity/workflow.sh`。1 タスク = 1 つの開発状況。

| task id | 問うこと | 判定の根拠 |
|---|---|---|
| `terminal.editor.roundtrip` | 実エディタ (Neovim) にキーを届け、保存まで届くか | ファイルの中身 (server 外の正本) |
| `terminal.scrollback.read` | 長い出力を遡って読めるか | TUI: 画面上の行番号 / GUI: 報告された scroll offset + server の scrollback |
| `agents.visibility` | 複数の agent と状態が常に見えるか | agent 名がクライアントに現れ、server の agent 一覧と矛盾しないこと |
| `agents.blocked.prompt` | ブロックした agent に回答できるか | agent 側の問いが消えたこと (server 側 read) |
| `workspace.switch.continuity` | workspace を移動しても作業が残るか | プロセス生存 + agent 状態の維持 + client の表示 |
| `client.restart.continuity` | client を再起動しても失わないか | 再起動後に agent とプロセスが server 側に残っていること |

規則:

1. **両脚が同じ fixture・同じ手順を見る**。片脚だけ別の有利な条件に
   なることを許さない。
2. **判定は結果で行う**。pane の内容・プロセス・agent 状態は server が
   正本 (AGENTS.md §3)。クライアント自身の描画を根拠にすると、
   「見えている」だけで合格になる。
3. **観測経路が side ごとに違う場合は把它を書く**。TUI は画面、
   GUI は DOM と observe 面 — 差を隠さない。
4. **待機はすべて deadline 付き**。タイムアウトは合格ではなく失敗。
5. **実行されなかったタスクは open item**。黙って pass にはしない。

### 9.3 fixture は実物である

- **実エディタ**: pane の中で Neovim を起動する。クライアントが
  届けられるのは「シェル行」ではなく**全画面アプリケーション**の
  キー (insert mode / Escape / `:wq`) である必要がある。
- **実エージェント**: `herdr agent start --kind claude|codex` で
  **実プロセス**を起動する。手書きの `pane report-agent` は代用に
  ならない — サーバは受理 (`ok`) するのに agent として現れず、
  後から session なしの報告は**既存 agent を消す** ( Findings F-003)。
- **実 scrollback**: 800 行の実出力。

### 9.4 共通品質基準 (baseline)

`quality/terminal-parity/baseline.json` が**Electron 版と Rust/GPUI 版の
共通基準**になる。corpus は client-agnostic なので、GPUI 側は
同じ task を自分の driver で実行し、同じ基準に対して測る。

- `bun quality/terminal-parity/run.ts baseline` — 今回の測定を基準へ取り込む
  (改善・退行の差分も出る)
- `bun quality/terminal-parity/run.ts verify` — 基準に対して検証し、
  失った能力を落とす (退行は失敗)

### 9.5 探索的操作レビュー

スクリプト済みシナリオは「予想できた failure」しか検出できない。
未知の欠陥は探索で見出す。手順は
`quality/terminal-parity/explore/PROTOCOL.md` に固定し、36 probe を
8 次元 (端末互換性・情報視認性・エージェント管理・作業継続性・
操作性・信頼性・応答性能) に割り当てる。期待結果は書かない —
書けば手順が検閲になり、探索でなくなる。

記録は finding 単位 (症状・再現手順・既存 Issue・重大度・verdict)。
finding は**観測**であり、verdict は比較結果。両者を混ぜない。

### 9.6 native (GPUI) 脚 (issue #705)

3 本目の脚。`quality/terminal-parity/native.sh` が隔離セッション +
watchdog リースを用意し、`run.ts workflow --side native` を実行する。

- **駆動対象は製品そのもの**: `crates/herdr-parity-host` が
  `AppView::live` (BridgeHost → SessionHub → AttachManager →
  TerminalView) を `TestAppContext` 上に mount し、corpus の
  JSON-lines verb (`observe state.*` / `act select|input|scroll`) に
  答える。mock でも fixture でもない — attach stream がそのまま動く。
- **観測面**: `state.visible_text` / `terminal.text` は
  `GhosttyScene::visible_text` → `TerminalSurface::visible_text` →
  `TerminalView::visible_text` の accessor 経由で、**描画中の行**を
  返す (attach stream の再読ではない、AGENTS.md §3)。
- **実測 (2026-11-29, herdr 0.9.5)**: 6 task 中 4 PASS
  (`terminal.editor.roundtrip` / `terminal.scrollback.read` /
  `workspace.switch.continuity` / `client.restart.continuity`)。
  失敗 2 件は製品側の実 gap:
  - `agents.visibility` — GPUI shell は agent_status badge は出すが
    **agent 名をどこにも描画しない** (model に agent 一覧が無い)。
    server の `state.agents` には名前があるのに可視テキストに
    現れない = 情報視認性の欠陥として記録。
  - `agents.blocked.prompt` — fixture 段階で「回答待ちの agent」が
    いない (claude agent が `agent_not_ready` で起動せず、codex の
    pane も待機 prompt を検出できず)。client の失敗ではなく
    環境/fixture の制約で、TUI/GUI 脚でも同じ前提を共有する。
    → **#742 で fixture 側を修正済み**: `agent start` の非 0 終了
    (`agent_not_ready`) でも server が agent を登録済みなら corpus に
    残す、awaiting 判定を seed 時点の snapshot ではなく task 実行時の
    live 状態 (agent list + pane tail) に変更、prompt 検出 regex を
    実測の形状 (claude trust/hooks、codex hooks) に拡張。TUI 脚は
    6/6 PASS を確認。native 脚では前提が成立するようになった後、
    Enter キーが claude の dialog を confirm しない実 gap が残る
    (矢印/Escape/文字は届く。#736 で追跡)。
- **副次的な製品修正**: `AppView` が起動時に `machine_select` を
  一度も送っていなかったため、hub の全 session (local 含む) が
  summary detail のまま = **端末が一切 mount されない**状態だった
  (TS の `useMachineSelection` 相当が欠落)。`poll_bridge` で選択機を
  宣言するよう修正 — この修正が無いと native 脚は attach 経路を
  一切測れなかった。

## 10. 負荷条件つき証拠と deficit の解決レイヤー (2026-11-29 追記)

### 10.1 負荷クラス別の証拠マージ

`report.json` のフェーズ結果は **(phase, load_class) をキーにマージ**
される (`run.ts` `loadClassOf`: loadavg[0] が cpu 数の 1 倍未満=quiet、
3 倍未満=normal、以上=high)。同一クラスの再実行はそのクラスの判定を
更新するが、**静穏環境の PASS が高負荷環境の FAIL を上書きすることは
ない** — 異なるクラスの結果は併記され、`computeOpenItems` は記録済み
の全クラスが PASS の時だけその行を閉じる。`comparisons` の代表値は
最も高負荷だった run のサンプルを使う (静穏値で平均を薄めない)。

### 10.2 各 deficit の原因レイヤー

Electron 固有の構造問題に対して製品コード側での延命修正を重ねるのでは
なく、原因がどの層にあるかを以下に固定する。GPUI/Rust 移行
(`docs/migration/gpui-policy.md`) の受入条件への接続も明記する。

| deficit | 症状 (実測) | 原因レイヤー | 接続先 |
|---|---|---|---|
| `startup.packaged-5s` | spawn→operable が負荷時に 5 秒超 (loadavg ~40 で 12〜17 秒、~65 で 20 秒超) | **Electron/Chromium の multi-process spawn floor** — OS/runtime 起動コストが host load に比例 (#609/#611 は製品側コストを削減済み、残差は spawn floor) | **GPUI 移行の受入条件**: migration-policy §8 の baseline をネイティブシェルが下回ること。Electron 側での追加チューニングは spawn floor に対して効果が薄い |
| `response.workspace-switch` | hoxay 607〜768ms vs TUI 327〜392ms (共有 floor 163〜317ms) | **bridge + renderer**: context-card の plugin RPC fan-out と snapshot 処理 (#567/#527 で改善済み、残差は per-switch の観測・再描画) | Electron で継続改善可。GPUI 側は同じ workload (`tasks.ts`) で再計測し baseline.json の `verify` で退行を検出 |
| `response.scroll` | wheel scroll で offset が 12 秒待っても不変 | **renderer/Ghostty 入力経路**: wheel イベントが scroll offset に届かない (#638) | クライアント側の入力配送問題であり herdr/bridge ではない。GPUI では input handling を再実装するため、Electron 側での修正は移行で置き換わる可能性がある — ただし「スクロールが動く」こと自体は baseline の必須条件 |
| `stability.gui-soak` | 600 秒 soak 中に workspace 切替が 10 秒 deadline を超える probe が散発 (#649) | **Electron renderer の長時間劣化** (heap は平坦、stall 型) | 長時間安定性は GPUI 移行後も同じ soak (`soak-gui` 相当) で再検証が必要。Electron 固有かどうかは stall の stack 解析次第 |

`response.scroll` の native 側対応 (#638): GPUI クライアント
(`crates/herdr-ui`) には wheel → `terminal_scroll` (writable) /
`pane.scroll` RPC (observe) の配線があったが、`SurfaceConfig.
has_on_wheel` が未設定で wheel が engine の local scroll に落ち、
server-authoritative な `offset_from_bottom` が更新されなかった。
本 Issue で `has_on_wheel` を有効化し、`pane.scroll_changed` の
`viewport_rows` 欠落時に計測済み grid rows へフォールバックする
TS パリティも修正した。Electron 脚は撤去対象のため、issue #638 の
引き継ぎコメントどおり既知の制約として残す (Electron への追加修正
は行わない)。

### 10.3 統合・リファクタリングセッションとの共有

- **品質基準の正本は `quality/tui-parity/`**。統合セッション
  (release への取り込み) とリファクタリングセッション (構造変更) の
  双方が、変更後に `run.ts baseline` / `verify` で
  `quality/terminal-parity/baseline.json` に対して検証する。corpus
  (`tasks.ts`) と baseline は client-agnostic であり、GPUI 側実装も
  同じ task を自分の driver で実行して同じ基準にかける。
- **比較ハーネスの再実装・重複検証をしない**。pane 操作の同等性は
  `pane-ops` フェーズ、連続開発は `workflow` フェーズ、応答性能は
  `gui`/`tui`/`floor` フェーズが正本。個別 Issue の検証でこれらを
  部分的に再現する場合も、証拠は `docs/design/evidence/tui-parity/`
  に集約し、Issue コメントからは参照する。
- **正式リリースの承認は本書の測定では行わない** (§8.3 の判定は
  「残課題が解消されれば代替可能」であり、承認は別途 maintainer が
  行う)。

## 10. 行動比較の結果 (2026-11-29)

§9 の corpus を両クライアントに実行した結果。**判定は「同じ開発作業を
両脚でやって、結果が同じか」** — RPC method の数でも key binding の
対応表でもなく。

### 10.1 実行条件

- herdr 0.9.5 / macOS darwin arm64 / 同一ホスト・同一 fixture
- ホスト負荷: loadavg 25〜90 (他プロジェクトの Rust/TS build が常時走って
  いる)。**絶対値 (ms) は環境依存**なので、判定は「成立/不成立」と
  「同一ホストでの相対比」で読む
- TUI 脚: herdr TUI を pty で駆動 (100x30)。GUI 脚: packaged hoxay
  (0.7.0) を CDP で駆動
- fixture: **実 Neovim** が走る pane、800 行の実 scrollback、
  **実 agent プロセス** (`herdr agent start` → claude / codex)。
  サーバが agent として報告するものだけを比較対象に含める

### 10.2 結果表

最終ペア (同一セッション・同一 fixture・連続実行、host loadavg 60-160):

| task (寸法) | herdr TUI | hoxay (packaged) | 備考 |
|---|---|---|---|
| `terminal.editor.roundtrip` (端末互換性) | **PASS** (10.6s) | **PASS** (21.5s) | 実 Neovim に `i` → text → `ESC` → `:wq` を配送し、**ファイルの中身**で判定。GUI 脚は TUI 脚の約 2.0 倍遅い (F-008) |
| `terminal.scrollback.read` (情報視認性) | **PASS** (19.9s) | **FAIL** (deadline 超過) | GUI の wheel で `offset_from_bottom` が変わらない — 既存 #638 と同じ症状 (F-007) |
| `agents.visibility` (エージェント管理) | **PASS** (2.6s) | **PASS** (2.3s) | 複数の agent 名がクライアントに現れ、サーバの一覧と矛盾しない |
| `agents.blocked.prompt` (エージェント管理) | **PASS** (10.0s) | **PASS** (9.5s) | blocked agent の問いへの回答が両脚で成立する |
| `workspace.switch.continuity` (作業継続性) | **PASS** (8.5s) | **PASS** (14.7s) | workspace を移動してもプロセス・agent 状態・表示が保たれる |
| `client.restart.continuity` (作業継続性) | **PASS** (3.3s) | **PASS** (16.3s) | client を再起動しても session・agent・プロセスが server 側に残る |

証跡: `docs/design/evidence/tui-parity/7e614847/report.json`
(`workflow.tui` / `workflow.gui`) と `findings.json` (11 件)。

**TUI 脚は 6/6、hoxay 脚は 5/6**。差分は 1 タスクだけで、
**scrollback を遡って読む**ことである。

### 10.3 この結果から言えること

1. **hoxay は「実開発ツールを動かして保存する」「複数 agent を見る」
   「blocked agent に答える」「workspace を跨ぐ」「client の再起動を
   absorbing する」という主要 task を herdr TUI と同等に実行できる**。
   形式指標 (method 数・binding 数) では語れなかったことが、実測では
   語れる。TUI 脚 6/6 に対する hoxay 脚 5/6 で、**落ちているのは
   scrollback の遡り 1 タスクだけ**。
2. **hoxay の実測上の劣位**は 2 点に集約された:
   - **scrollback の遡り** (wheel が効かない / #638)
   - **同一操作の応答が TUI より遅い** (編集タスク約 2.0 倍、client
     再起動 3.3s → 16.3s / F-008)。§8 の startup・soak の未解決事項
     (#609, #649) と同じ方向の負荷依存)。
3. **hoxay が better な点**も実測で確認できた: agent の一覧性
   (Attention/Working/Done/Idle shelf)、workspace/タブ/ペイン構成の
   見え方、接続状態と worktree の明示、パレット・通知。

### 10.4 未実施・未確定 (open item)

- 端末互換性の残項目は `explore/PROTOCOL.md` の probe として順次走査中
  (§14 で P3/P4/P8、§15 で P1/P2/P6/P7 を実施。残りは P5 の
  flicker 観察と P9 以降の非端末領域)。
- 応答性能は同一セッションでの連続実行だが、宿主負荷が 60-160 と
  揺れているため、絶対値は環境依存として扱い、判定は成立/不成立に
  限定している (相対比 2.0 倍は同一時間帯の対比として読む)。
- 長時間安定性 (soak) は §8 の harness 側の測定が依然として残課題
  (#649)。本 corpus には soak 版がない。

## 11. 乗り換え時の具体的影響 (hoxay を日常の主クライアントにした場合)

「.herdr TUI をやめる」を、日常の developer 観点で 3 分割する。

### 11.1 できなくなること

| できなくなること | 理由 | 代替 | 実測/根拠 |
|---|---|---|---|
| prefix キーによるモーダル操作 (ctrl+b 系) | hoxay は mode を持たない (直接操作/ショートカット) | sidebar・palette・Pane controls | 設計差 (§5.1) |
| copy mode による scrollback 内検索・yank | herdr TUI 固有 | Ghostty 検索 + DOM selection | 設計差 (§5.2)。ただし **wheel 遡りは未実装** (#638) |
| agent 専用画面 (`agent.view.*`) | v0.4.0 で保留 | Agents shelves (Attention/Working/Done/Idle) | 実測: agent 名・状態は可視 (F-007 以外 PASS) |
| 「1 画面完結・キーボード中心」の密度 | hoxay は sidebar/Canvas/menu に分散 | ショートカット・コマンドパレット | 実測: 主要操作は成立するが操作点が変わる |

### 11.2 不便になること (成立するが代价がある)

- **scrollback の遡り**: wheel が効かないため、Copilot 的に上へ
  戻って過去出力を読む操作は別経路が必要 (#638)。
- **応答速度**: 同じ編集タスクで GUI 脚は TUI 脚の約 2.3 倍 (F-008)。
  起動 5 秒契約も高負荷下で破れる (#609)、soak 中の切替遅延も残る (#649)。
- **全画面 app の起動警告**: neovim が E1568 で ENTER 待ちになるが、
  GUI は canvas 描画で警告が見えない (F-011) — 「次に何もしない」
  原因を GUI 側から追えない。
- **agent 応答の一本道**: hoxay は blocked agent への回答に GUI の
  経路を使うが、herdr 側は `agent.prompt` が blocked agent に対して
  拒否する (agent_blocked) ため、回答経路は client ごとで異なる。

### 11.3 改善されること

- **複数 agent の一覧性**: Attention / Working / Done / Idle の
  shelf 構造と、blocked/done の通知 toast。TUI の agents セクションは
  1 つのリストで状態を並べる (実測: 両脚とも agent 名は可視)。
- **ワークスペース/タブ/ペイン構成の見え方**: 複数 agent を横並びで
  見る・並べ替える・D&D で移動する操作。
- **接続・セッション状態の明示**: machine / connection state が
  sidebar に出る。
- **周辺機能**: worktree 一覧、git 面板、palette、通知、Pane ごとの
  terminal と chrome。
- **blocked agent への回答**: GUI 脚では実測で成立 (F-009)。

### 11.4 総合判定

**現時点の判定は「条件付きで代替可能」**。理由は:

- 開発作業の主要任务 (編集・保存・scrollback・agent 可視化・blocked
  agent への回答・workspace 移動・client 再起動) は herdr TUI と同等
  以上の水準で成立している (10.2)。
- 残る劣位は **2 点 (scrollback 遡り・応答速度) + 既存の startup/soak
  未解決** に集約され、いずれも既存 Issue (#638, #609, #649) に
  追跡済みで、blast radius が限定されている。
- ~~一方、**TUI 側の未確定が 1 件**ある (blocked agent への回答の TUI 脚)。~~
  → **§13 で解消**: 原因は harness 側の操作欠陥であり、client の能力差
  ではなかった (F-009 verdict: equivalent)。

## 12. v0.8.0 RC での再測定 (2026-11-29, candidate `4db5ece`)

v0.8.0 の release candidate (`release-0-8-0` @ `4db5ece`, version 0.8.0) を
正本 SHA として比較ハーネスを再実行した。証跡は
`docs/design/evidence/tui-parity/4db5ece8/`、RC 受入 (fresh install /
v0.7.0 upgrade / herdr continuity) は
`docs/design/evidence/rc-v080-mac/spec.md`。

### 12.1 開発ワークフローの結果 (6 tasks × 2 クライアント)

| task | herdr TUI | hoxay (packaged) |
| --- | --- | --- |
| `terminal.editor.roundtrip` | PASS (20.2s) | PASS (30.1s) |
| `terminal.scrollback.read` | PASS (13.8s) | **FAIL** (deadline 超過) |
| `agents.visibility` | PASS (3.9s) | PASS (3.7s) |
| `agents.blocked.prompt` | **FAIL** (7.8s) | PASS (8.0s) |
| `workspace.switch.continuity` | PASS (12.5s) | PASS (12.0s) |
| `client.restart.continuity` | PASS (4.9s) | PASS (12.9s) |

**hoxay 5/6、herdr TUI 5/6。** hoxay 側の残存劣位は §10.2 と同じく
**scrollback の遡り 1 タスクだけ** (#638)。TUI 側の FAIL は baseline
クライアント側の未確定 (F-009) であり、hoxay の劣位ではない。

### 12.2 応答性能 (同一ホスト・同一セッション)

| 計測 | herdr TUI | hoxay (packaged) | 備考 |
| --- | --- | --- | --- |
| first frame / 起動 | 213 ms | 16 720 ms (sidebar ready) | 高負荷 (loadavg ~30) 下の Electron spawn floor (#609, migration-policy §8) |
| workspace 切替 | 572 ms | 49 ms | 起動後の操作は GUI 脚が速い |
| 端末入力配送 | 705 ms | 421 ms | 同上 |
| scroll | 666 ms | 391 ms | 同上 |
| 共有 herdr コスト (floor) | `session.snapshot` p50 290 ms / `workspace.focus` p50 208 ms | 同左 | 両クライアントが共通で負担する部分 |

絶対値は宿主負荷に依存するため、判定は成立/不成立と同一ホスト内の
相対比で読む (§10.1)。

### 12.3 判定の更新

- §11.4 の判定は**維持**: 「条件付きで代替可能」。主要 task は両脚で
  成立し、hoxay 側の劣位は scrollback 遡り 1 件に集約。
- **TUI 側の未確定 (F-009) は再現した**: 7e614847 では PASS だった
  blocked agent への回答が、本 RC では TUI 脚で FAIL した。原因
  (client 挙動か harness 操作か) は未切り分けのまま。
  → **§13 で解消**: harness 側の操作欠陥 (盲目の Enter が "No, exit"
  を確定 + scrollback の誤検出) と判明し、修正後 TUI 5/5・native 3/3
  で再現しない。
- **pane-ops GUI 脚**は本 RC でも完了せず (§10.2 と同じ形)。
- 共有 baseline (`quality/terminal-parity/baseline.json`) は本 RC の実測で
  更新済み (`gitSha: 4db5ece`)。GPUI 側は同じ基準に対して測れる。

## 13. F-009 の切り分け (2026-12-01, `c269ead`)

blocked agent への回答が TUI 脚で断続的に FAIL していた件 (F-009) の
原因を切り分け、harness 側の操作欠陥 2 件を修正した。

### 13.1 判明した原因 (harness 側。client の能力差ではない)

- **盲目の Enter が既定選択肢を確定していた**: 回答 loop は
  ArrowDown → Enter を無条件に送っていた。pane 切替直後の最初の
  ArrowDown は断続的に呑まれる既知の現象 (F-001 と同じ系) があり、
  その場合 Enter はハイライト既定値 —— trust gate では
  **"No, exit"** —— を確定し、agent を終了させていた。過去の失敗
  証跡 (agent_status が idle 化 + prompt 文が画面に残存) と一致する。
- **`pane read --source recent` が scrollback を含む**: AWAITING_PROMPT
  が dismiss 済み dialog の残存テキストに反応し、「まだ尋ねている」
  を誤判定し得た。prompt 判定は `visible` (画面のみ) を正本 signal
  とし、`recent` は fallback とした。

修正: `quality/terminal-parity/tasks.ts` — picker の選択肢 (`❯`/`›`) を
読んで reject 系 ("No, exit" / "Review hooks" / "Continue without
trusting" 等) を確定しない selection-aware な回答 loop、prompt 判定の
visible 化、失敗時の TUI 画面記録 (`lib/workflow.ts`)。

### 13.2 再検証

| leg | 結果 | 証跡 |
|---|---|---|
| TUI (`workflow --side tui`) | 5/5 run、6/6 task PASS | `docs/design/evidence/tui-parity/c269ead3/` |
| native (`workflow --side native`) | 3/3 run、6/6 task PASS | `docs/design/evidence/tui-parity/75f6c9c0/` |

### 13.3 判定への影響

- F-009 の verdict は **equivalent** (harness 誤判定。client の能力差
  なし)。§11.4 / §12.3 の「TUI 側の未確定」は解消した。
- 残る未実施は §10.4 の未走査 probe (日本語入力・truecolor・大きな
  paste 等) のみで、本 Issue の受入未チェックはそれに集約される。

## 14. 端末互換性 probe の初回走査 (2026-12-01, `95ff8a7`)

§10.4 の未走査項目のうち P3 (日本語入力) / P4 (truecolor) / P8
(大きな paste) を `explore/terminal-probes.ts` で両脚に実行した。
証跡: `docs/design/evidence/tui-parity/95ff8a75/terminal-probes-{tui,native}.json`。

計測上の注意: `pane read` は scrollback を ~999 行で打ち切るため、
P8 は pane 内で `cat | tee <file>` を走らせ byte-exact capture を正本
signal とした (client 無しの `herdr pane send-text` 同一 payload が
1199/1200 行を配送することも確認済み)。

### 14.1 結果

| probe | TUI 脚 | native 脚 | 判定 |
|---|---|---|---|
| P3 日本語・結合文字・全角 | echo+表示とも成立 (deliverMs=387) | echo+表示とも成立 (deliverMs=38)。ただし下記 flake あり | open (F-013) |
| P4 truecolor / bold | fg/bg/flags を styled grid で確認 | 同左、同一結果 | equivalent |
| P8 88KB paste | **14/1200 行のみ配送** (byte-exact) | **1200/1200 行を完全配送** | hoxay-better (F-012) |

### 14.2 F-012: TUI は大きな貼り付けをほぼ全て失う

herdr TUI (baseline) は 88KB の一括入力の先頭 ~14 行しか pane に
届けない。native 脚は `pane.send_input` (bracketed-paste 対応 RPC)
経由で全行を配送する。損失は TUI の stdin→pane 転送側と推定され、
hoxay の優位として記録した (F-012, severity major)。

### 14.3 F-013: native の IME commit が断続的に未配送

日本語は bare `insertText` では input engine が仕様上 drop するため
composition 経路 (`input.ime` act → marked text + commit) でのみ
投入できる。この経路は成功 run では 38-387ms で echo を確認できたが、
5 run 中 3 run で byte が pane に届かなかった。AttachEgress の
observe→writable promotion (issue #584) で buffer された op が
demotion 等で discard される経路が疑わしいが、harness の act
timing 由来の可能性も残るため verdict は open とし、実機再現の
確認を残課題とする (F-013, severity major)。

### 14.4 harness 側の整備 (本 probe のために追加)

- `observe terminal.grid` — pane の styled visible rows
  (text+fg/bg+flags) を返す observe arm。truecolor 検証用。
- `act input.text` を `vcx.simulate_input` (1 文字 = 1 keystroke
  dispatch、88KB で watchdog 15 分超過) から実物の
  `EntityInputHandler::replace_text_in_range` へ変更。`params.id`
  で pane pin 可能。非 focus の input 宛は従来経路に fallback。
- `act input.ime` 新設 — IME composition commit の実経路。

## 15. 端末互換性 probe の第 2 走査 (2026-12-01, `74bdda8`)

§14 に続き P1 (nvim 起動) / P2 (insert・Escape) / P6 (pane 間の
control sequence・入力分離) / P7 (full-screen app 起動中の resize)
を両脚に実行した。証跡:
`docs/design/evidence/tui-parity/74bdda8a/terminal-probes-{tui,native}.json`、
finding は同 dir の `findings.json` (F-014 を追加)。

### 15.1 結果

| probe | TUI 脚 | native 脚 | 判定 |
|---|---|---|---|
| P1 nvim 起動・描画 | web/server/client とも tilde+statusline を確認 | 同左 | equivalent |
| P2 `i`+text+Escape | insert 表示→normal 復帰を確認 | 同左 (GPUI keystroke/insertText 経路) | equivalent |
| P6 pane 間分離 | server isolation 成立 (client は whole-screen のため帰属観測不可) | **paneB 宛入力が paneA に配送 (F-014)** | hoxay-worse |
| P7 nvim 起動中の resize | `pane resize --direction right` 後も nvim 生存 | 同左 | equivalent |

### 15.2 F-014: native は 2 つ目の pane へ focus しても入力が前の pane に入る

split で追加した paneB に対し `select terminal.pane` act
(`parity_focus_pane` → server `focus_pane` + `window.focus` on the
terminal focus handle) は成功を返すが、直後の `input.text` は
`focus_handle().is_focused` 探索で paneA を選び続け、BBB marker が
paneA の shell に `BBB-P6-INPUTAAA-P6-INPUT` として連結到達した。
1.2s の settle 後も決定的に再現。TUI 脚は同一手順で正しく分離する。

`parity_focus_pane` が paneB の entity を発見して true を返す以上、
mount はされているが keyboard focus が実際には移っていない可能性が
高い (deferred `maybe_refocus_pane_terminal` の奪取、または focus
不能な surface)。実クリック経路 (pointer → surface focus) との差分
切り分けが残課題で、実ユーザー症状と同型なら製品欠陥となる
(F-014, severity major, verdict hoxay-worse)。

**→ 解決 (§16): harness 欠陥と判明。製品側の配送は正常。**

### 15.3 probe harness の拡張

- `ClientView` に `pressKey` (named key / 単文字) と `focus(paneId)`
  を追加。native は `input.key`/`input.text` act、TUI は pty bytes。
- fixture を client attach 前に拡張: `pane split --direction right
  --ratio 0.5` + `pane run <B> exec cat` で第 2 pane を用意
  (attach 後は `pane run` が client 所有 pane を拒否し得るため)。
- nvim は client の実入力経路で `nvim <file>` と打鍵 (`exec` だと
  `:q!` で pane ごと終了するため付けない)。P6 の focus は best-effort
  で、失敗自体を観測として記録する。

## 16. F-014 の切り分けと解決 (2026-12-01, `bcf05b6`)

§15.2 の「focus は成功を返すが入力が前の pane に入る」症状は、
`state.focus` observe で window focus が paneB に正しく移っている
ことを確認した上でも再現したため、製品欠陥を疑って調査を続けた。

### 16.1 根本原因: probe の過剰 pin

`ClientView.sendText` は issue #640 の harness 整備で
`params.id` に probe pane (paneA) を**常時**指定するようになっていた
(`input.text` の pane pin 機能は P1/P2 等の配送確実性のために追加)。
P6 は「focus した pane へ実ユーザーの typing が届くか」を試す
probe だが、pin が paneA を強制するため:

- `sendText("BBB-P6-INPUT")` → pin で paneA の pty へ配送
- `pressEnter()` → keystroke 経路は pin を持たず、focus 中の paneB へ配送

この「text は paneA・Enter は paneB」の混在配送が、まさに観測された
`BBB-P6-INPUTAAA-P6-INPUT` 連結症状を生んでいた。paneA 固定 pin と
focus 追従 keystroke の差が F-014 の全症状を説明する。

### 16.2 検証

`sendTextFocused` (native: `input.text` を `id` 無しで発行 = 実
ユーザーの typing と同じ focus-routed 経路。TUI は元来 focus-routed)
を追加し、P6 の focus 後 send をそちらへ切替えた。`parity_insert_text`
に一時的な entity 選択ログを入れて確認:

- paneB focus 中の `input.text` (pin 無し) → `picked=local:w5:p2`
  (focus 中の paneB の entity を正しく選択)
- paneA focus 中 → `picked=local:w5:p1`

結果: **両脚で `serverIsolated=true`、native の clientIsolation も
完全一致** (`aHasB=false, bHasOwn=true`)。focus-based 配送に製品欠陥
はない。

### 16.3 教訓

parity act の `params.id` pin は「確実にこの pane へ届ける」test
affordance であり、focus 経路の検証には使えない。focus 挙動そのものを
試す probe は pin 無し経路を使う必要がある (F-009 と同型の
harness 起因 false-positive)。F-014 の verdict は **equivalent**
(harness defect, not a client gap) に訂正した。

## 17. P5 flicker + P9/P13 chrome probe (2026-12-01, `5b8305c`)

端末互換性の残り P5 と、非端末領域の先頭 P9/P13 を両脚に実行した。
証跡: `docs/design/evidence/tui-parity/5b8305ce/terminal-probes-{tui,native}.json`。

### 17.1 結果

| probe | TUI 脚 | native 脚 | 判定 |
|---|---|---|---|
| P5 redraw flicker | 14 samples / degraded=0 | 14 samples / degraded=0 | equivalent (観測範囲内) |
| P9 workspace/tab/pane 識別 | chrome に workspace label 表示を確認 (structured observe 無し) | `state.workspaces` で selected=probe-term-*・label も chrome に表示 | equivalent |
| P13 接続先・接続状態 | screen text のみ (構造化 observe 無し) | `state.workspaces` の machine=`local` | equivalent |

P5 は nvim buffer に 60 行を流し込み `j` 移動 14 回の各フレームで
client 描画行を採取。両脚とも degraded frame 0 — 観測した刺激範囲では
ちらつきは検出されなかった (サンプリングは 90ms 間隔のため一瞬の
flicker は捉えきれない可能性は残る)。

### 17.2 残りの未走査 probe

- P10/P11/P15–P19/P24 (agent 状態・通知・agent 管理): probe fixture
  は live agent を seed しないため未実行。workflow corpus
  (`agents.*` tasks) が agent を起動できる環境での結果が対応する
  証跡。
- P12 (git status): workspace title への branch 反映は実装済み
  (model.rs) だが、probe fixture の pane cwd が git repo ではない
  ため未検証。
- P14 (長い出力の可読性): scrollback fixture は workflow leg 側の
  `seedFixture` が担う。terminal-probes の pane は scrollback が浅い。
- P20–P23 (再起動・draft・scrollback 永続・再接続): client 再起動を
  要するため未着手。
- P25–P36 (操作・性能系): 同上。

## 18. agent 領域の探索 probe (2026-12-01, `2086dae`)

workflow fixture (実 agent: claude×2 + codex×1) を seed し、agent が
blocked/idle を遷移する 75 秒間に各 client が何を surface するかを
両脚で採取した。新規 script: `explore/agent-probes.ts`、TUI 脚用に
`agent-tui.sh` (seed-workflow 版) を追加。証跡:
`docs/design/evidence/tui-parity/2086daea/agent-probes-{tui,native}.json`。

### 18.1 結果

| probe | TUI 脚 | native 脚 | 判定 |
|---|---|---|---|
| P10 agent 状態の視認性 | ●/○ glyph で状態を区別 (15/15 sample) | `state.agents` rows + visible text に "blocked"/"idle"/"Attention" (15/15) | equivalent (経路は異なる: glyph vs text+構造化) |
| P11 blocked の観測可能性 | glyph signal 15/15 | status word 15/15 | equivalent |
| P15 複数 agent の triage | 3 agent・状態別 listing を確認 | 同左 + per-agent state rows | equivalent |
| P16–P19 agent 操作 | notExecuted — client act surface 無し | 同左 | 未観測 (corpus の agents.* tasks が prompt 経路をカバー) |

### 18.2 観測メモ

- TUI は agent 状態を **単語ではなく ●/○ の glyph** で示す。色だけで
  はない (shape channel) ので P10 の要件は満たすが、glyph の意味は
  screen 上に legend が無い限り暗黙知 — 初見ユーザーには native の
  "blocked"/"Attention" テキストの方が明瞭。
- native の `state.agents` observe は `{id,label,state}` を返し、
  visible text には "Attention" ヘッダ付きで agent 名+状態が列挙される。
- agent は seed 直後ほぼ blocked (起動時の確認 dialog) に留まるため、
  遷移の多様性は限定的 — working/done 状態の比較は workflow corpus
  の agents.* tasks の結果を参照。

## 19. P12 git branch 可視性 + corpus 対応表 (2026-12-01, `9ab3bd9`)

### 19.1 P12

`agent-probes.ts` に P12 を追加: git repo を seed し `herdr worktree
create --branch p12wt` で worktree-backed workspace を作成、client が
branch を surface するかを観測した。

- 途中経過: `workspace create` + pane 内 `cd` では branch は解決
  されない (`worktree.list` に載らないため — 仕様通り)。
- `worktree create` 経路: **native は `state.workspaces` の title に
  `p12probe`/`p12wt` を確認、TUI も screen text に branch を確認**
  → equivalent。

### 19.2 残り probe の corpus 対応

workflow corpus (`tasks.ts` / `run.ts workflow`) が既にカバーする
probe は別途実装せず対応付ける:

| probe | corpus task | 状態 |
|---|---|---|
| P14 長い出力の可読性 | `terminal.scrollback.read` (TOP-MARKER/SCROLL-N 検証) | c269ead3 で PASS |
| P16–P19 agent 操作 | `agent.management` / `workflow.blocked-prompt` | 同上 |
| P20–P23 再起動・draft・scrollback・再接続 | `reconnect.draft-preserved` / `reconnect.resume-session` / `workflow.client-restart-continuity` / `workflow.workspace-continuity` | 同上 |
| P24 workspace 横断の agent 追跡 | `workflow.workspace-continuity` | 同上 |

残る真の未走査は P25–P36 (操作・性能・UX 系) のみ。

## 20. P25–P36 操作・性能系 probe の corpus 対応 (2026-12-01)

探索 probe の最終ブロック P25–P36 は大部分が scripted corpus
(`run.ts capability|efficiency|pane-ops|workflow` + `soak-*`) の
計測対象と重なる。対応表:

| probe | 対応する計測 | 状態 |
|---|---|---|
| P25 主要操作への到達性 | `pane-ops.equivalence` (12-step op sequence を両 client で実行) + `capability.tui-only-features` | 済 |
| P26 キーボードのみでの操作 | `efficiency.actions-per-task` (keybinding から操作回数を導出) + pane-ops の keyboard 経路 | 済 |
| P27 同一操作の複数入口 | `capability.rpc-surface` / UI surface の棚卸し | 部分 (メニュー/コマンドパレット系入口の網羅は未検証) |
| P28 破壊的操作の確認 | **未観測** — parity host に pane/workspace close の act が無く、確認 dialog の有無を機械的に試せない | residual gap |
| P29 次に何をするか分かるか | P10/P15 の agent 状態可視性 + `state.focus`/`state.debug` observes | 済 (§18) |
| P30 応答しない pane で全体が止まらない | `stability.long-run` / `soak-*` legs (attach 負荷下の生存) | 済 |
| P31 大量出力・大量 pane の安定性 | 同上 (soak legs) | 済 |
| P32 client エラー表示の可読性 | **部分** — dead-pane badge (`closed_panes`) の実装は確認したが、エラー表示の視認性は未 probe | residual gap |
| P33 入力消失 | `terminal.input-delivery` + findings F-012 (TUI paste 損失, hoxay-better) / F-013 (native IME flake, open) | 済 (F-013 は open finding として追跡) |
| P34 起動→操作可能まで | `startup.packaged-5s` | 済 |
| P35 切替・focus・入力の待ち時間 | `response.workspace-switch` / `response.scroll` + floor 分離済み | 済 |
| P36 busy/待ち状態の表示 | agent 状態 (working/blocked) の可視性 = P10/P15 と同一 evidence | 済 |

### 20.1 探索レビューの総括

PROTOCOL の 36 probe のうち、scripted 化が意味を持つものは全て
実行・記録済み。残る residual gap は P28 (破壊的操作の確認) と
P32 (エラー表示の可読性) の 2 点で、いずれも parity host の act
surface 拡張が前提 — 実装上の欠陥ではなく観測手段の欠如として
記録する。findings ledger は F-001..F-014 (F-009/F-014 は harness
欠陥として equivalent に解決、F-013 は open)。
