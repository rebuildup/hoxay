# ターミナル入出力契約 (v0.5.0 正本)

hoxay のターミナル surface (`web/src/lib/ghostty/canvas/surface.ts` +
`web/src/lib/ghostty/session.ts` + `web/shared/ghostty/engine.ts`) が pane の pty と
ユーザー入力の間で守るべき契約。Issue #150 の実装と #155 の契約テストは
この文書に従う。upstream の参照実装: Ghostty (libghostty-vt が内包)、
xterm.js の mouse/IME 扱い、herdr client-shell (`src/client/shell/input.rs`,
`mouse.rs`, `composition.rs`) @ `e8d7d97` (docs/upstream.md)。

原則: **GUI 側の都合で端末入力を握り潰さない。** pane の pty が要求した
モード・フォーマットに対して、端末として正しいバイト列を届ける。アプリ側の
操作 (mouse capture、kitty keyboard、focus event) と GUI 側の操作
(選択・検索・scrollback・リンク) の境界を各節で明示する。

## 1. 経路

```
DOM event ──> GhosttySurface ──encode*──> onInput(bytes)
                                              │ terminalInput RPC
                                              v
                                    herdr attach socket ──> pane pty
```

- ユーザー入力 (key/mouse/paste/IME commit) と、プログラムの問い合わせへの
  engine の応答 (DA/DSR/OSC など) は同じバイト列として pty へ流れる。
  「入力」と「応答」を分けない。
- attach 切断中にキューイングして後で自動送信することはしない
  (AGENTS.md §3 の draft invariant はアプリ側メッセージ入力の話だが、
  terminal の生バイトも同じく「ユーザーが今送ったもの」だけを送る)。

## 2. キーボード

- `keydown`/`keyup` は `engineKeyFor` で `EngineKey` へ写像し、
  `session.encodeKey` が pane の要求する keyboard mode (legacy / kitty
  flags) で符号化する。`hasKey` が false のキーは送らない。
- repeat は `action: "repeat"`、押下/解放は `press`/`release`。
  kitty keyboard の release report を要求するアプリには release も送る。
- プラットフォーム予約 chord は pane に送らない: macOS の `Cmd+*`
  (コピー/ペースト/終了等)。Windows の `Ctrl+Alt` (AltGr) は engine の
  keyboard model に従う — AltGr が文字を生む場合は text commit 経路。
- **プレーンな文字キー (修飾なし・`key.length === 1`) は keydown では
  送らない。** その text は `beforeinput insertText` → `session.inputText`
  が UTF-8 バイトとして送る。keydown で送ると IME composition の最初の
  ローマ字キーが `compositionstart` より先に発火するため pane へ漏洩する
  (issue: 変換中ローマ字混入)。Kitty keyboard flag 8 (report all keys)
  を要求した pane のみ例外的に encoder 経路を維持する。
- `event.isComposing`、`keyCode === 229`、`key === "Process"`、
  `key === "Dead"`、または surface の composition 中のキーは encoder に
  到達しない (`bypassesKeyEncoder`、inputPolicy.ts)。229/Process は
  `isComposing` が信頼できない platform 向けの marker。
- 上記以外の IME を介さない文字入力 (Unicode direct input、dead key
  解決後の `beforeinput insertText`) も `session.inputText` で送る。
  bracketed paste にはしない。

## 3. IME composition 契約

対象: 日本語 IME の変換開始・候補選択・確定・取消・連続入力。特定エージェント
向けの例外は設けない (herdr の `cjk_ime_agents` のような per-agent filter は
GUI では不要 — 契約は端末として一律)。

### 3.1 イベントの扱い

- `compositionstart` → surface は composing 状態へ。以後の `keydown` は
  変換中キー (Enter 確定、矢印で候補移動、Esc 取消) として pane に送らない。
  composition を開始した最初のキーストロークは `compositionstart` より
  前に `keydown` が発火するため、§2 の通りプレーン文字キーは keydown を
  通らず `beforeinput` 経由でのみ pane に届く — これにより変換中
  ローマ字の漏洩を構造的に防ぐ。
- `compositionupdate` → 変換中文字列を composition 表示へ反映する
  (pane へは送らない)。
- `compositionend` → `data` を **ちょうど 1 回** `inputText` で pty へ送る。
  `data` が空 (取消) なら何も送らない。
- 確定と同時に `beforeinput insertText` が来る platform があるため、
  commit text の二重送信を防ぐ dedupe を実装する (同一 task 内の
  compositionend と insertText の重複を 1 回に畳む)。
- 連続入力: compositionend 直後の新しい compositionstart は独立した
  composition として扱い、前の commit を再送しない。

### 3.2 表示契約

- **変換中文字列は端末上に見えること。** 現行の全面 `opacity:0` textarea は
  composition text を不可視にする。cursor セル位置に composition 表示層
  (xterm.js の composition view 相当) を重ね、`compositionupdate` で更新、
  `compositionend`/cancel で消す。pane の描画内容は変更しない。
- **IME 候補ウィンドウのアンカー**: OS の候補ウィンドウは focused editable
  要素の caret 位置に出る。composition 中は textarea (または専用 anchor
  要素) を engine の cursor cell の screen 座標へ移動/サイズ調整し、
  候補ウィンドウが端末カーソル直下に出るようにする。composition 終了後は
  全面配置へ戻す。
- **カーソル非表示 (?25l) 時**: engine の cursorState が位置を返す限り
  そこへアンカーする。位置が取れない場合は viewport 左下 cell を fallback
  とする。herdr の `reveal_hidden_cursor_for_cjk_ime` 相当の「カーソルを
  強制表示」は GUI では行わない — pane の表示状態を GUI が改変しない。

### 3.3 検証

- 契約テストで composition lifecycle を DOM event レベルで再現し、
  pty へ出るバイト列が「commit 1 回・取消 0 回・変換中キー 0 件」を
  満たすことを確認する (#155)。
- 実機 (macOS/Windows) で日本語 IME の一連操作を RC 検証する。

## 4. Focus reporting (DECSET 1004)

- pane が mode 1004 を有効化した場合、surface の focus 遷移で
  `CSI I` (focus in) / `CSI O` (focus out) を pty へ送る。
- 送信は `modes().focusReports` が true の時のみ。mode off の pane に
  focus bytes を送らない。
- GUI chrome (sidebar/palette/menu) へのフォーカス移動も pane から見れば
  focus out として正しく報告する — surface input が blur した時点で送る。

## 5. マウス契約

### 5.1 モードとイベント対応

pane が要求した mouse mode (`session.modes().mouse`) と format
(`mouseFormat`) に従い `encodeMouse` が符号化する。surface の責務は
「正しい `EngineMouse` を正しいタイミングで渡す」こと。

| ユーザー操作 | none | x10 | normal(1000) | button(1002) | any(1003) |
| --- | --- | --- | --- | --- | --- |
| 左/中/右 click | local select/copy | press+release | press+release | press+release | press+release |
| button drag | local selection | motion(button) | motion(button) | motion(button) | motion(button) |
| hover (button なし) | なし | なし | なし | なし | **motion (buttonless)** |
| wheel | local scrollback | wheel button press+release | 同左 | 同左 | 同左 |

- `any` mode の buttonless motion は pointermove ごとに送る
  (rAF throttle 可、最終位置は必ず送る)。
- 座標は viewport cell (0-based)。scrollback 表示中の wheel は
  「mouse mode ON → アプリへ wheel report、OFF → local scrollback」。
- `sgrPixels` format では pixel 座標を cellW/cellH から計算して渡す
  (engine 側で処理。surface は cell 座標を渡すだけ)。

### 5.2 選択 vs mouse report の境界

- mouse mode ON の pane では pointer drag は原則アプリへ送る
  (xterm.js と同じ)。
- **Shift+drag は常にローカル選択** (mouse mode に関係なく)。
- mouse mode ON での選択手段は Shift+drag に統一し、UI 上の案内
  (tooltip/status) で発見可能にする。アプリ固有の例外処理はしない。
- ダブル/トリプルクリックの word/line 拡大選択は local selection
  モードでのみ有効 (現行維持)。
- テキスト選択のコピーは `copy` event 経路 (Cmd/Ctrl+C) で DOM selection
  ではなく engine の `textOf(selection)` を使う (現行維持)。
- Copy on select (issue #440): Settings > Terminal の
  `copyOnSelect` (既定 OFF) が ON のとき、ユーザーがローカル選択を
  **確定**した時点 (ドラッグの pointer-up、ダブル/トリプルクリックの
  word/line 拡大。逆方向ドラッグ・端オートスクロール含む) で、確定した
  選択本文を OS clipboard へ一度だけ書き込む。core は確定ごとに
  `selection_commit{text}` effect を `selection_change` の直後へ 1 回
  だけ発行し、ドラッグ途中・tick・wheel/scroll・出力・検索結果選択・
  `pointerCancel`・空選択・`clearSelection` では発行しない
  (`selection_change` は clear/invalidate でも飛ぶ通知であり、確定
  信号とは区別する)。clipboard 書き込みは host 層
  (`PaneTerminal` → `web/src/lib/clipboard/selection.ts`) が設定を commit ごとに
  読んで行い、書き込みは commit 順に直列化する — 遅い write が新しい
  コピーを上書きしない。失敗は握り潰し、本文をログ・外部送信しない。
  明示 copy・OSC 52 (`onClipboardWrite`)・#429 の構造化コピー経路とは
  独立に共存する。
- 選択オーバーレイの一時応答 (issue #441): 選択の **形状** (wash の
  範囲) は常に pointer に即時追従し、遅延も補間もしない。その上で
  短い視覚フィードバックだけを重ねる — ドラッグで範囲が最初に
  非空になった瞬間の `enter` フェードイン (逆方向ドラッグで一度
  空になり再び伸びたときも再発火)、pointer-up 確定時の `commit`
  パルス、明示 copy / copy-on-select の書き込み成功時の `copy`
  アクセント帯、選択が消えるときの `clear` フェードアウト。core は
  `render_selection_fx{kind,range?}` effect で発火タイミングだけを
  決め、進行度 `progress` は host の rAF が供給する。`clear` は
  消えた直後の範囲を履歴座標で運び、表示中のコンテンツに追従して
  フェードする。座標の信頼性を失う invalidate (reflow/prune) では
  `cancel` で再生中の応答を止める。reduced-motion / forced-colors
  では応答自体を出さず即時切替に縮退し、非表示・画面外・dispose
  では中断してベースフレームへ戻る。paint 側は選択 wash の alpha
  と専用アクセントのみを変え、text surface は再描画しない
  (overlay canvas のみ)。契約は `terminal-surface.md` /
  `terminal-render.md`、differential scenario は
  `terminal.surface-selection-fx` / `terminal.scene-selection-fx`。
- ドラッグ選択のアンカーは pointer-down 時点のセルに固定し、移動端点と
  独立して保持する。表示・コピー時のみ `ordered()` で正規化する
  (issue #427 — 正規化済み start を次のアンカーに再利用すると逆方向
  ドラッグで開始点が失われる)。viewportTop の追従 (selection carry)
  が走るときは進行中ドラッグのアンカーも同じ delta で移し、出力追記で
  アンカーが取り残されないようにする。TS `surfaceCore` と Rust
  `terminal-surface` および differential scenario
  `terminal.surface-select-reverse` がこの契約を共有する。

### 5.3 GUI が握り潰してはいけないもの

- `pointerdown` の `preventDefault` は focus 維持のために必要だが、
  mouse report 自体は pointer event から独立して送る (現行構造を維持)。
- contextmenu の preventDefault は pane の right-click report を
  妨げない (press/release は pointer event で送出済み)。

### 5.4 attach 経路の実トランスポート (v0.5.0)

§5.1–5.3 が前提とする `session.modes()` は、TerminalAnsi attach
ストリームには pane の mode 状態が含まれないため常に `none` のまま
(herdrdev/herdr#6177)。そのため attach クライアントでは:

- pointer press/drag/release/hover-motion は `terminal_mouse` frame →
  herdr `AttachMouse` として構造化送信する。サーバ側
  (`apply_client_terminal_input_events` → `encode_mouse_*`) が pane の
  mode を見て SGR report を生成するため、mode OFF では無害な no-op、
  mode ON では正しい report が届く。wheel は `terminal_scroll` →
  `AttachScroll` で、サーバが wheel report / scrollback /
  alternate-scroll を裁定する。
- **pane の mouse capture 状態は `ServerMessage::MouseCapture`
  (variant 8) で届く** (herdr 0.9.0+、protocol 22。attach 時と
  変化時に push)。`enabled` は attach 先 pane の
  `mouse_reporting_enabled()` で、selection-vs-report の判定に使う
  (`GhosttySurface.setMouseCapture`)。`sgr_pixels` は pixel mouse
  非対応のため未使用 (cell 座標のみ送る)。
- ローカル選択と report の境界 (§5.2) は capture 状態で決まる:
  `enabled=true` なら report のみ (ローカル選択なし)、
  `enabled=false` ならローカル選択のみ (structured mouse は送らない)、
  未受信 (古い herdr / 非 attach ホスト) なら従来どおり全イベントを
  転送しつつ選択も並行させる — サーバが不要な report を落とすため
  どの herdr 版でも正しく、mode OFF の pane に無駄な frame を
  送らない分だけ効率的。Shift+drag は capture 状態に関係なく常に
  ローカル選択 (xterm 準拠)。
- focus report (CSI I/O) は2系統の upstream 依存で未達 (issue #169、
  実測済み):
  - socket API の `pane.focus` / `tab.focus` は pane focus event を
    発火しない upstream bug (herdrdev/herdr#4902)。GUI の pane クリックは
    この経路のため、pane 間移動でも CSI I/O が届かない。
    `pane.focus_direction` (キーボードナビ) のみ現状配送される。
  - outer window focus (ブラウザ/OS の focus 喪得) を attach client が
    server へ通知する client message が存在しない。`AttachFocus` 提案を
    Ideas discussion (herdrdev/herdr#6178) へ投稿済み。
  - client 側の送信経路 (`reportFocus` → `focusReport` → emit) は実装済み。
    `pane.focus` が upstream で修正されれば追加実装不要。`AttachFocus`
    採用時のみ attach link への薄い配線が必要。

### 5.5 ホスト側スクロールと選択投影 (issues #433/#436)

attach 経路では wheel/trackpad scroll が `terminal_scroll` → herdr
`AttachScroll` として **server 側** で処理されるため、クライアント
engine の `scrollJump`/`scrollOffset` は更新されない。attach ストリームは
viewport snapshot (`scrollback=0`) だけを届けるため、engine の kept row
には表示中の行しか存在しない。そこで選択・検索 highlight・pointer cell
は **論理 kept-row 座標** (logical row 空間、サイズ
`max_offset_from_bottom + viewport_rows`) に保存し、表示中の論理
top は `max - offset` とする (issue #1636):

- herdr は `PaneInfo.scroll`
  (`{offset_from_bottom, max_offset_from_bottom, viewport_rows}`) と
  `pane.scroll_changed` subscription event で権威ある scroll 状態を
  push する。bridge は attach 中の全 pane に対してこの購読を張り、
  `pane.scroll` RPC で絶対 offset を設定できる。mount 時の snapshot
  (`pane_scroll` / `session.snapshot`) でも `hostScrollChanged` を
  早期に arm し、初回 scroll event までの間に selection 座標が
  engine 座標のまま残らないようにする。
- `SurfaceCore` は scroll metric を 2 系統に分ける (issue #1636
  re-audit): `hostScroll` は報告値を **eager に採用**し、
  scrollbar・scroll request・invalidate 判定だけに使う。
  `frameScroll` は **content 検証済み** の metric set で、表示投影・
  pointer 解決・mouse report・選択・copy など engine content に
  依存する全 consumer がこれを読む。`pane.scroll_changed` は
  `pane.get` poll (events 接続) で attach `Terminal` frame 列とは
  transport ordering を持たず、frame にも scroll identity は無い
  (上流契約、一次コード確認済み) ため、報告値を即座に
  content-bound consumer へ流用すると、report↔frame のどちらが
  先に着いても一方の paint で新 content × 旧 metrics の不整合が
  見える。代わりに `write()` ごとに蓄積した行 probe
  (`scrollProbes`: 論理行 → 表示時 text + scrollback フラグ) で
  candidate metrics を engine content と照合し、
  `ScrollCheck{Match,Mismatch,Unknown}` で bind / pending /
  suppress を決める。
- scroll report の処理 (`hostScrollChanged`): logical top
  (`max - offset`) が **描画中の `frameScroll`** と同じなら座標は
  不変。直前の報告とだけ同じなら未確定のまま最新の候補に更新し、
  重複通知では待機期限を延ばさない。top が変わる報告は `checkScrollContent(next)`
  で即検証し、`Match` (frame-first ordering: post-scroll frame が
  既に着地) なら即 bind + suppression 解除。`Mismatch`/`Unknown`
  (report-first ordering) なら `pendingScroll` に保持し、
  確認済み binding (`frameScroll`) が content 上で依然正しい
  (`Match`) 間は overlay を維持、それ以外は
  `scrollSuppressed` で selection/highlight 投影・`selection_text`
  ・`select_all`・pointer cell 解決・mouse report・hover を止める
  (論理 range 自体は保持)。`write()` は pending candidate を
  到着 frame と照合して `Match` で bind、`Mismatch`/`Unknown`
  が `SCROLL_QUIET_WRITES` (=2) frame 続けば bounded fallback と
  して最新報告値を adopt する — ただし write 回数は待ち時間を
  区切るだけで identity を証明しないため、**adopt した window は
  content が検証するまで suppression を維持**する。frame が
  来ないまま `SCROLL_PENDING_MAX_TICKS` (=90) tick 経過した場合も
  同じ fallback + suppression。`scrollSuppressed` 中は
  `write()` が毎回 `frameScroll` を再検証し、content が確認済み
  window に戻れば即座に overlay を復帰する。report が来ない drift が
  `SCROLL_SUPPRESS_MAX_TICKS` (=60) tick 続いた場合の re-anchor は
  **selection が残っていない時だけ**発火する: tick 数は行同一性の
  証拠にならないため、selection が残る間は suppression を維持し、
  遅れて届く report が来れば検証済み bind で元の selection を
  verbatim に復帰できるようにする。残った selection の行同一性は
  strike 経路 (下記) が evidence で解決し、selection が無くなった
  時点で初めて probe を現在の content で再捕捉して suppression を
  解除する (有界な退避路; highlight は復帰させず invalidate で
  落とす)。
- 通知待ちのない drift 抑制中に、表示領域内でローカル選択を始める
  左押下があれば、旧選択・キャッシュ・強調を破棄し、現在の表示を
  新しい操作の起点とする。旧選択を再認定する処理ではない。wheel、
  TUI 所有の押下、領域外の押下では置換しない。
- 反復行の一致だけでは選択の根拠にならない。候補上で可視の選択部分は
  間引いた probe とは別に保存済みの本文と照合し、不一致なら他の行が
  一致しても `Mismatch`。未照合中の screen 出力で選択の根拠を
  書き換えない。選択外の更新は許容する。同じ本文・同じ観測結果の
  別行は、行 ID を持たない snapshot からは識別できない。
- 検証の信頼度: scrollback probe (`logicalY < max`) は上流契約上
  immutable なので 1 件の矛盾で `Mismatch`、`Match` は scrollback
  probe 1 件以上または screen probe 2 件以上の一致を要求する
  (screen 1 行の一致は偶然ありうる)。probe が無い・解決不能・
  空白のみなら `Unknown`。さらに非 blank probe が**全て**矛盾
  する wholesale mismatch も `Mismatch` とみなし、frame-first
  drift を同じ write で suppression に落とす (screen 行の
  repaint noise だけでは evidence にしない)。binding 検証は
  snapshot engine (`history().scrollback == 0`) でのみ有効 —
  scrollback を持つ engine では reported metrics が唯一の真実
  として従来どおり eager adopt する。
- 論理行 ↔ engine 行の対応は **`frameScroll`** で行う:
  `engine_row = history().viewportTop + (logicalY - top)`,
  `top = max - offset`。表示ウィンドウ外の論理行は engine に
  存在しないため、表示中に `selectionCache` が行ごとの `textOf`
  スライス (`unwrap/trim` 済み) と `rowContinues` (soft-wrap 継続)
  を捕捉し、`selection_text` が canonical copy text を組み立てる
  (行連結は wrap 継続を除き `\n`、末尾の空行は落とす — 全行
  `textOf` と byte 一致をテストで固定)。cache/probe の保守
  (再検証・捕捉) は `write()` が offset 変化を伴わない scroll report
  無しに `SCROLL_QUIET_WRITES` (=2) frame 連続で到着し、pending
  無し・(非 suppression または drift suppression が
  `SCROLL_STRIKE_MIN_TICKS` 経過済み)の時だけ走らせる:
  report 直後の write は
  まだ scroll 前 content を運びうるため、その窓で engine 行を
  読んで cache/probe を汚染しない。probe 捕捉はこの quiet gate に
  加えて 2 箇所でも行う: (a) binding が content 検証で確定した
  瞬間 (pending `Match` bind・report 到着時 `Match`・drift 復帰
  `Match`) — 検証済み window の anchor は次の report の検証に使う
  ため、idle pane で quiet write が停滞しても scroll 連鎖が
  検証不能に陥らない。(b) ユーザー操作起点の読み取り
  (`selection_text`/`select_all`/drag 進行) — select→scroll が
  #1636 の主要経路であり、操作時点が最も anchor を要する。
  いずれも `scrollSuppressed` 中は捕捉しない (未検証 content の
  anchor は検証を汚染する)。
  さらに scrollback cap での append+prune は `max` 不変・report 無しで
  全 kept row を 1 つずらすため、上流が scrollback 世代を公開しない
  制約下では「scrollback 行 (`y < max`) は不変」という契約を使い、
  表示中の cached scrollback 行の再読が変われば identity 破断と
  みなして selection 全体を invalidate する (screen 行 `y >= max`
  は正当に再描画されるため refresh のみ)。probe が存在する場合は
  content drift の suppression が先に効くが、report を伴わない
  drift (cap prune) では suppression が解けないままなので、
  `SCROLL_STRIKE_MIN_TICKS` (=15) tick 経過後 — scroll report の
  poll 周期 (~100ms) を十分に超え、in-flight frame を identity
  破断と誤認しない窓 — には quiet gate を suppression 中も開き、
  strike が 2 回 persist すれば selection を破棄する
  (suppression timeout = 60 tick の re-anchor より先に収束)。
- `render_set_viewport_shift` の `shift = offset - max` を scene /
  renderer へ伝え、`viewportTop - shift` が論理 top に一致する
  投影原点になる (TS `scene.ts` / Rust `terminal-render`)。
  selection/highlight の wash・`cellAt`・mouse report 座標・
  scrollbar target も同じ論理空間で解決する。
- `viewport_rows` の変化 (resize/reflow) または `max` の縮小
  (history prune) は座標の信頼性を失うため、selection と highlights
  を明示的に invalidate する (残しておくと別の行を highlight する)。
- **選択ドラッグ中の viewport 端オートスクロール (issue #433)**:
  pointer がグリッド外へ出ても select drag は継続し、ポインタ位置を
  cell 単位の float で保持する。最外周 1 行またはオーバーシュート
  で edge zone に入り、`tick()` が毎フレーム scroll を要求する
  (速度はオーバーシュート距離で逓増、行数でクランプ)。ホスト
  viewport が報告済み (`hostScrollChanged` 受信後) の場合は
  `scroll_viewport_request {rows}` — `pane.scroll` の絶対 offset —
  を発行する (issue #1636)。相対 `scroll_request` にフォールバック
  すると engine ローカルの scroll が走り、`viewport_top - shift`
  投影が scrollback とずれて選択ハイライトが無関係な行に残る。
  host viewport 未報告のローカル履歴モードでは従来どおり
  `scroll_request {direction, lines}` を発行し、ホストが
  `pane.scroll` またはローカル履歴へ写像する。結果はいずれも
  `pane.scroll_changed` → `hostScrollChanged` で戻る。wheel 経路
  (`AttachScroll`) は select drag 中には使わない — TUI の mouse
  report との arbitration を避けるため。pointerup/cancel/dispose で
  停止する。
- **スクロール flush 中の release (issue #639)**: ドラッグ中に
  edge auto-scroll の scroll 要求 (`scroll_request` /
  `scroll_viewport_request`) を出した、または gesture 中に viewport が動いた
  場合、pointerup 時点では in-flight の `pane.scroll` /
  `pane.scroll_changed` が未着で端点が確定できない。core はドラッグを
  settle 状態に移し (edge scroll は停止)、移動端の再導出だけを
  tick ごとに続け、`viewportVersion` が
  `COMMIT_SETTLE_QUIET_TICKS` フレーム静穏になるか
  `COMMIT_SETTLE_MAX_TICKS` に達した時点で `selection_commit` を
  発行する。これにより clipboard 化は flush 完了後の確定座標で
  `textOf` を引き、viewport 下端の数行が欠ける一過性 race を防ぐ。
  settle 中の新規 pointerDown/pointerMove/pointerCancel/searchStep は
  pending commit をその場で確定し、selection の clear/invalidate は
  commit なしで破棄する。
- アンカー契約は §5.2 (issue #427) を共有する: アンカーは論理
  kept-row 座標で固定、移動端は pointer の cell 座標から frame 確定
  viewport top 経由で毎フレーム再導出するため、ホスト駆動の
  スクロールに追従して選択が伸びる。
- TS `surfaceCore` / Rust `terminal-surface` の両 adapter が同一
  契約を持ち、differential scenario `terminal.surface-host-scroll`
  (core) と `terminal.scene-viewport-shift` (投影)、および snapshot
  stream 上の選択存続ケース (issue #1636) が固定する。

## 6. Paste / clipboard

- `paste` event → `onPasteText` → herdr `pane.send_input` (issue #434)。
  TerminalAnsi attach ストリームは pane の画面を再エンコードした blit
  であり DECSET 系列を一切含まないため、クライアント engine の
  mode 2004 は常に off で `encodePaste` は絶対に bracket しない
  (改行が CR 化され行ごとに実行される不具合の根因)。herdr 側は
  `pane.send_input` が text を `encode_api_text` に通し、pane runtime
  の `bracketed_paste_enabled()` を見て `\x1b[200~…\x1b[201~` で包む
  ため、mode の正本は server に残る (keys は空で送り、text のみが
  符号化される)。`pane.send_text` は生バイトをそのまま書き込む
  literal-text 経路であり paste には使わない — PaneMessageDialog /
  artifacts の意図的な literal 配送だけが残る。`sanitizePasteText`
  が body 中の ESC を空白化し、server 側 wrapper を早期終了させる
  注入を防ぐ (libghostty encoder と同じ最小規則)。attach プロトコルが
  paste mode を push するようになれば (herdrdev/herdr#6215)、
  engine `encodePaste` 経路へ戻せる。
- `pane.send_input` と herdr 本来の paste 経路 (`try_send_paste` →
  `paste_payload`) の残差: 前者は `encode_api_text` のみで、Windows
  での改行正規化 (`prepare_paste_text_for_pty`、LF→CRLF) と
  `scroll_reset` を行わない。0.9.5 時点で paste を bracket する
  JSON-RPC は `pane.send_input` のみであり、herdr CLI 自身も
  `pane run` を同経路で送る。upstream が `pane.send_text` の wrap か
  専用 paste RPC を入れた場合はそちらへ移行する。
- mode off (pane が 2004 を要求していない) の複数行 paste は
  bracket なしの生バイトとして届き、readline 系では改行が
  accept-line として働き得る — これは標準端末の unbracketed paste
  意味論であり、client 側で改行を除去/置換して見かけ上安全化は
  しない (issue #434 要求)。mode on の TUI/agent pane では
  一括 paste として配送される。
- **暫定経路と本来契約の差異・移行条件 (issue #434)**: 現行は
  `pane.send_input` RPC 経由で、attach `Input` ストリームとは別
  チャネルのため、paste 直後のキー入力との配送順序は server 側の
  処理順に依存する (同一 pane への連続操作では実害は稀だが、
  厳密な順序保証はない)。本来契約は attach ストリーム上の
  `encodePaste` で、兄弟のキー/マウス入力と同じ順序列を保つ。
  差異は3点: (1)配送チャネルと順序、(2) mode off 時の改行変換
  (engine は LF→CR、send_input は LF のまま — readline ではどちらも
  accept-line になり得るため実害は同等)、(3) body の制御文字処理
  (engine は C0 を空白化、暫定経路は ESC のみ空白化)。
  移行条件: herdrdev/herdr#6215 (attach への pane mode-state
  push、MouseCapture variant 8 と同型) が採用された時点で
  `onPasteText` 配線を外し `encodePaste` へ戻す。それまでは
  `pane.send_input` が mode の正本を持つため機能差はない。
- OSC 52 等の clipboard write は `onClipboardWrite` →
  `navigator.clipboard.writeText` (現行維持)。
  **attach 経路の既知ギャップ (issue #1101 / #1635)**: pane の
  OSC 52 / BEL は herdr server が消費し `AppEvent::ClipboardWrite` /
  `TerminalBell` として **foreground ClientShell にのみ** 転送する
  (`send_to_foreground_client`、`is_active_shell_client` ゲート)。
  TerminalAttach/Observe client には variant 5/9 が配送されず
  (attach stream の `Terminal` frame にも生 byte は含まれない)、
  attach 配下の pane が書く OSC 52 は client に届かない
  (upstream: herdrdev/herdr#6381)。#1101 で client 側の配管は完了済み:
  `link.ts` / `herdr-bridge` は variant 5/9 を decode し、
  `terminal_clipboard`/`terminal_bell` bridge frame 経由で
  Electron (`terminal.tsx`) と CPUI/GPUI host の bell dot /
  clipboard write 経路へ届く。CPUI では両 frame に明示的な machine を要求し、
  標準 clipboard への端末書込みは表示中かつキーボードフォーカスを持つ
  生存中の pane に限る。BEL は非フォーカス pane でも当該 pane に表示する。
  CPUI の出力は 1 frame に 1 件。出力時まで入力を所有する pane の
  明示コピー・copy mode yank、端末の最終書込み、ローカル選択の自動コピー
  （既定 OFF）の順に優先し、採用したローカル操作だけに FX を出す。別 frame の
  イベントは同一操作と推定しない。互換 fixture は実配送の証明ではない。
  非 attach の engine 直結経路では `onClipboardWrite` がそのまま機能する。
- 構造化コピー (issue #429): pane コンテキストメニューの
  「Copy output…」が transcript/scrollback/pattern の候補から
  明示コピーする経路。詳細契約は `docs/design/ux/report-copy.md`。

## 7. 契約テスト要件 (#155 と連携)

決定的に検証するイベント列:

- composition: start → update → end(commit) / end(cancel) / 連続2回 /
  変換中 keydown が pane へ出ないこと
- focus: mode 1004 on/off × focusin/focusout で CSI I/O の有無
- mouse: mode 別に press/motion/release/wheel/any-motion のバイト列
- 選択: mouse mode ON/OFF × plain drag / Shift+drag の分岐
- 座標: viewportTop オフセット (scrollback 中) の cell 変換

### 7.1 カバレッジ対応表 (issue #155)

`bun test` に DOM がないため、契約は「DOM 非依存の policy 層
(`web/src/lib/ghostty/input/policy.ts`) + engine 層 (`session.ts`)」で検証し、
`GhosttySurface` は DOM event を policy 呼び出しへ写像するだけの薄い
adapter とする。

| 契約行 | 検証場所 |
| --- | --- |
| composition lifecycle / cancel / 連続 / insertText dedupe | `inputPolicy.test.ts` `CompositionTracker` |
| 変換中 keydown 抑制 + 文字キーの beforeinput 経路 | `inputPolicy.test.ts` `bypassesKeyEncoder` / `CompositionTracker`; surface 配線は RC 実機 (§3.3) |
| focus 1004 on/off → CSI I/O | `inputPolicy.test.ts` `focusReport` + `session.test.ts` modes() |
| mouse mode 別バイト列 (none/x10/normal/button/any、press/release/motion/wheel) | `session.test.ts` mouse-mode matrix + SGR/any-motion tests |
| 選択 vs report 分岐 (plain/Shift+drag) | `inputPolicy.test.ts` `pointerDragKind` |
| wheel → wheelUp/Down/Left/Right・scrollback 分岐 | `inputPolicy.test.ts` `wheelButton` (mode 分岐は `surface.wheel`、mouse mode ON/OFF は session matrix で担保) |
| 座標 viewportTop 変換・scrollback 領域の拒否 | `inputPolicy.test.ts` `mouseReportCell` |

残余 (DOM/実機でしか検証できないもの) は RC チェックリスト
(`docs/design/conformance/verification.md`) に列挙し、未検証を成功扱いしない。
