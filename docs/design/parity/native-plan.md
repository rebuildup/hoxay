# Native parity plan — herdr TUI と同等以上の総合的実用性 (issue #640)

> **Priority override (issue #718, updated 2026-11-29):** B1 herdr
> auto-start is resolved (ADR-0039 + #730/#737 amendments) and B2's
> distribution leg landed — `hoxay.app` bundles via
> `scripts/build/native.ts` (#728) and pc-setup installs it as the
> canonical desktop flavor (ADR-0040; Electron/Web stay explicit
> fallbacks). This plan's native leg is therefore no longer a
> measurement side-project: it is the **product-path acceptance** for
> the canonical client, and its FAILs (#729, #736, #716) are
> release-blocking tickets, not benchmark noise. Work that does not
> serve #718/#720 yields.

## 1. 目的

v0.8.0 を公開した (tag `v0.8.0`, merge commit `3c4bdb5`) 時点で、実用性の評価は
Electron 版 client について確定している:

| task | herdr TUI | hoxay (Electron, v0.8.0) |
| --- | --- | --- |
| `terminal.editor.roundtrip` | PASS | PASS |
| `terminal.scrollback.read` | PASS | **FAIL** (#638) |
| `agents.visibility` | PASS | PASS |
| `agents.blocked.prompt` | **FAIL** (F-009, baseline 側) | PASS |
| `workspace.switch.continuity` | PASS | PASS |
| `client.restart.continuity` | PASS | PASS |

**hoxay 5/6、herdr TUI 5/6** — 差分は scrollback 遡り 1 件のみ。

次の目標は、この評価を **native 実装** に対して行い、TUI と同等以上に到達する
こと。Electron 版は撤去対象であり、**旧実装への重複修正・再検証は行わない**。

## 2. 評価の正本

- 比較 corpus: `quality/terminal-parity/tasks.ts` (6 tasks)
- 共有 baseline: `quality/terminal-parity/baseline.json`
  — `clients` は `Record<string, …>` なので `native` という client キーを
  追加するだけで、Electron 版と native 版を同じ基準で並べる
- 実行系: `quality/terminal-parity/run.ts` の phase (`workflow` / `pane-ops` /
  `gui` / `tui`) と、共通 corpus を実行する harness
- 証拠: `docs/design/evidence/tui-parity/<sha>/`

## 3. 測定の仕組み (native 側で既に用意されているもの)

native client を corpus で駆動する仕組みは、追加の基盤ではなく
**既存のパーツの再利用**で足りる。

| 部品 | 場所 | 何ができるか |
| --- | --- | --- |
| JSON-lines プロトコル | `crates/ui-test-host/main.rs` (`enumerate` / `act` / `observe` / `setup` / `shutdown`) | 実際の gpui window に描画し、**実際の入力 dispatch** (click / key / wheel) を通して操作し、描画された状態を観測する |
| gpui adapter | `quality/harness/ui/adapters/gpui.ts` | 上記プロトコルを speak する既存 adapter (`quality/harness/ui/lib/types.ts` の `UiAdapter` 契約) |
| live herdr fixture | `crates/ui-test-host/main.rs` の `live-herdr` (issue #329) | 実 herdr socket に接続し、live snapshot を gpui host に流す |

つまり **native 脚は「既存 adapter を live fixture で駆動する」** ことで
成立し，新的 transport は要らない。足りないのは *verb* 側だけ (§4)。

## 4. 進行状況: client 抽象 (Step 1 の一部)

`quality/terminal-parity/lib/drivers/client.ts` を追加し、corpus が **client に依存しない
操作面** (`ComparisonClient`: workspace 選択 / 可視テキスト / agent shelf の
展開) だけを語るようにした。実装は既存 2 脚:

- `createTuiClient` — goto ピッカー経由の workspace 選択 (server 側の focused
  pane で到達を証明) と画面の可視テキスト
- `createElectronClient` — テキスト一致のクリック、可視テキスト、折りたたみ
  shelf の展開

これにより **native クライアントは新しい実装 1 個を追加するだけで、同じ
corpus の task を驱动できる**。移行済みの task (`agents.visibility`,
`workspace.switch.continuity`) は両脚で同じ判定を返している (証跡
`docs/design/evidence/tui-parity/46b109a9/`)。

### 残りの task が要求する操作 (逐次この面へ載せる)

| task | 必要な操作 | 脚ごとの差 |
| --- | --- | --- |
| `terminal.editor.roundtrip` | `paneReady(paneId)` / `sendText(text)` / `pressKey(key)` | TUI は弦で送る、Electron は CDP の insertText。**入力の到达はファイル内容で判定**するので證跡は共通 |
| `terminal.scrollback.read` | `scrollUp(rows)` + 「戻ったか」の観測 | TUI は画面テキスト (SCROLL- マーカー)、Electron は報告された scroll offset。**証跡の形は脚ごとに違う**ので、観測は「戻ったか + 脚的サンプル」を返す形に統一する |
| `agents.blocked.prompt` | `focusPane(paneId)` / `pressKey("ArrowDown")` / `pressKey("Enter")` | TUI は goto ピッカー経由で agent に到達、Electron は workspace を開いて pane を click。**TUI 側の picker 到達は corpus の外側の操作**として残す |
| `client.restart.continuity` | client の再起動 | TUI は process を作り直し、Electron は renderer を reload。**driver の付け替えは ctx の責務**なので client 面ではなく runner 側 |

この 4 つの task は証跡の形が脚ごとに違い、残りの操作も「driver の付け替え」
を含むため、**native 実装の諸相 (どの面が何を報告するか) が決まってから**
まとめて載せる。corpus 側は Step 1 (client 抽象) の 2 task が移行済みで、
native driver は同じ task を同じ_surface 上で走らせられる。

## 4.1 判断: native 脚が駆動する面

corpus は「同じ開発作業の結果」を比較する。よって native 脚が駆動するのは
**製品** (`crates/herdr-ui` の `run()`) であるべきで、意味論の stand-in
(`crates/ui-test-host`) ではない。stand-in は sidebar 行に workspace の
**id** を表示するため、可視テキストの判定 (`wf-edit` の表示) を成立させ
できず、測った数字が corpus の意味とずれる。

`crates/ui-test-host` は**semantic conformance** の対象として残る (UI
契約の検証)。実用性 (workflow) の測定は製品に対して行う。

### 製品側が既に公開している観測面

native 電子の AppView は測定に必要な観測を既に公開している:

| 観測 | 既存の公開 API |
| --- | --- |
| sidebar の workspace 一覧 (id / title / agent 状態 / 選択中) | `AppView::shell_model()` → `SidebarGroup.workspaces: Vec<WorkspaceRow>` |
| 選択中の workspace とタブ | `ShellModel.content: Option<ContentModel>` (`tabs`, `canvas`) |
| 端末の可視テキスト | `AppView::terminal_frames(machine, pane_id)` |
| 現在の overlay / 外観 | `palette_open` / `goto_open` / `settings_open` / `focused_overlay` / `appearance` |

つまり **観測面の追加は不要**で、必要なのは「プロトコルをspokenする
transport」と「workspace 選択の入口 1 つ」だけ。

### native プロトコルの契約 (harness 側に固定済み)

`quality/terminal-parity/lib/drivers/native.ts` が **harness 側** の実装で、要求する verb
は次のとおり (UI conformance harness と同じ JSON-lines 枠組み:

    request  {"id":N,"cmd":"act"|"observe"|"setup"|"shutdown","action":…,"target":…,"params":{…},"assert":…}
    reply    {"id":N,"ok":true,"value":…} | {"id":N,"ok":false,"error":"…"}

| verb | 意味 |
| --- | --- |
| observe `state.workspaces` | `[{machine, workspace_id, title, selected}]` |
| observe `state.visible_text` | ユーザーが見えているテキスト |
| observe `state.agents` | `[{id, label, state}]` |
| act `select` `workspace.item` `{id}` | workspace を選ぶ |
| act `select` `terminal.pane` `{id}` | pane に focus する |
| act `expand` `agent.shelf` `{name}` | agent shelf を開く (未実装なら ok:false) |
| act `input.text` `{text}` / `input.key` `{key}` | focus した面へ入力する |

未実装の verb は `ok:false` を返し、client は「その affordance が無い」
として扱う (TUI にも折りたたみ shelf はないのと同様)。だから
「製品に無い操作」は run を落とさない。

harness 側は mock host (`quality/terminal-parity/lib/fixtures_native-host.ts`) と
の契約テスト (`native.test.ts`) で検証済み。

### 実装手順 (native 脚)

1. **製品ホストの観測 transport** — `crates/herdr-ui` に上の verb を
   実装する (JSON-lines の枠組みは既存 conformance harness と同じ)。
   gpui は単一スレッドなので、stdin は thread で読み、channel で main
   thread の task に渡し、返答を stdout へ書く —
   `crates/ui-test-host` の bridge と同じパターン
2. **製品側の選択入口** — `AppView::select_workspace` は private なので、
   surface から呼べる 1 語だけの公開へ広げる (他のロジックには触らない)
3. **native driver** — **実装済み**: `quality/terminal-parity/lib/drivers/native.ts` の
   `createNativeClient` が上の surface を speak する (契約テスト済み)。
   残るのは runner に native side を足すだけ
4. **native 脚の実行** — runner に native side を足す (製品ホストを
   spawn し、`createNativeClient` を ctx に載せる)。候補 SHA で corpus を
   走らせ、共有 baseline に `native` キーを記録する

### 追加で必要になったもの: 端末の描画テキスト

native クライアントは **いま「端末が何を映しているか」を報告できない**。
`AppView::terminal_frames()` が返すのは診断用 frame ledger で、描画された
行のテキストではない。`crates/terminal-surface` にも rendered rows を
文字列にする accessor が無い (`paste` / `scroll_to` /
`get_selection_text` のみ)。

corpus の client 側判定は「ユーザーがそのテキストを見えているか」を使う
(編集ワークスペースが見える / SCROLL- マーカーが見える)。よって native 側
には:

- `crates/terminal-view` (または terminal-surface) に **描画中の行を文字列に
  する accessor** を 1 個足す (Electron 側が DOM から読んでいるものと同型)

が必要。これは native クライアント自体にも有用 (accessibility / コピー) で、
測定のためだけの一時ハックにはしない。

### なぜこの順か

- 観測面は既に揃っている → 追加ではなく *transport* だけが要る
- 選択入口の公開は 1 語の変更で、native 実装の所有範囲と重ならない
- corpus 側は Step 1 (client 抽象) が既に済んでいるので、native driver を
  足すだけで同じ task が走る

## 5. task ごとの現状と不足

| task | native 側の現状 (コード) | 測定に足りないもの |
| --- | --- | --- |
| `terminal.editor.roundtrip` | pane の入力経路 (key / IME / paste / wheel) は実装済み (`crates/herdr-ui/src/views/pane_terminal.rs`)、描画は `terminal-view` | 実 pane へ **キーを送る verb** (`act("type", "terminal.pane", …)`) と、編集結果 (ファイルの中身) の読み出し。Electron 脚は DOM ではなくファイル内容で判定している |
| `terminal.scrollback.read` | writable pane の wheel は `terminal_scroll` を送り、observe モードは server-authoritative な `offset_from_bottom` を読む (同ファイル) | スクロール後の **可視テキスト** を読む verb (`observe("terminal.text", …)`)。Electron 脚は canvas の描画テキストを読む |
| `agents.visibility` | agent 面の処理は存在 (`crates/herdr-ui/src/views/app_view.rs` の agent pane / `agent.explain` / `agent.read`、`crates/herdr-ui/src/core/model.rs` の attention) | sidebar の agent 一覧を観測する verb (`observe("state.agents", …)`) |
| `agents.blocked.prompt` | agent への入力経路は pane 経由 | blocked agent へ回答を送る verb と、回答が届いたことの観測 |
| `workspace.switch.continuity` | workspace 選択は `act("select", "workspace.item")` で可能 (既存) | server 側 postcondition (focus / pane 生存) の観測。live fixture があれば snapshot 側で判定できる |
| `client.restart.continuity` | client プロセスの再起動は harness 側の操作 | native client を再起動した後の観測 (harness が process を持ち回す) |

不足している verb は **全部 ui-test-host 側** に閉じる観測・操作の追加であり、
Electron 実装には一切触らない。

## 6. 残存項目の native 側承接

| item | Electron 側 | native 側 |
| --- | --- | --- |
| #638 scrollback 遡り | **追加修正しない** (既知の制約として記録のみ) | 同じ基準 (`terminal.scrollback.read`) で PASS にすること。wheel → `terminal_scroll` は既に実装済み |
| #684 pane-ops 正規操作列 | **追加修正しない** | `quality/terminal-parity/lib/drivers/paneops.ts` の `OP_STEPS` を native で再現し、各 step の server 側 postcondition を満たすことを確証する |
| #609 高負荷 5 秒起動契約 | 製品側コストは消化済み (残差は Electron spawn floor) | native shell が契約を下回ること (`docs/migration/gpui-policy.md` §8) |
| #649 soak 中の切替遅延 | 長時間観測を継続 | native でも同じ soak で再検証 |
| F-009 blocked agent (TUI 脚) | 該当なし (baseline 側) | 該当なし。ハーネス側の切り分けが要る |

## 7. 手順

1. **verb 追加** — `crates/ui-test-host` に、terminal への入力、terminal 可視
   テキストの観測、agent 一覧の観測、agent への回答送信を追加する
   (既存のプロトコル拡張。Electron 側・corpus・baseline には手を触らない)
2. **native 脚の driver** — `quality/terminal-parity/lib/drivers/workflow.ts` の `Side` に
   `native` を足し、gpui adapter (live fixture) を駆動する driver を実装する
3. **native での測定** — 候補 SHA で 6 task を実行し、共有 baseline に
   `native` キーを記録する。差分は **native 実装側** の作業として issue 化する
4. **残存項目の native 解決** — #638 / #684 を native 側で閉じていく

## 8. 現状 (issue #705 実施後)

- native の **UI conformance** (意味論契約) は release baseline で 4/4 PASS
  (`quality/harness/ui/evidence/gpui/`, `bun quality/harness/ui/run.ts --adapter gpui`)
- native の **実用性 corpus** (6 tasks) に **native 脚を追加済み**
  (issue #705): `crates/herdr-parity-host` が `AppView::live` を
  `TestAppContext` で mount し、`quality/terminal-parity/native.sh` +
  `run.ts workflow --side native` で実測。baseline.json の `native`
  キーに記録済み。初回実測は 4/6 PASS — `agents.visibility` は
  GPUI shell が agent 名を描画しない製品 gap、`agents.blocked.prompt`
  は fixture の環境制約 (回答待ち agent 不在) で、いずれも正直な
  FAIL として残る (docs/design/parity/tui.md §9.6)。
- この脚の整備で **製品側の実 bug を 1 件修正**: `AppView` が
  `machine_select` を起動時に宣言せず local session が summary
  detail に留まり端末が mount されなかった (TS `useMachineSelection`
  相当の欠落)。
- 移行の gate は `bun scripts/readiness/check-migration.ts` (現状
  `READY-PENDING-RC`)、UI conformance は両 adapter それぞれの PASS evidence を
  要求する (`scripts/ui/check-scenarios.ts`)
