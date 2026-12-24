# ユーザー定義キーバインド基盤 (#1279) 設計

herdr/Ghostty の keybind カスタマイズ面に相当する、ユーザー定義 binding の
最小基盤の設計。issue #1279 の受入条件に従い、**既定 chord parity
(#1255/#1272/#1274/#1275/#1278) を前提とした上でのカスタマイズ機構**を
対象とし、Ghostty `keybind` DSL との構文互換・設定 UI・CLI 列挙は本設計の
範囲外とする(別 ticket 判断)。

## 1. 前提となる正本

- `shared/keybinds.json` — 全レグ共通の effective keybind registry
  (#1287 で導入、#1278 で app tab/pane chord を追加。merge 待ち)。
  dispatch 述語・help overlay・palette hint の唯一の正本。
- `crates/keybinds` — Rust レグ(herdr-ui / ui-cpui / terminal-view)が使う
  registry resolver。`match_keybind` / `action_matches` / `help_rows` /
  `action_hint` を提供。
- `web/src/lib/keybinds.ts` — Electron レグの同等 resolver。
- profile config dir — 全レグが同一の解決規則を持つ:
  `HERDR_T3_CONFIG_DIR` → macOS `~/Library/Application Support/herdr-t3` /
  Windows `%APPDATA%` → `%LOCALAPPDATA%` → `~/AppData/Roaming` 相当 /
  その他 `$XDG_CONFIG_HOME` → `~/.config`、いずれも `herdr-t3` 配下。
  Rust レグは `keybinds::config_dir` 単一実装に集約し(persist /
  ui-cpui startup / local_storage は委譲)、Electron は
  `web/desktop/configDir.ts` が同じ規則をミラーする。userData(`hoxay`)
  はこの解決には使わない。

## 2. 確定した fact

- registry の binding は `status` / `triggers[]` / `hint` を持ち、
  `context`(global/canvas/pane/settings)と `legs`(electron/herdr-ui/
  ui-cpui)でゲートされる。`status` は現在 `"active"` のみ使用 —
  user override の差し込み口としてそのまま使える。
- help overlay と palette hint は registry から**導出**されるため、
  effective set が変われば表示も自動追従する。override を別正本に
  すると #1287 が解消した「広告と dispatch の乖離」が再発する —
  override は registry の**入力**でなければならない。
- Electron は renderer がファイルを直接読めないが、`web/desktop/main.ts`
  が fs + `ipcMain.handle` を持ち、既に `herdr-t3:ghostty` で
  「main が config を読み renderer へ解決済み値を渡す」前例がある。
- Rust 両レグは config dir を native に読める
  (ui-cpui `infra/local_storage.rs` が persisted doc の前例)。

## 3. 設計

### 3.1 ファイルと schema

`<config_dir>/keybinds.json` を user override 文書とする。registry
schema の部分集合を再利用し、新しい DSL は導入しない:

```jsonc
{
  "version": 1,
  "bindings": [
    // 既定 trigger の解除
    { "action": "tab.close", "op": "unbind",
      "trigger": { "key": "w", "mods": { "meta": true, "alt": true } } },
    // action への trigger 追加 (remap)
    { "action": "app.palette", "op": "bind",
      "trigger": { "key": "p", "mods": { "ctrlOrMeta": true } },
      "hint": { "mac": "⌘P", "other": "Ctrl+P" } }
  ]
}
```

- `trigger` の `key` / `mods` / `os` 意味論は registry と同一
  (`mod` 解決・`ctrlOrMeta`・os gate をそのまま使う)。
- `hint` は compat metadata — **表示 chord は常に実効 trigger・
  引数・OS・leg・到達可能性から導出**する(#1360 review — 格納 hint が
  実際に発火しない chord を広告する経路を断つ)。明示 `hint` は parse
  互換のため保持されるが display には使われない。
- `send` は `terminal.send_text` の bind に**必須**(`{text: "..."}` —
  pane の PTY input へ 1 回だけ配送される literal UTF-8)。他 action
  への `send` 指定と `send` 無しの `send_text` bind はその行を skip
  して warning を残す。
- `keyArgs` を持つ action(`pane.focus_direction` /
  `terminal.adjust_selection`)への `bind` は、trigger の key が宣言済み
  引数名を指す場合に限り許可する(#1360 review — handler の引数は
  action の型付き契約で固定され、創作はしない)。keyless trigger +
  `keyArgs` を持つ user binding を生成する。未知の引数名・複数引数に
  またがる key はその行を skip して warning を残す。
- action id は registry の `id`(`tab.close` 等)。未知 id・不正 trigger・
  不正 mods は**その行だけ skip** して warning を残す(Ghostty の
  per-binding寛容さに倣う)。ファイル自体の parse 失敗時は既定
  registry のみで起動し、help/palette に warning を 1 行出す
  (fail-open — keybind 設定ミスでアプリが起動不能になるのを防ぐ)。

### 3.2 merge 意味論

`effective = defaults ⊕ user patch` を各 resolver の入口で計算する:

1. `unbind`: `action` の bindings のうち `trigger` が一致するものを除去。
   trigger 一致は key+mods+os の正規化比較(registry resolver と同じ
   正規化を使う)。`keyArgs` binding では、trigger の key が keyArgs
   の引数名を指し os+mods shell が keyless trigger と一致する場合、
   **その trigger の keyArgs からだけ**その引数を除去する
   (directional unbind — 例: `pane.focus_direction` の `ArrowLeft`
   だけを macos 側で解除)。`keyArgs` は trigger 単位で保持されるため、
   os gate された sibling trigger の引数は他 platform で生き残る
   (#1360 review — 旧 binding 単位の共有 map は macos 向け unbind が
   全 platform の chord を殺す欠陥があった)。
2. `bind`: `action` の bindings 先頭に trigger を追加。奪取範囲は
   **対象 action と dispatch context が同じで、かつ victim の全 leg が
   対象の leg に含まれる action に限定**される(#1360/#1279 review —
   app/global の chord が settings context や leg 非交差の action の
   trigger を剥がしてはならず、leg が部分的にしか重ならない victim
   (例: herdr-ui 専用 action が全 leg action の chord を bind)の
   trigger を対象の届かない leg で消してもいけない)。範囲内では同一
   trigger(identity = key+os+6 mod flags)と、keyless trigger の
   `(os+mods shell, keyArgs key)` ペアを全て除去してから prepend する
   ため、user bind は既定・先行 op に常に勝つ(Ghostty の「明示 bind
   が既定を上書き」に相当)。leg 部分重複の victim は trigger を保持し、
   共有 leg 上の優先順位は §3.2-3 の resolver が決着する。keyArgs
   action への bind は §3.1 の型付き契約に従う。
3. dispatch 優先順位 (#1360): 構造的 steal が拾えない**意味的重複**
   (例: user の修飾非固定 trigger と既定の修飾固定 trigger)は、
   resolver が `origin: "user"` binding を全ての既定より優先し、
   user binding 間では patch op の `seq`(後勝ち)で決着する。
   既定同士は従来通り registry 順の first-match。
4. `legs` / `context` は変更不可 — user は trigger のみを動かせ、
   action の意味・対象解決・context ゲート・脚の適格性は既定のまま。
   これが「キーボード操作とマウス操作の対象・結果・安全性契約を一致
   させる」制約の実装上の根拠: override は配送経路だけを変え、
   `planAppChord`/RPC dispatch/confirm flow には一切触れない。

### 3.3 配送経路(レグ別)

- **herdr-ui / ui-cpui / terminal-view**: `crates/keybinds` に
  `load_effective(config_dir)` を追加。内蔵 registry +
  `<config_dir>/keybinds.json` を merge した effective set を返し、
  既存 `match_keybind`/`help_rows` は effective set を受け取る形に
  拡張(デフォルト引数で既定 set を維持し、fixture/test の互換を保つ)。
- **Electron**: `web/desktop/main.ts` が起動時に同ファイルを読み、
  `herdr-t3:keybinds` IPC で生 JSON を renderer へ渡す
  (`herdr-t3:ghostty` と同型)。`web/src/lib/keybinds.ts` が同じ merge
  関数(TS 側に小さな純粋実装を置き、Rust の merge と differential
  test で一致を固定)を適用する。
- help overlay / palette hint / `legs` 広告は全て effective set 由来
  なので追加配線は不要。
- **terminal surface** (#1360): `shared/keybinds.json` に
  `context: "terminal"` の action 群
  (`terminal.scroll_page_up/down`、`scroll_to_top/bottom`、
  `scroll_to_selection`、`select_all`、`adjust_selection`、
  `terminal.send_text`)を追加し、旧 `surfaceChord`/`surface_chord`
  ハードコード表を廃止。各 surface core は `SurfaceParams` に
  leg + effective registry を受け取り、`context: "terminal"` で
  match する — Electron は `matchKeybindStroke`、Rust legs は
  `keybinds::match_keybind_os`。`send_text` binding は payload を
  encoder と同じ emit 経路で 1 回だけ pane へ送る(read_only でも
  emit 側でゲート)。選択・スクロールの既存 gating(scroll op は
  read_only、selection-gated op は `performable` fall-through)は
  不変。help overlay には terminal group の行が leg 広告付きで出る。

### 3.4 reload

v1 は**起動時 load のみ**。変更反映はアプリ再起動。fs watch /
設定画面からの即時 reload は follow-up(設定 UI ticket と一体で扱う)。

### 3.5 対象外(明示)

- terminal surface chord の**既定表**は #1360 で registry 化済み
  (§3.3)。残る非対象: send_text の複数 payload・modifier-only/
  chord(2-key sequence)trigger・per-surface override。
- Settings UI エディタ、Ghostty `keybind = ...` DSL parser、
  `+list-keybinds` 相当の CLI、per-leg/per-workspace override。

## 4. 受入条件(基盤 ticket)

- `<config_dir>/keybinds.json` が存在すれば 3 レグ全てで remap/unbind
  が dispatch に反映される(app context と terminal surface の両方)。
- help overlay と palette hint が effective binding を表示する
  (override した chord が help に出て、外した chord が出ない)。
  表示 chord は実効 trigger・引数・OS・leg・到達可能性から導出され、
  実際に発火する chord と一致する(格納 hint は compat metadata)。
- user binding は既定より優先され、user 同士は後の op が勝つ
  (意味的重複を含む)。
- `terminal.send_text` が bind + `send.text` で pane へ 1 回配送され、
  `keyArgs` action の bind 拒否・方向別 unbind が機能する。
- 不正行は skip + warning、parse 失敗は既定動作 + warning。
- `legs`/`context` 制約が override 後も維持される(例: ui-cpui に無い
  action の trigger を bind しても electron でしか発火しない)。
- merge 関数の TS/Rust differential test
  (`shared/keybinds-overrides.fixture.json`)。
- 実イベント契約: surface core が registry match → chord/send_text
  dispatch → encoder fall-through を electron/Rust 両実装で固定
  (surfaceCore.test.ts / terminal-surface tests.rs)。

## 5. 残る判断(非 blocking)

- override ファイル名/形式を `keybinds.json` patch とした点は
  reversible な局所選択。ユーザーが Ghostty 式 `keybind =` 行を
  直接置きたい要望が出た場合は DSL adapter を後付けできる
  (patch schema は trigger 正規化済みなので変換層で済む)。
