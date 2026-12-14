# CPUI 製品の設計・実装・検証対応台帳

[#1381](https://github.com/rebuildup/hoxay/issues/1381) の受入作業に使う。検証時の release 基準は `6cc835f703e7cd5dfb24ae047beb899256fcf5bc`。macOS arm64 と Windows 11 x64 の隔離管理導入・更新で照合したローカル統合候補は `e3bb39259e719995ba16b8a65f2922544bed7b98`。端末マウント回収の修正を含む。同候補の配布物の証跡マニフェスト SHA-256 は `37aeb6e0649e9f9050520713e52f9d0cdd467889fa87d7fd72411a2c4f3f8e1a`。以下で `c4e03845eeb6d5021878307a680dd5d872e5bea5` を引用する箇所は以前の配布候補の記録で、当時の証跡マニフェスト SHA-256 は `7eb168b395d9d6a3c6d4d3410ef5df60df712f2557edb11fb1335e4c95e65781`。`f864ffee` は同一 SHA の macOS / Windows 配布物を作成し、下記の隔離実 PTY と展開後の診断を確認した描画改善候補。[#1381 の検証記録](https://github.com/rebuildup/hoxay/issues/1381)

撮影の観測器は `46774683232d1f5cd3eac70f4a4dffd991d5df2a`。別のソケット指定が呼び出し元にある状態で、両 OS の指定された隔離 herdr セッションから状態を取得できることを検証した。以下の表で [#1214](https://github.com/rebuildup/hoxay/pull/1214) や [#1384](https://github.com/rebuildup/hoxay/pull/1384) を引用する箇所は、その時点の実装・証跡を参照する。

設計と適用範囲は [ADR-0043](../../adr/ADR-0043.md)、[Pen 正本対応表](../../design/cpui/pen-canonical.md)、[参照マニフェスト](../../design/evidence/1303/reference.json)、[製品機能台帳](../capabilities.json)、[移植台帳](../ledger/port.json) に従う。Pen blob は `2145a83733c93029e6a9d749f31ba17ea1f2e6b8`。受入権限と解禁は [layer-state.json](layer-state.json) と [層ゲート](../layer-gates.md) が決める。表の実装・証跡は記載した候補の観測範囲を示す。受入はシナリオごとに同一 SHA・fixture・状態・テーマ・表示中画像・OS・viewport・DPR・独立判定を照合する。

## 層と依存順

| 層 | 正式状態 | 担当・適用契約 | 実装・既存証跡と残件 |
| --- | --- | --- | --- |
| L0 | partial | #908 / #1309 / #1318 / #1071、Pen capture、scope、各軸の判定 | 18参照、両 OS の隔離 fixture 観測、ウィンドウモードを照合する Pen 判定器あり。提示中の観測、全シナリオの結合、独立スコープ承認と正式受入が残る。 |
| L1a | partial | #1014 / #1045、OS メニュー・ウィンドウ・DPI・ライフサイクル | [window.md](../../design/cpui/window.md)、PR #1224 の macOS 操作、#1054 の Windows attach 実績は別 SHA。両 OS の通常導入候補で window mode・DPI・focus・復帰を再確認。 |
| L1b | reacceptance-required | #1015 / #1212、正規シェル、正式な下位部品、sidebar・tabs・pane grid・panel・overlay | #1214 に一部の実画面と操作証跡。下表に列挙した Pen ケースと狭幅、スクロール、resize、drag、overlay の実操作を閉じる。 |
| L1c | partial | #1016、Pen token・font・glyph・入力共通系 | #1214 の Inter / JetBrains Mono、描画回帰、枠線試験。両 OS の font fallback、明暗、IME、pointer capture、focus と accessibility を照合。 |
| L1d | partial | #938、実 PTY・セル・キー・IME・clipboard・非干渉・復旧 | `e3bb3925` の別ビルドを両 OS の実機でオフスクリーン描画し、隔離実 PTY の11項目、3・6ペインの30秒負荷、強制終了後の復旧、マウント回収を確認。提示中の OS 入力経路と正式受入が残る。 |
| L2 | frozen | #908 / #931 / #935 / #954、L1 受入後に primitives を再受入 | `components/actions`、`fields`、`feedback`、`layout`、`overlays`。既存 story を活用し実製品で hover・focus・disabled・destructive と明暗を測定。 |
| L3 | frozen | #908 / #937、L2 後に composites を再受入 | `components/nav`、`overlays` と製品の `chrome`。実データ、行選択、キーボード、スクロール、重なり順を照合。 |
| L4 | frozen | #939 / #1084、L3 後に surfaces を再受入 | `components/surfaces` と下記パネル。L4 の fixture を実データ・正常/空/異常/復旧へ接続して検証。 |
| L5 | frozen | #940 / #1006 / #1007 / #1081 / #1202 / #790、L1–L4 後に application integration | 同一候補の両 OS 配布物を照合。両 OS の隔離管理領域で候補への更新・失敗時の維持・ロールバックを確認。macOS の Launch Services 登録、両 OS の実ウィンドウ提示、解禁後の plugin・永続化・製品操作が残る。 |

## 独立スコープレビュー

release `6cc835f7` のゲートで、両 OS の配布候補 `c4e03845`、端末回収の修正を含むローカル head `0f38387e`、#1214 `b5b53231`、#1390 `04fd564b` を再検査した。すべて FAIL。配布候補と #1214 のテキスト差分のうち、パス・基準 blob・ハンク SHA-256 が一致するものは228件。#1390 の15件は配布候補とローカル head の両方で一致した。レビュー資料を照合できる範囲を示す。配布候補はこれに加え、#1214 にないハンク110件と、差分全体の内容承認が必要なフォント3件・`shared/keybinds.json` がある。[#1214](https://github.com/rebuildup/hoxay/pull/1214)・[#1390](https://github.com/rebuildup/hoxay/pull/1390)

配布候補・ローカル head・#1214 に共通する `vendor/cpui/src/ui/layout/resizable.rs` の5ハンクには既存承認があるが、根拠の `docs/design/cpui/rendering-input.md` は Pen 正本採用前のハッシュを参照している。正本採用コミット `4812f1fc` の前後で一致するハッシュを照合した。現行の一括処理も同じキーの旧記録を保持し、メモリ上で新しい根拠への差し替えを試すと5件の衝突を報告する。この5件は現行の根拠での独立レビューと、trusted base の記録更新を要する。スコープ検査55テストは PASS。対象 SHA、各ハンク、失効した記録と検査ログを含むマニフェスト SHA-256 は `7fb1a0d314b82f6a7e57cd574076cfa20eac1027f5625061f032209fa222f93a`。

## 18 の参照フレーム

実装経路は `crates/ui-cpui/src/` からの相対表記。OS 指定のあるフレームは対象 OS で比較する。共通シェルと操作は macOS / Windows 11 で確認する。

以前の撮影記録29件を、PNG のハッシュ・寸法と観測記録で照合した。22件で表示中を確認済み。配布候補 `c4e03845` に一致する SHA は0件。うち `CyyNH` の旧版は対象ペインメニューの表示と 1440×900 @2× を確認できる。`rN8DH` 向けの表示中画像3件は 1710×1074 @2×で、正本の 1440×900 と異なり、当時の記録にウィンドウモード観測もない。18参照の OS 別32件について、配布候補の提示中画像を改めて照合する。

判定器は Pen の7つのオーバーレイ参照で、指定されたメニュー・ホバーカード・ツールチップが最前面にあることを要求する。レビュー票と撮影観測に同じ欠落や別の最前面表示を記録した場合も拒否する。回帰テストは修正前に誤受入を検出し、修正後の41件と全体 CI が通過した。画像監査と回帰証跡のマニフェスト SHA-256 は `4cd7fe6f75f34524ee7426dae21154cfdfcc3e9210cc7c64f9406f8c290fd236`。

撮影の観測器は PNG の終端とチャンクのチェックサムを照合する。判定器は受入を返す前にピクセルデータもデコードする。ヘッダーだけの33バイトを受理した CLI の判定を修正し、撮影済みの実ウィンドウ画像29件と配布候補の画像資料6件で画像検査が通過した。固定バージョンの Bun 1.4.4 で Pen 判定42件が通過。正本の18参照と全体 CI も通過した。検証マニフェスト SHA-256 は `3261ac4bd8f64d37b286c3c31f4974d76a26166fd565fb5ac74b45d0a1f083a8`。

`c43dd7bf` の判定器は `rQn7x` の3ペイン、`oEOh5` のドック済み右パネル、`u67fpV` の遠隔機器のズーム、`TPVUE` の設定ルート、`kFTd7` のオフライン、`aP21x` の sidebar 閉を Pen 正本に照合する。レビュー契約と撮影観測が同じ誤状態でも受理した6件を再現し、修正後の48テスト、型検査、正本18参照が通過した。既存29件の撮影中、検査対象の `rQn7x` 8件は観測状態が一致し、6件は提示中だった。他の5フレームの該当撮影はこの集合にない。状態照合の証跡マニフェスト SHA-256 は `512d642ada5cff642fc5850688f158a95f40c87523f09d124a222c654ee87e51`。設定の選択カテゴリ、複数機器の行表示、Thread Details の内容などは、該当する実ウィンドウの独立比較で確認する。

`c03a3ed3` の判定器は、比較領域の Pen ノードが対象フレームの子または参照コンポーネントに属することを照合する。存在しない ID と別フレームの ID を拒否し、独立レビューを宣言済みの Pen 比較軸に結び付ける。回帰2件、判定・スコープ105件、型検査、正本18参照のノード解決が通過。現行 release の trusted-base 検査は既存の345件で FAIL。証跡マニフェスト SHA-256 は `7498b24b250c8b48dd42cc05ed1198bd4bf71bf9939f66f8d9a30009108c2bf2`。実ウィンドウでの対象インスタンス・variant の独立比較は引き続き必要。

`a0f4083f` は #1384 の採取元判定を現行の Pen 判定器に取り込んだ。採取元と撮影記録が一致した場合でも、隔離 Windows 診断の画像や macOS 専用の採取元で記録した Windows フレームには提示証跡の受理を返さない。修正前の誤受入2件、修正後の判定・スコープ107件、型検査、正本18参照を照合した。証跡マニフェスト SHA-256 は `e2bb2a7c6f44d4c13f68a05cdf8af5ec9040f61a1425c389fae28c1e641c04a6`。Windows の提示を検証できる採取経路の資格と、同一候補の実ウィンドウ証跡が残る。[#1384](https://github.com/rebuildup/hoxay/pull/1384)

| Pen / 状態 | 実装経路と担当 | 現在の証跡・次の受入 |
| --- | --- | --- |
| `rQn7x` 暗テーマのシェル | `chrome/{shell,sidebar}.rs`、#1015/#1016 | #1214 の同一 SHA macOS 配布用バンドルを 1440×900 @2×・3ペインで提示。端末背景と外側の枠線の採取点が一致。内側ハイライト、右列 1 px、Git/Agent/Attention/Usage、完全な fixture、Windows、独立判定は継続。PNG `99fa7c15c19f06c834f44b77c365f1687f438a179c680f7a1ed014bb365d8299`。 |
| `oEOh5` ドック右パネル | `chrome/{shell,right_panel}.rs`、#1015/#939 | #1214 の panel 操作と旧比較。ドック幅・tab switch・surface 内容を同じ状態で再撮影。 |
| `u67fpV` 明テーマ・複数機器・ズーム | `chrome/{shell,sidebar}.rs`、#1015/#1016 | #1214 のズームによる可視ペイン照合と旧比較。macOS light の実ウィンドウ撮影・判定入力は下記節どおり `blocked-review` まで到達。機器状態、ズーム解除の両 OS 走査が残る。 |
| `TPVUE` 設定 overlay | `chrome/settings.rs`、`components/overlays/settings_modal.rs`、#1015/#1006 | #1214 の入り口の表示。設定カテゴリ・選択・保存・起動後復元は設定 surface 解禁後に検証。 |
| `nuoTs` コマンドパレット | `chrome/shell.rs`、`components/overlays/command.rs`、#1015/#937 | overlay 観測あり。既定・検索・空、矢印、Enter、フォーカス復帰を表示中に確認。 |
| `kFTd7` 機器オフライン | `chrome/{shell,sidebar}.rs`、`host/bridge.rs`、#1015/#938 | ssh トランスポート切断（server 停止＋wrapper 退避）で `canvas: stale`・可視ペイン0を撮影、`blocked-review`（下記節）。`machine_disconnect` 起点の到達は context menu 項目の合成クリック不発（FO9PY と同系の overlay hit 問題、要調査）で未検証。切断→復帰と入力ドラフトの非自動送信を状態つきで撮影。 |
| `B1BIYI` Windows ウィンドウ＋ドック | `bin/hoxay-cpui.rs`、`chrome/window_state.rs`、#1014/#1015 | #1046 の実機証跡は別 SHA。現候補の提示中キャプチャ、caption、resize、dock が残る。 |
| `IvaOi` Windows 最大化 | 同上、#1014 | 現候補の最大化・復元・DPI の実機提示が残る。 |
| `Po1RF` Windows fullscreen | 同上、#1014 | 現候補の fullscreen 往復・メニュー/フォーカス挙動が残る。 |
| `rN8DH` macOS fullscreen | `bin/hoxay-cpui.rs`、`chrome/{shell,window_state}.rs`、#1014 | #1224 の fullscreen 往復は別 SHA。現候補で header hover reveal とフォーカスの提示が残る。 |
| `aP21x` sidebar 閉・thread details | `chrome/{shell,right_panel}.rs`、#1015/#939 | sidebar close と panel 開閉の操作あり。Thread Details の実データ・状態は担当範囲で再受入。 |
| `JoPwB` Source Control clean | `components/surfaces/code/git.rs`、#939/#1006/#1315 | `100` と Commit 表示は clean の実データ契約と矛盾。データ契約を優先し、原本の扱いは #1315 の決定待ち。 |
| `nhwoS` ワークスペースメニュー | `chrome/sidebar.rs`、`components/overlays/menu.rs`、#1015/#1217 | #1214 で実シェルの5操作・対象・起動／閉鎖／フォーカス復帰をオフスクリーン検証。両 OS の表示比較、Copy/Focus の実操作が残る。 |
| `hNwFL` デバイスメニュー | 同上、#1015/#1217 | Connect/Disconnect とハイライトをオフスクリーン検証。実機接続動作と明テーマ画像が残る。 |
| `d8olD` タブメニュー | `chrome/shell.rs`、`components/overlays/menu.rs`、#1015/#1217 | 無効項目・移動方向・ハイライト・keyboard をオフスクリーン検証。端のタブと中間タブの実操作・画像が残る。 |
| `CyyNH` ペインメニュー | 同上、#1015/#1217 | overlay 対象と開閉を観測。項目 variant・各操作・フォーカス復帰と実画面比較が残る。 |
| `FO9PY` Agent hover | `chrome/sidebar.rs`、`components/feedback/agent_status.rs`、#1015/#1016 | overlay kind/target を観測。実 Agent 状態と hover の表示比較・ポインタ離脱が残る。CGEvent 合成ホバーは `agent-hover-card` を1回だけ遷移させた後 `hovered()` が復帰せず flicker/消失し、`observedFrame` の before/after 一致条件を満たせない（2026-12-14 実測、候補 `aec52af0`）。`ui.overlay` は常に interactive で widget hit を登録するため、 anchored float のヒット領域が行の hover を奪う可能性を要調査。tooltip 系は `float_layer(interactive=false)` で別経路。 |
| `hg349` デバイス追加 tooltip | `chrome/sidebar.rs`、`components/overlays/tooltip.rs`、#1015 | #1214 で遅延・描画対象・離脱をオフスクリーン検証。表示位置と明暗の両 OS 比較が残る。 |

## Panel Library

カード ID は Pen 上の表示コンテナ。受入はカード内の製品状態を対象とする。OS 所有メニューバー・タスクバーは native 動作として確認する。

| 担当領域・実装経路 | Pen のカードと追加 case | 既存証跡から残る経路 |
| --- | --- | --- |
| Sidebar / #1015、`chrome/sidebar.rs` | `ZULkU` workspace、`j1vaeo` multi-machine、`T3Fwca` search、`TDAlN` Agents Dock | `rQn7x` 部分証跡。統合候補で検索欄の明暗・フォーカスと絞り込み・解除をオフスクリーン検証。提示中の検索画像、選択・長い行・Agent 状態・棚の展開と件数を実データで比較。 |
| 右パネル / #1015/#939、`chrome/right_panel.rs`、`components/surfaces` | `Lhs2W` Source Control、`xByPQ` clean、`lF4Qu` agent details、`mfxVq` worktrees、`A1FYju` add surface | L1b の chrome と L4/L5 内容。実データ・保留/エラー・mutation/recovery は凍結解除後に照合。 |
| Settings / #939/#1006、`components/overlays/settings_modal.rs`、`chrome/settings.rs` | `Q9ebUq` nav default、`VO9T1` search、`xNKjd` empty、`ZOKDT` General、`QhD0F` Appearance、`ursG9` Connections、`dNH6Z` Terminal、`DGAYX` Diagnostics、`CEmWf` About | 一部の入り口と既存 UI はあり。設定別の適用・再起動後復元・異常値・暗明を解禁後に確認。 |
| Usage / #939/#1006、`components/surfaces/platform/usage.rs` | `j8y7c` Limits、`mCUUz` Usage & cost | fixture は staged。実 usage、読み込み・空・エラーと復帰、開閉操作を解禁後に確認。 |
| Overlays / #1015/#937/#939、`chrome/{shell,sidebar}.rs`、`components/overlays`、`components/feedback` | `iw5OX` pane context、`PhKl7` palette query、`Q7NITx` expanded toast、`IOXwQ` collapsed、`N54dW` machine menu、`YLoTk` Thread Details | overlay 観測と toast story を活用。実イベント、状態変化、重なり順、Esc/Enter、独立画像判定を確認。Thread Details 内容は解禁後。 |
| Dialogs / #1015/#937、`components/overlays/dialogs.rs`、`chrome/{shell,sidebar}.rs` | `kgUMF` Add machine、`Q8vkn` error、`zDUjU` Rename、`Jnxoh` Remove、`gPFkZ` Prompt agent、`EpmwH` Send text、`pYsme` Close workspace | close の製品シェル操作は確認あり。実 RPC 成否、取消、フォーカス、内容と画像をケース別に結合。 |
| Canvas states / #1015/#938、`chrome/shell.rs`、`host/bridge.rs` | `J9mjh` Connecting、`k65IOH` Loading、`Sq6Iu` Stale、`W3yW1c` Disabled、`uYkNu` Error、`c4zTf` No workspaces、`XLzyL` No panes | 観測型に canvas 状態あり。実接続の遷移、再試行、入力復旧と提示画像が残る。 |
| OS / #1014、`chrome/window_state.rs`、`vendor/cpui/src/platform` | `n7w8Zt` macOS menu、`g3eW4Y` Windows Alt、`u5BVp` caption、`Dhg47` OS matrix | #1224 と #1046 の別 SHA 証跡。現在の候補で実ウィンドウ、OS キー、caption、move/resize/DPI を検証。 |

## 変数から部品と製品状態への対応

92 変数の具体値とテーマ差は [Pen token audit](../../design/conformance/pen-token-audit.md) と `crates/ui-cpui/src/theme/tokens.rs` を照合する。寸法は [geometry audit](../../design/conformance/pen-geometry-audit.md) と製品実測を使う。色・文字・寸法・状態の対応は [Pen 正本対応表 §3–8](../../design/cpui/pen-canonical.md) に沿い、下表の部品単位で局所判定を付ける。

| 領域 | 担当 | CPUI 経路 | 製品の受入 case |
| --- | --- | --- | --- |
| Actions | L2 / #931 | `components/actions; chrome/shell.rs` | 押下・keyboard・disabled・destructive と panel toggle |
| Fields | L2 / #931 | `components/fields; components/overlays/settings_modal.rs` | 空・入力中・focus・disabled・popover とキーボード |
| Identity | L1c / #1016、L2 / #935 | `components/feedback/agent_status.rs; theme/lucide.rs` | 実 Agent の glyph/status、暗明と非色ラベル |
| Navigation | L1b / #1015、L3 / #937 | `components/nav; chrome/shell.rs; chrome/right_panel.rs` | active/hover、switch、長いラベル、overflow と reorder |
| Lists and shelves | L1b / #1015、L3 / #937 | `chrome/sidebar.rs; components/nav` | 選択、機器状態、検索、棚の展開と実件数 |
| Panes and canvas | L1b / #1015、L1d / #938 | `chrome/shell.rs; components/layout/pane_grid.rs; host/terminal.rs` | 焦点・hover・split・zoom・empty/error と本物の PTY |
| OS chrome | L1a / #1014 | `bin/hoxay-cpui.rs; chrome/window_state.rs; vendor/cpui/src/platform` | OS 管理の caption/menu、fullscreen、hover reveal と復元 |
| Menus and overlays | L1b / #1015、L3 / #937 | `chrome/sidebar.rs; chrome/shell.rs; components/overlays` | アンカー、範囲、遅延、項目状態、dismiss と focus 復帰 |
| Feedback | L2 / #954、L3 / #937 | `components/feedback; chrome/shell.rs` | メッセージ、空、toast 展開・自動終了・再入 |
| Dialogs | L3 / #937 | `components/overlays/dialogs.rs; chrome/shell.rs; chrome/sidebar.rs` | 確認、破壊操作、validation、取消、focus 復帰 |
| Right panel data | L4 / #939、L5 / #1006 | `chrome/right_panel.rs; components/surfaces` | パネルと実 mutation・empty/error・同状態再表示 |
| Settings | L4 / #939、L5 / #1006 | `chrome/settings.rs; components/overlays/settings_modal.rs` | nav 検索、各設定状態、保存、復元、OS 差 |

Pen の reusable 定義100件の索引。variant 行には実際に定義された子 ID を記載する。Variant 値の全組み合わせを補完して数えない。

| Pen ID | 部品 | 領域 | Variant 子の ID と状態 |
| --- | --- | --- | --- |
| `Crfp4` | Button | Actions | `l88xyE` variant=primary, size=sm<br>`tKy1g` variant=primary, size=xs<br>`gerJN` variant=primary, size=micro<br>`OvOq0` variant=secondary, size=sm<br>`pNUdA` variant=secondary, size=xs<br>`if4AH` variant=secondary, size=micro<br>`bjKM1` variant=outline, size=sm<br>`B5kM3E` variant=outline, size=xs<br>`K7RNGp` variant=outline, size=micro<br>`U7dJDO` variant=ghost, size=sm<br>`T6Lrzf` variant=ghost, size=xs<br>`sGg3B` variant=ghost, size=micro<br>`LhgQn` variant=ghost-muted, size=sm<br>`I1T80` variant=ghost-muted, size=xs<br>`a4Hi5v` variant=ghost-muted, size=micro<br>`wXh2g` variant=destructive, size=sm<br>`BIiyQ` variant=destructive, size=xs<br>`Y4rVh` variant=destructive, size=micro |
| `oN5L3` | Icon Button | Actions | `o30Bls` size=sm, state=default<br>`V0GPqz` size=sm, state=hover<br>`v4juA` size=sm, state=disabled<br>`LGlxg` size=xs, state=default<br>`r1WNUT` size=xs, state=hover<br>`T1A7y4` size=xs, state=disabled<br>`oNgGf` size=micro, state=default<br>`D09JD` size=micro, state=hover<br>`SiIlz` size=micro, state=disabled |
| `H25yR` | Switch | Actions | `MsDvt` size=default, state=on<br>`x2Jro3` size=default, state=off<br>`cbQga` size=default, state=disabled<br>`rYCFn` size=sm, state=on<br>`L4d3lF` size=sm, state=off<br>`mRVEF` size=sm, state=disabled |
| `XNiM9` | Segmented Item | Actions | `X2rGfW` state=default<br>`XRtRM` state=active<br>`dETJf` state=disabled |
| `e8gUpQ` | Panel Control | Actions | `XWcl9` control=thread, state=default<br>`PK8af` control=thread, state=hover<br>`LpGF9` control=thread, state=active<br>`Pn9Qi` control=panel, state=default<br>`y1L9Eo` control=panel, state=hover<br>`Sp3dO` control=panel, state=active |
| `Q0n6Z` | Kbd | Fields | `y1JYJM` variant=default<br>`wYCHF` variant=outline |
| `UiiLt` | Input | Fields | `A2j2y` size=default, state=empty<br>`Q0GFZ` size=default, state=filled<br>`XCiaW` size=default, state=focus<br>`tMv7a` size=default, state=disabled<br>`nlDux` size=compact, state=empty<br>`ezsUi` size=compact, state=filled<br>`ZyHyB` size=compact, state=focus<br>`n6XTK` size=compact, state=disabled<br>`xg1cy` size=sm, state=empty<br>`V7gUFG` size=sm, state=filled<br>`AL46N` size=sm, state=focus<br>`uY38L` size=sm, state=disabled |
| `LPkPq` | Select Trigger | Fields | `q2B7V6` state=default<br>`h99SAZ` state=open<br>`ohgil` state=disabled |
| `GaLV0` | Textarea | Fields | `ZX319` state=empty<br>`L3NOr` state=filled<br>`OGrAT` state=focus |
| `aiycQ` | Search Field | Fields | `JO3j9` state=empty<br>`qUAb3` state=filled<br>`R2JUw9` state=focus |
| `DxM1U` | Status Badge | Identity | `gpTDL` status=ok, size=sm<br>`P2yQz` status=ok, size=default<br>`D1d1dC` status=info, size=sm<br>`FD8Cj` status=info, size=default<br>`cYr1P` status=warning, size=sm<br>`xcAGS` status=warning, size=default<br>`U0773c` status=error, size=sm<br>`uDlPW` status=error, size=default<br>`G7BTf6` status=neutral, size=sm<br>`O3L9g` status=neutral, size=default |
| `Y4HkNH` | Status Text | Identity | `JHlHu` status=idle<br>`m69q05` status=working<br>`RYbDa` status=done<br>`DjFSz` status=blocked<br>`Im7JU` status=unknown |
| `ae895` | Agent Icon | Identity | `C8dUQ` kind=claude<br>`IT6uW` kind=codex<br>`oXvi6` kind=generic |
| `xTBxW` | AgentGlyph | Identity | `RaKLs` size=md, status=idle<br>`U1MRd` size=md, status=working<br>`coKTG` size=md, status=done<br>`JWEM0` size=md, status=blocked<br>`J3Dp1` size=md, status=unknown<br>`Tcty0` size=sm, status=idle<br>`jNPo3` size=sm, status=working<br>`qpZ94` size=sm, status=done<br>`mtuid` size=sm, status=blocked<br>`C8DO9` size=sm, status=unknown |
| `DW6aa` | Agent Status Badge | Identity | `FhHV1` status=working<br>`y29tMY` status=blocked<br>`Yrq8z` status=done<br>`Z7YAO` status=idle<br>`j65yup` status=unknown |
| `pQCaL` | AgentGlyph · md | Identity | — |
| `cyPtS` | AgentGlyph · sm | Identity | — |
| `qFaAN` | Tab | Navigation | `WAF3x` state=active, hover=rest<br>`wwCrr` state=inactive, hover=rest<br>`PX3Sc` state=active, hover=hover<br>`K5csw` state=inactive, hover=hover |
| `gPOdF` | Panel Tab | Navigation | `roFFx` state=active, hover=rest<br>`M8z1C9` state=inactive, hover=rest<br>`rIVoG` state=active, hover=hover<br>`N9Lv8` state=inactive, hover=hover |
| `lQR6N` | Tab Icon | Navigation | `h60OJi` kind=terminal, panes=single<br>`I4gYkn` kind=terminal, panes=double<br>`A9f6e` kind=terminal, panes=triple<br>`Dzgmn` kind=agent, panes=single<br>`ssqSk` kind=agent, panes=double<br>`Kr4xK` kind=agent, panes=triple |
| `Mesd1` | Breadcrumb | Navigation | — |
| `oXyGA` | Panel Tab Bar | Navigation | — |
| `QNJRq` | Workspace Header | Navigation | — |
| `KGigE` | Workspace Row | Lists and shelves | `ujBJW` state=default, inset=flat<br>`r9ttc` state=default, inset=folder<br>`paRcF` state=hover, inset=flat<br>`F4vIG` state=hover, inset=folder<br>`uGgRo` state=active, inset=flat<br>`q4pUGd` state=active, inset=folder |
| `upFke` | Machine Folder Header | Lists and shelves | `TfaSM` status=online, collapsed=false<br>`Blk5R` status=online, collapsed=true<br>`TPnae` status=offline, collapsed=false<br>`BR11G` status=offline, collapsed=true |
| `WSxli` | Agent Row | Lists and shelves | `Mre9G` state=default<br>`JNGR0` state=hover<br>`a9anlI` state=active |
| `fs2Wu` | Shelf Header | Lists and shelves | `B7wz7` tone=muted, expanded=true<br>`UI81O` tone=muted, expanded=false<br>`Vhfyh` tone=attention, expanded=true<br>`ZCIgI` tone=attention, expanded=false |
| `ESIWs` | Sidebar Header | Lists and shelves | `ejsqF` platform=macos-windowed<br>`Q5WZp6` platform=macos-fullscreen, reveal=hidden<br>`tEm92` platform=macos-fullscreen, reveal=hover<br>`D71fV` platform=windows-wco<br>`kgoP6` platform=windows-fullscreen, reveal=hidden<br>`VnYV0` platform=windows-fullscreen, reveal=hover |
| `pUQkZ` | Sidebar Search Row | Lists and shelves | `p51uk` state=empty<br>`WV9TY` state=filled<br>`Hd8x8` state=focus |
| `l82vJ1` | Agents Dock | Lists and shelves | `k9sWa` state=full<br>`ofJuy` state=attention<br>`Drf8K` state=working |
| `r7BCX` | Sidebar Footer | Lists and shelves | — |
| `g9rctj` | Workspace Sidebar | Lists and shelves | — |
| `pQi4d` | Workspace Sidebar · Multi-machine | Lists and shelves | — |
| `Wf65n` | Workspace Sidebar · Search | Lists and shelves | — |
| `Q4slM` | Pane | Panes and canvas | `J9Fbf` focus=focused<br>`Q3EYG` focus=unfocused<br>`jGPiG` focus=hover |
| `Q9w4i` | Pane Controls | Panes and canvas | — |
| `VkInI` | Pane Grid | Panes and canvas | `LwkAH` layout=single<br>`yunMG` layout=split-right<br>`ajDLi` layout=split-down<br>`WSgXK` layout=three<br>`GE7sC` layout=zoomed |
| `E4vnOh` | Canvas · Connecting | Panes and canvas | — |
| `NE7Mo` | Canvas · Loading | Panes and canvas | — |
| `f7u4Yw` | Canvas · Stale | Panes and canvas | — |
| `wzc71` | Canvas · Disabled | Panes and canvas | — |
| `U9Fopu` | Canvas · Error | Panes and canvas | — |
| `bDP6H` | Canvas · No workspaces | Panes and canvas | — |
| `o6MfXy` | Canvas · No panes | Panes and canvas | — |
| `VuvfQ` | Traffic Lights | OS chrome | `VpGk3` state=active<br>`nHZcR` state=inactive |
| `wcOq9` | Caption Buttons | OS chrome | `u0OVhP` state=windowed<br>`shO9k` state=maximized |
| `s54V8w` | System Menu Item | OS chrome | `mftCP` state=default<br>`aILUw` state=highlighted<br>`JaPp3` state=disabled |
| `T5Iqn` | System Menu | OS chrome | `oXjSm` menu=app<br>`BJ8BJ` menu=file<br>`FWaaK` menu=edit<br>`W1L6zg` menu=view<br>`w0z40l` menu=window<br>`l9KqlC` menu=help |
| `IAByr` | System Menu Bar | OS chrome | `Rz10U` open=none<br>`NJFzl` open=app<br>`bjSb8` open=file<br>`U1cQr` open=edit<br>`dPzct` open=view<br>`Hvofr` open=window<br>`KmJ4E` open=help |
| `m3Il7J` | Windows Menu Bar (Alt) | OS chrome | — |
| `l2fYy` | Windows Taskbar | OS chrome | — |
| `L7zyv` | Command Item | Menus and overlays | `SNCGQ` state=default, trailing=none<br>`ekade` state=default, trailing=shortcut<br>`xtWRL` state=default, trailing=drill-in<br>`II9Zi` state=highlighted, trailing=none<br>`fcqPg` state=highlighted, trailing=shortcut<br>`oVeZC` state=highlighted, trailing=drill-in |
| `yHkZz` | Command Palette | Menus and overlays | `PDomE` state=default<br>`iY5Ru` state=query<br>`LrR8O` state=empty |
| `NVin4` | Context Menu Item | Menus and overlays | `TeGfa` state=rest<br>`DjB75` state=highlighted<br>`j0rqH` state=disabled<br>`o22bB` state=destructive |
| `caKhI` | Tooltip | Menus and overlays | — |
| `HC7QF` | Machine Context Menu | Menus and overlays | — |
| `Sno6l` | Workspace Context Menu | Menus and overlays | — |
| `mN2PG` | Tab Context Menu | Menus and overlays | — |
| `ijNkL` | Pane Context Menu | Menus and overlays | — |
| `sokjy` | Agent Hover Card | Menus and overlays | — |
| `h9AjQ` | Machine Row · Menu open | Menus and overlays | — |
| `R4K01` | Pane Context Card | Menus and overlays | — |
| `kQF1X` | Alert | Feedback | `T1qxTg` variant=error<br>`nM8op` variant=warning<br>`gY6zS` variant=info<br>`ZNWoz` variant=success |
| `F3SyQ` | Toast | Feedback | `w8mwcY` type=attention-blocked<br>`VjgpD` type=attention-done<br>`mSLVc` type=warning<br>`o5wJn` type=success<br>`j2wR5D` type=info<br>`meNRF` type=error |
| `ofgIW` | Surface Empty | Feedback | — |
| `tUMGX` | Empty · compact | Feedback | — |
| `aiOPH` | Toast Viewport · Expanded | Feedback | — |
| `hu2Do` | Toast Viewport · Collapsed | Feedback | — |
| `FHl55` | Dialog Footer | Dialogs | `XVsYp` confirm=default<br>`BfUo5` confirm=destructive |
| `xHNsN` | Dialog Header | Dialogs | — |
| `LJBnw` | Dialog · Add machine | Dialogs | — |
| `BcyQI` | Dialog · Add machine · Error | Dialogs | — |
| `duTKS` | Dialog · Rename machine | Dialogs | — |
| `sDw3R` | Dialog · Remove machine | Dialogs | — |
| `J3UoT` | Dialog · Prompt agent | Dialogs | — |
| `q3mCO` | Dialog · Send text | Dialogs | — |
| `urkvS` | Dialog · Close workspace | Dialogs | — |
| `qLI0y` | File Row | Right panel data | `gX2nn` state=default, action=stage<br>`eV39s` state=default, action=unstage<br>`r3A6DI` state=default, action=none<br>`EmNCa` state=hover, action=stage<br>`q9oVuW` state=hover, action=unstage<br>`Zfouu` state=hover, action=none<br>`KyJ0m` state=selected, action=stage<br>`IEcWh` state=selected, action=unstage<br>`UKHhg` state=selected, action=none |
| `ahr0R` | Thread Details | Right panel data | `kSzKl` density=full<br>`r3zOvf` density=compact<br>`CTGL7` density=essential |
| `nSuoT` | Worktree Row | Right panel data | — |
| `CiuQy` | Details Field | Right panel data | — |
| `zGpFe` | Right Panel · Source Control | Right panel data | — |
| `Y4kEX5` | Right Panel · Source Control · Clean | Right panel data | — |
| `HTwOL` | Right Panel · Agent details | Right panel data | — |
| `wRF4T` | Right Panel · Worktrees | Right panel data | — |
| `ZUbBo` | Right Panel · Add surface | Right panel data | — |
| `ZPi91` | Settings Nav Item | Settings | `A7Eop` state=default<br>`tmBtw` state=active |
| `ytBss` | Settings Row | Settings | `SnXWK` control=switch-on<br>`aENdV` control=switch-off<br>`vzwoR` control=select<br>`E1lasV` control=input<br>`CKfGt` control=button<br>`yj90I` control=value<br>`pi1PI` control=badge<br>`LbvWE` control=machine |
| `JkqSr` | Theme Tile | Settings | `rSkBG` mode=system, selected=true<br>`PSavj` mode=system, selected=false<br>`w0k6A` mode=light, selected=true<br>`fcHTC` mode=light, selected=false<br>`XBmOw` mode=dark, selected=true<br>`v1rvNz` mode=dark, selected=false |
| `Fn2dM` | Settings Content Header | Settings | — |
| `A61AeL` | Settings Section Header | Settings | — |
| `ESAZ4` | Settings Nav · Default | Settings | — |
| `dbxRs` | Settings Nav · Search | Settings | — |
| `MOHJ2` | Settings Nav · Empty | Settings | — |
| `zVf1F` | Settings · General | Settings | — |
| `Bu2MQ` | Settings · Appearance | Settings | — |
| `R6oW2s` | Settings · Connections | Settings | — |
| `HXZfC` | Settings · Terminal | Settings | — |
| `kcOBQ` | Settings · Diagnostics | Settings | — |
| `w1qQS` | Settings · About | Settings | — |

## 製品機能と移植状況

[製品機能台帳](../capabilities.json) の72件を列挙する。うち2件は herdr の責務として適用外。製品機能台帳のシナリオ欄は再利用する検証の入口で、Web/GPUI 専用の経路も含む。CPUI 移植欄は既存の [移植台帳](../ledger/port.json) の状態。44件すべての現行比較状態は `pending` で、実製品の Pen 受入はフレーム・状態ごとに別途必要。未対応行の経路は調査起点を示す。

| 機能 ID | 対象層 / 依存 | 製品実装の所在・調査起点 | シナリオ | CPUI 移植台帳 |
| --- | --- | --- | --- | --- |
| `protocol.codec` | L0/L1d | `crates/protocol-codec; crates/herdr-bridge` | `shared/protocol.test.ts`<br>`server/client/link.test.ts`<br>`shared/protocolWasm.test.ts` | 対応行なし |
| `protocol.attach-codec` | L0/L1d | `crates/protocol-codec; crates/herdr-bridge` | `server/client/link.test.ts` | 対応行なし |
| `bridge.connect` | L0/L5 | `crates/ui-cpui/src/host/bridge.rs; crates/herdr-bridge` | `server/bridge/guard.test.ts` | 対応行なし |
| `bridge.snapshot-stream` | L0/L5 | `crates/ui-cpui/src/host/bridge.rs; crates/herdr-bridge` | `server/herdr/client.test.ts` | 対応行なし |
| `bridge.reconnect-draft` | L0/L5 | `crates/ui-cpui/src/host/bridge.rs; crates/herdr-bridge` | `docs/design/conformance/verification.md` | 対応行なし |
| `bridge.machines` | L1d/L5 | `crates/ui-cpui/src/host/bridge.rs; crates/herdr-bridge` | `server/machine/registry.test.ts`<br>`server/machine/manager.test.ts` | 対応行なし |
| `bridge.ssh-transport` | L1d/L5 | `crates/ui-cpui/src/host/bridge.rs; crates/herdr-bridge` | `server/machine/manager.test.ts` | 両方向の実 SSH で snapshot、PTY 入出力、再 attach 後の shell PID・履歴維持を確認。Windows→macOS は Git for Windows 付属 SSH で成立し、同じ隔離環境の Windows 標準 OpenSSH では基礎の標準入出力試験がタイムアウト。通常起動の SSH 解決と提示ウィンドウからの機器選択は未受入。 |
| `bridge.plugin-boundary` | L0/L5 | `crates/herdr-bridge; crates/ui-cpui/src/host/bridge.rs` | `server/plugins/host.test.ts`<br>`server/machine/registry.test.ts`<br>`shared/protocol.test.ts`<br>`src/shell/plugins/code/projectScripts.test.ts` | 対応行なし |
| `workspace.ops` | L1b/L5 | `crates/ui-cpui/src/chrome/sidebar.rs; crates/ui-cpui/src/host/bridge.rs` | `src/lib/model/workspace.test.ts` | 対応行なし |
| `tab.ops` | L1b/L5 | `crates/ui-cpui/src/chrome/shell.rs; crates/ui-cpui/src/host/bridge.rs` | `src/lib/list/reorder.test.ts`<br>`docs/design/conformance/verification.md` | 対応行なし |
| `pane.ops` | L1b/L1d/L5 | `crates/ui-cpui/src/chrome/shell.rs; crates/ui-cpui/src/host/bridge.rs` | `src/lib/pane/order.test.ts`<br>`src/lib/list/reorder.test.ts` | 対応行なし |
| `pane.message` | L1b/L1d/L5 | `crates/ui-cpui/src/chrome/shell.rs; crates/ui-cpui/src/host/bridge.rs` | `docs/design/conformance/verification.md` | 対応行なし |
| `pane.links` | L1b/L1d/L5 | `crates/ui-cpui/src/chrome/shell.rs; crates/ui-cpui/src/host/bridge.rs` | `shared/protocol.test.ts`<br>`crates/herdr-ui/tests/pane/terminal.rs`<br>`crates/ui-cpui/tests/terminal_live.rs` | 対応行なし |
| `pane.process-info` | L1b/L1d/L5 | `crates/ui-cpui/src/chrome/shell.rs; crates/ui-cpui/src/host/bridge.rs` | `src/components/dialogs/PaneDetailsDialog.tsx` | 対応行なし |
| `worktree.ops` | L4/L5 | `crates/ui-cpui/src/chrome/right_panel.rs` | `src/shell/git/worktrees.test.ts` | 対応行なし |
| `agent.ops` | L1b/L5 | `crates/ui-cpui/src/chrome/sidebar.rs; crates/state-projections` | `src/shell/agents/logic.test.ts` | 対応行なし |
| `agent.projection` | L1b/L5 | `crates/ui-cpui/src/chrome/sidebar.rs; crates/state-projections` | `src/shell/agents/logic.test.ts`<br>`src/lib/model/workspace.test.ts`<br>`src/shell/bridge/view.test.ts`<br>`harness/scenarios/projection/` | 対応行なし |
| `inbox.organize` | L1b/L5 | `crates/ui-cpui/src/plugins/agent/inbox.rs` | `src/shell/agents/logic.test.ts` | `ported` |
| `attention.notices` | L1b/L5 | `crates/ui-cpui/src/components/feedback/notice_toasts.rs`<br>`crates/ui-cpui/src/components/feedback/toast.rs`<br>`crates/state-projections/src/notices.rs` | `src/shell/notifications/attention.test.ts` | `ported` |
| `git.surface` | L4/L5 | `crates/ui-cpui/src/plugins/code/git.rs`<br>`crates/ui-cpui/src/components/surfaces/code/git.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/code/git.test.ts`<br>`server/plugins/host.test.ts` | `ported` |
| `projects.registry` | L4/L5 | `crates/ui-cpui/src/plugins/code/projects.rs`<br>`crates/ui-cpui/src/components/surfaces/code/projects.rs`<br>`crates/ui-cpui/src/components/fields/input.rs` | `src/shell/plugins/code/projects.test.ts` | `ported` |
| `projects.scripts` | L4/L5 | `crates/ui-cpui/src/plugins/code/project_scripts.rs`<br>`crates/ui-cpui/src/components/surfaces/code/project_scripts_surface.rs`<br>`crates/ui-cpui/src/components/layout/surface.rs` | `src/shell/plugins/code/projectScripts.test.ts` | `ported` |
| `checkpoints.surface` | L4/L5 | `crates/ui-cpui/src/plugins/activity/checkpoints.rs`<br>`crates/ui-cpui/src/components/surfaces/activity/checkpoints.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/activity/checkpoints.test.ts` | `ported` |
| `automations.surface` | L4/L5 | `crates/ui-cpui/src/plugins/activity/automations.rs`<br>`crates/ui-cpui/src/components/surfaces/activity/automations.rs`<br>`crates/ui-cpui/src/components/actions/button.rs` | `src/shell/plugins/activity/automations.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `conversations.surface` | L4/L5 | `crates/ui-cpui/src/plugins/agent/conversations.rs`<br>`crates/ui-cpui/src/components/surfaces/agent/conversations.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/agent/conversations.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `usage.surface` | L4/L5 | `crates/ui-cpui/src/components/surfaces/platform/usage.rs`<br>`crates/ui-cpui/src/plugins/platform/usage.rs`<br>`crates/ui-cpui/src/components/layout/surface.rs` | `src/shell/plugins/platform/usage.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `artifacts.surface` | L4/L5 | `crates/ui-cpui/src/plugins/activity/artifacts.rs`<br>`crates/ui-cpui/src/components/surfaces/activity/artifacts.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/activity/artifacts.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `handoffs.surface` | L4/L5 | `crates/ui-cpui/src/plugins/agent/handoffs.rs`<br>`crates/ui-cpui/src/components/surfaces/agent/handoffs.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/agent/handoffs.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `controls.surface` | L4/L5 | `crates/ui-cpui/src/plugins/agent/controls.rs`<br>`crates/ui-cpui/src/components/surfaces/agent/controls.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/agent/controls.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `textgen.surface` | L4/L5 | `crates/ui-cpui/src/plugins/platform/textgen.rs`<br>`crates/ui-cpui/src/components/surfaces/platform/textgen.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/platform/textgen.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `secrets.surface` | L4/L5 | `crates/ui-cpui/src/plugins/platform/secrets.rs`<br>`crates/ui-cpui/src/components/surfaces/platform/secrets.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/platform/secrets.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `machines.surface` | L4/L5 | `crates/ui-cpui/src/plugins/platform/machines.rs`<br>`crates/ui-cpui/src/components/surfaces/platform/machines.rs` | `src/shell/plugins/platform/machines.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `mcp.surface` | L4/L5 | `crates/ui-cpui/src/plugins/platform/mcp.rs`<br>`crates/ui-cpui/src/components/surfaces/platform/mcp.rs` | `src/shell/plugins/platform/mcp.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |
| `terminal.engine` | L1c/L1d | `crates/ui-cpui/src/host/terminal.rs; crates/terminal-core` | `shared/ghostty/engine.test.ts`<br>`src/lib/ghostty/session.test.ts` | 対応行なし |
| `terminal.scene` | L1c/L1d | `crates/ui-cpui/src/terminal/painter.rs`<br>`crates/ui-cpui/src/terminal/style.rs`<br>`crates/ui-cpui/src/terminal/metrics.rs` | `src/lib/ghostty/canvas/scene.ts`<br>`crates/terminal-render/tests/scene.rs`<br>`harness/scenarios/terminal/scene/render.json`<br>`harness/scenarios/terminal/selection/scene-fx.json` | `ported` |
| `terminal.input` | L1c/L1d | `crates/ui-cpui/src/terminal/input.rs` | `src/lib/ghostty/input/policy.test.ts`<br>`src/lib/ghostty/input/keys.test.ts`<br>`crates/terminal-input/tests.rs`<br>`harness/scenarios/terminal/input-policy.json`<br>`src/lib/ghostty/input/vt/wasm.test.ts` | `ported` |
| `terminal.surface` | L1c/L1d | `crates/ui-cpui/src/terminal/surface.rs`<br>`crates/ui-cpui/src/terminal/canvas.rs` | `src/lib/ghostty/canvas/surfaceCore.ts`<br>`src/lib/ghostty/canvas/surfaceCore.test.ts`<br>`crates/terminal-surface/tests.rs`<br>`harness/scenarios/terminal/surface.json`<br>`harness/scenarios/terminal/surface-fresh.json`<br>`harness/scenarios/terminal/selection/surface-fx.json` | `ported` |
| `terminal.attach` | L1c/L1d | `crates/ui-cpui/src/terminal/attach.rs`<br>`crates/ui-cpui/src/terminal/surface.rs` | `server/client/link.test.ts`<br>`src/lib/ghostty/session.test.ts`<br>`harness/scenarios/bridge/`<br>`src/lib/desktop/activity.test.ts` | `ported` |
| `terminal.render` | L1c/L1d | `crates/ui-cpui/src/terminal/painter.rs`<br>`crates/ui-cpui/src/terminal/canvas.rs`<br>`crates/ui-cpui/src/terminal/images.rs` | `src/lib/ghostty/session.test.ts`<br>`shared/ghostty/engine.test.ts` | `ported` |
| `terminal.input-keys` | L1c/L1d | `crates/ui-cpui/src/terminal/input.rs`<br>`crates/ui-cpui/src/terminal/surface.rs` | `src/lib/ghostty/session.test.ts`<br>`src/lib/ghostty/input/keys.test.ts`<br>`src/lib/ghostty/input/policy.test.ts` | `ported` |
| `terminal.input-ime` | L1c/L1d | `crates/ui-cpui/src/terminal/surface.rs`<br>`crates/ui-cpui/src/terminal/attach.rs`<br>`crates/ui-cpui/src/host/terminal.rs` | `src/lib/ghostty/input/policy.test.ts`<br>`scripts/verify2/terminal-input.ts`<br>`docs/design/conformance/verification.md` | `ported` |
| `terminal.mouse` | L1c/L1d | `crates/ui-cpui/src/terminal/input.rs`<br>`crates/ui-cpui/src/terminal/surface.rs`<br>`crates/ui-cpui/src/terminal/attach.rs` | `src/lib/ghostty/session.test.ts`<br>`src/lib/ghostty/input/policy.test.ts`<br>`server/client/link.test.ts` | `ported` |
| `terminal.focus-report` | L1c/L1d | `crates/ui-cpui/src/terminal/surface.rs` | `src/lib/ghostty/input/policy.test.ts` | `ported` |
| `terminal.clipboard` | L1c/L1d | `crates/ui-cpui/src/terminal/surface.rs`<br>`crates/ui-cpui/src/terminal/attach.rs` | `src/lib/ghostty/session.test.ts` | `ported` |
| `terminal.resize-authority` | L1c/L1d | `crates/ui-cpui/src/terminal/attach.rs`<br>`crates/ui-cpui/src/terminal/surface.rs` | `docs/adr/ADR-0010.md`<br>`issue:214` | `ported` |
| `terminal.mirror` | L1c/L1d | `crates/ui-cpui/src/host/terminal.rs; crates/terminal-core` | `AGENTS.md` | `not-started` |
| `terminal.scheduling` | L1c/L1d | `crates/ui-cpui/src/terminal/surface.rs`<br>`crates/ui-cpui/src/terminal/attach.rs`<br>`crates/ui-cpui/src/terminal/canvas.rs` | `scripts/bench/perf-terminal.ts`<br>`issue:213` | `ported` |
| `ui.sidebar` | L1b/L1c/L3 | `crates/ui-cpui/src/components/nav/workspace_sidebar.rs`<br>`crates/ui-cpui/src/components/feedback/agent_status.rs`<br>`crates/ui-cpui/src/components/actions/show_more.rs` | `docs/design/conformance/verification.md`<br>`scripts/evidence/capture.ts` | `ported` |
| `ui.tabstrip` | L1b/L1c/L3 | `crates/ui-cpui/src/components/nav/tab_strip.rs` | `docs/design/conformance/verification.md`<br>`src/lib/list/reorder.test.ts` | `ported` |
| `ui.panegrid` | L1b/L1c/L3 | `crates/ui-cpui/src/components/layout/pane_grid.rs`<br>`crates/state-projections/src/lib.rs` | `src/lib/pane/order.test.ts`<br>`src/lib/list/reorder.test.ts`<br>`src/lib/pane/canvas.test.ts`<br>`crates/state-projections/tests/canvas.rs`<br>`harness/scenarios/projection/canvas.json`<br>`docs/design/conformance/verification.md` | `ported` |
| `ui.command-palette` | L1b/L1c/L3 | `crates/ui-cpui/src/components/overlays/command_menu.rs` | `src/shell/nav/goto.test.ts` | `ported` |
| `ui.dialogs` | L1b/L1c/L3 | `crates/ui-cpui/src/components/overlays/dialogs.rs`<br>`crates/ui-cpui/src/components/layout/theme_tiles.rs` | `docs/design/conformance/verification.md` | `ported` |
| `ui.theme-tokens` | L1b/L1c/L3 | `crates/ui-cpui/src/theme/tokens.rs` | `src/lib/prefs/settings.test.ts`<br>`docs/design/conformance/verification.md` | `ported` |
| `ui.shortcuts` | L1b/L1c/L3 | `crates/ui-cpui/src/chrome/shortcuts.rs` | `src/lib/ghostty/input/policy.test.ts` | `ported` |
| `ui.motion-a11y` | L1b/L1c/L3 | `crates/ui-cpui/src/theme/motion_a11y.rs` | `docs/design/conformance/verification.md` | `ported` |
| `ui.icons` | L1b/L1c/L3 | `crates/ui-cpui/src/chrome; crates/ui-cpui/src/components` | `docs/design/conformance/verification.md` | `ported` |
| `os.window-chrome` | L1a/L1c | `crates/ui-cpui/src/chrome/window_state.rs` | `docs/design/conformance/verification.md` | `ported` |
| `os.native-theme` | L1a/L1c | `crates/ui-cpui/src/bin/hoxay-cpui.rs; vendor/cpui/src/platform` | `server/ghostty/theme.test.ts` | 対応行なし |
| `os.diagnostics` | L1a/L1c | `crates/ui-cpui/src/bin/hoxay-cpui.rs; vendor/cpui/src/platform` | 要ケース定義 | 対応行なし |
| `os.app-lifecycle` | L1a/L1c | `crates/ui-cpui/src/bin/hoxay-cpui.rs; vendor/cpui/src/platform` | `docs/development.md` | 対応行なし |
| `settings.general` | L4/L5 | `crates/ui-cpui/src/chrome/settings.rs`<br>`crates/ui-cpui/src/components/overlays/settings_modal.rs` | `src/lib/prefs/settings.test.ts` | `ported` |
| `settings.terminal` | L4/L5 | `crates/ui-cpui/src/chrome/settings.rs`<br>`crates/ui-cpui/src/components/overlays/settings_modal.rs` | `src/lib/prefs/settings.test.ts`<br>`src/lib/clipboard/selection.test.ts`<br>`src/lib/ghostty/canvas/surfaceCore.test.ts` | `ported` |
| `settings.launch-login` | L4/L5 | `crates/ui-cpui/src/chrome/settings.rs`<br>`crates/ui-cpui/src/components/overlays/settings_modal.rs` | 要ケース定義 | `ported` |
| `dist.packaging` | L5 | `scripts/build/native.ts; scripts/verify` | `issue:146` | 対応行なし |
| `dist.pc-setup` | L5 | `scripts/build/native.ts; scripts/verify` | `docs/development.md`<br>`issue:146` | 対応行なし |
| `planned.issues-pr` | L4/L5 | `crates/ui-cpui/src/components/surfaces/code/git.rs` | 要ケース定義 | 対応行なし |
| `planned.usage` | L4/L5 | `crates/ui-cpui/src/components/surfaces/platform/usage.rs` | 要ケース定義 | 対応行なし |
| `planned.agent-details` | L4/L5 | `crates/ui-cpui/src/chrome/right_panel.rs` | `src/shell/panels/rightPanelStore.test.ts` | 対応行なし |
| `excluded.thread-lifecycle` | 適用外 | herdr が所有 | — | ADR の製品境界 |
| `excluded.provider-execution` | 適用外 | herdr が所有 | — | ADR の製品境界 |
| `ui.goto-picker` | L1b/L1c/L3 | `crates/ui-cpui/src/components/goto/picker.rs` | `src/shell/nav/goto.test.ts`<br>`crates/state-projections/tests/goto.rs`<br>`harness/scenarios/projection/goto.json`<br>`harness/ui/scenarios/shell/goto/picker.json` | `ported` |
| `sessions.surface` | L4/L5 | `crates/ui-cpui/src/plugins/agent/sessions.rs`<br>`crates/ui-cpui/src/components/surfaces/agent/sessions.rs`<br>`crates/ui-cpui/src/components/mod.rs` | `src/shell/plugins/agent/sessions.test.ts`<br>`src/shell/panels/rightPanelStore.test.ts` | `ported` |

## Pen にフルフレームがない製品検証

| 契約 | 用いる既存証跡・担当 | 統合候補に必要な証跡 |
| --- | --- | --- |
| #640/#1250 の実作業 | [製品検証シナリオ](../../design/conformance/verification.md)、[#1250](https://github.com/rebuildup/hoxay/issues/1250) | windowed/maximized/fullscreen、明暗、狭幅、scroll、drag、reorder、hover/focus、keyboard、OS クリップボード、通常のデータ・空・異常・リカバリを合意した適用範囲で両 OS 実測。 |
| herdr、PTY、plugin、設定の契約 | [契約一覧](../contracts/migration.status.json)、#938/#1006 | 実 PTY attach/mirror/input/IME/resize、RPC、失敗後の再試行、plugin capability/read/mutation、設定・ウィンドウ状態の再起動後復元。herdr の生存と入力非干渉、後片付け。 |
| 性能・回収・復旧 | [公開候補 R5](https://github.com/rebuildup/hoxay/issues/1081)、[Windows W5](https://github.com/rebuildup/hoxay/issues/1202)、#938 | 両 OS の隔離実 PTY で強制終了後の履歴復旧を確認。候補のオフスクリーン 1440×900 @2×・30秒負荷で、全フレーム P95 は macOS 3ペイン 14.31 ms / 6ペイン 13.26 ms、Windows 3ペイン 32.30 ms / 6ペイン 36.35 ms。Windows の同条件では 60 Hz の1フレーム枠を超過。ワークスペース削除後のマウント保持を検出し、修正 `7b629206` の短時間再現を両 OS の3・6ペインで行い、閉じたマウントの残留0件を確認。管理導入版の spawn→operable 5秒、提示中の操作応答・フレーム、CPU・メモリと複数負荷を同一 SHA で計測する。 |
| 管理導入と更新 | [distribution 契約](../contracts/distribution.md)、#1007/#1081/#1202 | Windows は pc-setup の通常スクリプトを隔離領域で実行し、`b5b53231` から `c4e03845` への更新、選択先とショートカットの照合、不正 ref の拒否、設定目印の維持、旧 EXE・DLL の同一ハッシュへの復帰を確認。macOS は `b33f1977` を初期配置し、通常の更新スクリプトで `c4e03845` をビルド・配置。署名、更新拒否後の選択維持、旧版への復帰と現候補への再切り替えを照合。macOS の Launch Services 登録と両 OS の提示中ウィンドウ起動の証跡が残る。release→main は明示承認を要する。 |

Windows の高 DPI 描画の切り分けでは、候補 `c4e03845` の隔離実 PTY 6ペインを 1440×900 のオフスクリーンで12秒間負荷計測した。全フレーム P95 は @1× で 12.47 ms、@2× で 36.13 ms。@2× で端末を描いたフレームの描画コールバック P95 は 31.14 ms、描画前の処理は 3.51 ms。独立に集計した各区間の P95 は加算できない。

字形合成の AVX2 試作はピクセル一致を確認したが、@2× の全フレーム P95 が 37.89 ms となったため不採用。自動設定と1スレッド固定を交互に2回ずつ測った @2× の P95 は、自動で 35.63 / 36.92 ms、固定で 37.66 / 38.66 ms。固定で CPU 使用量は減り、60 Hz の予定枠の欠落は自動の 426 / 434 回から固定の 463 / 463 回に増えた。実ウィンドウの提示と操作応答は未測定。生データ・計測差分・隔離試験の回収記録を含む証跡マニフェスト SHA-256 は `76f20ce2e90e89fa290f9338f76a29d47c3352eb930724fde4dd1973ea84c1fd`。[Windows CPU #1234](https://github.com/rebuildup/hoxay/issues/1234)・[端末の全シーン再描画 #1236](https://github.com/rebuildup/hoxay/issues/1236)

Windows の同じ候補・表示条件で、6ペインすべてに内容を保持し、出力するペイン数を1・6・1・6と切り替えて各12秒測定した。1ペイン出力時の全フレーム P95 は 9.22 / 8.62 ms、60 Hz の予定枠の欠落は両試行とも0回。出力しない5ペインの受信は0件で、端末を描いたフレームには6ペイン分の描画コールバックが呼ばれた。6ペイン出力時の P95 は 36.35 / 36.50 ms、予定枠の欠落は437 / 443回。描画コールバック数の P95 は1ペイン出力時の6回から6ペイン出力時の18回に増えた。宣言上の更新領域の中央値はそれぞれ16.57%と64.88%。コールバック数はフレームバッファへの書き込み範囲を表さない。

macOS の独立した CPUI 合成試験では、変更なしのカスタム要素にも差分描画のコールバックが届き、DPR 1・1.25・2と1・3バッファの24ステップで全体再描画とピクセルが一致した。Windows の実 PTY 4試行の生データ、事前試行の計測開始条件の修正、合成試験、隔離環境の回収を収めた証跡マニフェスト SHA-256 は `06317236b598543a737534d6fa34061bbda6480bc30cdbe30ed7c2fc5a0bbe6f`。[端末の全シーン再描画 #1236](https://github.com/rebuildup/hoxay/issues/1236)

`e3bb3925` の macOS 管理更新は `c4e03845` から行い、署名と埋め込み SHA、更新拒否後の選択維持、旧 EXE と同一ハッシュへのロールバックを確認した。Windows 11 の隔離管理領域では同じ `e3bb3925` の新規導入とショートカット検証が完了した。導入後の補助スクリプトが既存の隔離プロファイルを再作成しようとして終了したため、配布 ZIP は導入済み EXE・DLL を別経路で採取し、診断出力とアーカイブのハッシュを照合した。両 OS の試験領域は回収済み。

同 SHA の macOS オフスクリーン別ビルドで、隔離実 PTY の基本動作11件、プロセス強制終了後の同一 shell PID・履歴への復帰、1440×900 @2×の30秒負荷を確認した。全フレーム P95 は3ペイン 13.92 ms、6ペイン 13.33 ms。60 Hz の予定枠の欠落は130 / 137回。閉じた端末のマウント残留は両試行とも0件。マニフェスト SHA-256 は `052754b8c3af9fa344ff7c3e89c6e177b67051b86aa29fb03c93d4b8026a1e66`。

Windows 11 x64 でも `e3bb3925` のリリース設定の試験用ビルドで、隔離実 PTY の基本動作11件と、プロセス強制終了後の同一 shell PID・履歴への復帰を確認した。試験プロセスが読み込んだ Ghostty DLL は配布 ZIP と同一ハッシュ。1440×900 @2×の30秒負荷で3ペインは全フレーム P95 32.48 ms、60 Hz の予定枠の欠落748回、6ペインは P95 36.08 ms、欠落1106回。ワークスペース削除後のマウント残留はいずれも0件。以前の `c4e03845` と同じ出力条件で残留は3 / 6件から0 / 0件になり、Windows のフレーム P95 は引き続き16.67 msを超える。試験終了処理の警告に記録された PID と復旧試験の各 PID は、隔離領域の削除前に消滅を確認した。Windows 実 PTY の証跡マニフェスト SHA-256 は `0ce095e5d0555c6c659795409e66dceb51636322e41d9e03d030e8db10116005`。両 OS の提示中の操作と性能、通常導入から操作可能までの Windows W5 計測、独立スコープ承認は残る。[端末の全シーン再描画 #1236](https://github.com/rebuildup/hoxay/issues/1236)

### 端末の更新帯描画の試験

[#1238](https://github.com/rebuildup/hoxay/pull/1238) の `a0b23a43` を再利用し、配布候補系列と調停した試験版 `0e8d5099d83f2f3d4b4b1b365fb9af126fbd3e98` を作成した。同じ位置でカスタム要素を差し替えると旧ピクセルが2,304件残る問題と、初めて変更した端末行が同じフレームに表示されない問題を再現した。同じ要素の内容更新にだけ帯を適用し、端末が今回確定した行を同じフレームで申告するよう修正した。字形のはみ出しで15ピクセルが更新されなかったケースも修正し、アクセント付き斜体・日文・絵文字・ANSI 装飾・行消去・カーソルの7ステップを倍率1・1.25・2、1・3バッファで全体再描画と照合した。macOS の関連テスト468件と Windows の描画・ポインター回帰13件が通過した。

| OS | 1440×900 @2×・30秒 | `e3bb3925` 全フレーム P95 | `0e8d5099` 全フレーム P95 | 60 Hz の予定枠の欠落（旧 → 試験版） |
| --- | --- | --- | --- | --- |
| macOS | 3ペイン | 13.92 ms | 10.65 ms | 130 → 76 |
| macOS | 6ペイン | 13.33 ms | 13.85 ms | 137 → 245 |
| Windows 11 | 3ペイン | 32.48 ms | 20.38 ms | 748 → 664 |
| Windows 11 | 6ペイン | 36.08 ms | 36.15 ms | 1106 → 1088 |

macOS の6ペインを旧・試験版・試験版・旧の順に同条件で追試し、予定枠の欠落は旧版132 / 135回、試験版235 / 240回だった。Windows は3ペインで P95 が改善し、6ペインは36 ms台で、両方とも16.67 msを超えた。試験版の配布候補への採用は保留。両 OS の実 PTY 基本動作11件、強制終了後の同一 shell PID・履歴への復帰、閉じたマウントの残留0件を確認した。実 PTY の隔離環境と所有プロセスは回収済み。証跡マニフェスト SHA-256 は `e091c68d8803448be3b0885609bc3984cf4632045e5ed53592dc8c9d241ebcd8`。最新 release の trusted-base スコープ検査は FAIL。独立スコープ承認、実ウィンドウでの操作・提示中の性能、Windows W5 と正式な層受入が必要。[端末の全シーン再描画 #1236](https://github.com/rebuildup/hoxay/issues/1236)

### 端末の描画命令生成の試験

`ab981980cbde7503cdf1b42882260526cc1c92b3` は `e3bb3925` の端末行を参照して描画命令を作り、フォント別の文字幅を文字列の借用で検索する。文字幅の設定変更後に旧キャッシュで文字の結合が崩れた事例も再現し、設定変更時にキャッシュを消去するようにした。6ペイン・720回のウォーム済み全描画命令生成で、直列化した命令の SHA-256 が一致し、Rust のメモリ確保は2,925,600回から575,520回、再確保は1,040,880回から61,680回になった。

| OS | 1440×900 @2×・30秒 | `e3bb3925` → `ab981980` 全フレーム P95 | 60 Hz の予定枠の欠落（旧 → 試験版） |
| --- | --- | --- | --- |
| macOS | 3ペイン | 13.92 → 12.73 ms | 130 → 35 |
| macOS | 6ペイン | 13.33 → 13.26 ms | 137 → 56 |
| Windows 11 | 3ペイン | 32.48 → 30.84 ms | 748 → 660 |
| Windows 11 | 6ペイン | 36.08 → 34.11 ms | 1106 → 836 |

macOS の6ペイン追試では P95 が旧版12.34–18.29 ms、試験版10.86–11.63 ms。予定枠の欠落は旧版207 / 50回、試験版4 / 54回だった。Windows の6ペインは実行フレーム数が694から964へ増え、1フレーム当たりの CPU 時間が34.90から27.91 msに下がった。Windows の両条件でフレーム P95 は16.67 msを超えた。両 OS で基本動作11件、強制終了後の同一 shell PID と履歴への復帰、閉じたマウントの残留0件と隔離試験の回収を照合した。

最新 release 基準で同じパッチを独立に比較できる `5efa632e247b021193bc92757e01365eaa99c5f7` を作成した。変更は端末描画と回帰テストの2ファイル・13ハンクで、すべて独立レビューの対象。証跡マニフェスト SHA-256 は `904b220fe309386453f3484a9c3396df46eb891df381805934715c4a5378c293`。両 OS の実ウィンドウでの提示性能、Windows W5、独立スコープ承認と正式な層受入が必要。[#1236](https://github.com/rebuildup/hoxay/issues/1236)

### 文字列単位の描画準備の試験

`74cdc73707a50124c7e5930b7d44d43c183c8fc9` は、文字列内の字形で共通のクリップ、物理文字サイズと色の計算をまとめる。macOS の明暗テーマと100・125・200%で、変更前と 7,087,500 ピクセルおよび文字送り位置 558 件が一致した。複合スクリプト、絵文字、固定セル、透明度とクリップを含む。既存の端末・ポインター試験431件が通過。

隔離実 PTY の 1440×900 @2×・30 秒で全フレーム P95 と60 Hzの予定枠欠落を測定した。macOS は試験版・基準版・基準版・試験版の順に再測定し、Windows は同一機の既存基準と比較した。

| OS | ペイン | 基準版 P95 | 試験版 P95 | 予定枠の欠落（基準版 → 試験版） |
| --- | --- | --- | --- | --- |
| macOS | 3 | 11.74–17.37 ms | 12.06–12.56 ms | 19 / 172 → 49 / 28 |
| macOS | 6 | 14.56–16.98 ms | 13.36–15.10 ms | 256 / 105 → 45 / 116 |
| Windows 11 | 3 | 30.84 ms | 31.74 ms | 660 → 639 |
| Windows 11 | 6 | 34.11 ms | 35.19 ms | 836 → 920 |

Windows は両負荷で P95 が増え、6ペインでは予定枠の欠落も836回から920回へ増えた。両条件とも16.67 msを超えた。macOS の P95 は基準版と試験版で範囲が重なった。今回の変更の配布候補への採用は見送った。

両 OS で端末の実 PTY 11項目、強制終了後の同一 shell PID と履歴の復帰、閉じたマウントの残留0件と隔離試験の回収を確認した。

最新 release 基準の独立レビュー用差分は `3caed50e7711b125e1dabb2a8f14053b2060499e`。描画ファイル1件・9ハンクの trusted-base 検査は FAIL。証跡マニフェスト SHA-256 は `41409466d741e844caa726c096d95da426d4616f28162616a5abf00ade6ea938`。両 OS の実ウィンドウでの Pen 比較・操作・提示性能、Windows W5、独立スコープ承認と正式な層受入が残る。[#1236](https://github.com/rebuildup/hoxay/issues/1236)

### 端末フレームの工程別計測

`ab981980` の隔離実 PTY を 1440×900 @2×で計測した。描画スレッドの工程ごとに重複を除いた経過時間を取り、フレームの3分の1を計測なしの対照とした。Windows 11 の6ペインでは端末を描いたフレームで描画器の残りの処理が平均23.64 ms、端末の描画命令準備が平均0.42 ms、端末の描画命令実行が平均2.22 ms、字形の合成と並列処理の待機が合わせて平均1.45 msだった。macOS の細分計測では6ペインの同条件で画像の拡縮と合成が平均3.49 ms、計測対象フレーム全体が平均5.84 msだった。工程別 P95 を足し合わせず、描画を行った同一フレーム集合の平均で比較した。

両 OS で実 PTY 11項目、強制終了後の同一シェルと履歴への復帰、マウントと試験環境の回収を照合した。証跡マニフェスト SHA-256 は `aabfbab054ce208b8d6a7c6708b92b2a2dab18eb3a0f61f87823f8a68802e63f`。Windows の工程分割では背景画像だけの時間を独立計測していない。実ウィンドウの提示性能は別途検証する。[#1236](https://github.com/rebuildup/hoxay/issues/1236)

### 暗テーマの不透明タイルの直接転送

`f864ffee2c9d6580cfb4b27ff6269f18ef77f52d` は、不透明なソースから同じ物理寸法に描く背景タイルを直接転送する。macOS で100・125・150・200・225%と不透明度2条件の全14,985,000ピクセルが一致。200%でのタイル試験の描画中央値は2.03 → 0.27 ms。端末・ポインター回帰431件が通過した。

| OS | ペイン | `ab981980` → `f864ffee` 全フレーム P95 | 60 Hzの予定枠欠落 |
| --- | --- | --- | --- |
| macOS | 3 | 12.73 → 6.40 ms | 35 → 0 |
| macOS | 6 | 13.26 → 4.80 ms | 56 → 0 |
| Windows 11 | 3 | 30.84 → 20.54 ms | 660 → 346 |
| Windows 11 | 6 | 34.11 → 19.05 ms | 836 → 417 |

隔離実 PTY の 1440×900 @2×・30 秒で計測した。macOS の6ペインでは試験版・基準版・基準版・試験版の追試で基準版11.15–11.18 ms、試験版6.42–6.60 ms。Windows の3・6ペインは16.67 msを超えた。両 OS で実 PTY 11項目、強制終了後の同一シェルと履歴への復帰、マウント残留0件、隔離 PTY 環境の回収を確認した。

同一 SHA の macOS arm64 / Windows 11 x64 の配布物を作成。macOS は pc-setup の処理で隔離先に配置して署名を検証し、両 OS で ZIP 展開後の実行ファイルと `--diagnose` の SHA・CPUI 構成を照合した。Windows の Ghostty DLL は試験時に読み込んだ DLL と同一。証跡マニフェスト SHA-256 は `03b690cbab0e0788a23e768f8b37ed9878aeb05d34f8a8f8405e417a944adbcc`。

最新 release 上の独立レビュー用差分 `631c77e555763db79728fc3778c708910e9e30cc` は3ファイル・7ハンクで、trusted-base 検査は FAIL。管理更新・復旧の試験は下記に記録する。実ウィンドウでの Pen 比較・操作・提示性能、Windows W5、独立スコープ承認と正式な層受入が残る。[#1236](https://github.com/rebuildup/hoxay/issues/1236)

### `f864ffee` の管理更新と復旧

macOS arm64 の隔離管理先で pc-setup `cd5394a0` の通常の更新・ロールバックを実行した。旧版 `e3bb3925` は既存の署名済み ZIP から用意し、更新前の実行ファイルのバイト一致を確認。更新先 `f864ffee` はソースから再ビルドし、署名と診断結果を照合した。不正な ref、存在しない SHA、実際にパッケージビルドを失敗させた隔離コミットの3件で選択済み候補と設定を保持し、ロールバックで旧版実行ファイルを更新前と同じ SHA-256 に戻した。更新で生成した実行ファイルと先に作成した ZIP ではソース SHA が一致し、実行ファイルの SHA-256 と Mach-O UUID が異なった。隔離環境を回収した。証跡マニフェスト SHA-256 は `76ec2fd5aee966180737955b162a0f8bee0716b563536e67ad524f22032143ef`。

Windows 11 x64 の隔離管理先でも pc-setup `cd5394a0` の通常のソース更新で `e3bb3925` から `f864ffee` に切り替わり、隔離 Start メニューのショートカットを照合した。不正な ref の拒否後も選択と設定を保持した。存在しない SHA の初回試験は複製処理が制限時間を超過したため、通常更新で生成した EXE と Ghostty DLL をハッシュ照合して別の隔離管理先に復元し、最小の Git リポジトリを使って同じ更新スクリプトが checkout を拒否することを確認した。更新失敗後も候補の EXE・DLL、現在・前回の選択、設定を保持し、通常のロールバックで旧版 EXE・DLL の SHA-256 とショートカットを復元した。隔離領域と所有プロセスを回収した。

両 OS の管理更新と復旧のマニフェスト SHA-256 は `656c565a610fc57035f237a112c254bf888ad43cb1d8ed848c6ca895b784d779`。管理更新で再ビルドした候補はソース SHA が先行 ZIP と一致し、両 OS の実行ファイルと Windows の Ghostty DLL の SHA-256 は異なった。管理更新で生成した両 OS のバイト列を保存した。製品ウィンドウの起動、macOS の Launch Services 登録、Windows W5 は未実施。

Windows の起動診断 `c8565770` は最初の UI フレームまでの測定を `startup_first_frame` として記録する。隔離デスクトップで得たフレーム・起動マークから通常起動時の操作可能状態を推定せず、隔離と stall の両レポートで W5 を `NOT_RUN` と出力する。PowerShell のオフライン回帰で以前の判定を再現し、修正後に構文と両レポートの出力契約を照合した。trusted-base 検査に新しい指摘は0件。証跡マニフェスト SHA-256 は `706f8dd61f1cae434dbf70631aa8256a0c14b61f3460fa982463e58a8c4b9aa2`。[Windows W5](https://github.com/rebuildup/hoxay/issues/1202)

### Pen 比較の独立レビューの紐付け

試験版 `8e34634755c6a2b848f966f921702bc3313c0cef` の Pen 判定器は、独立レビューの記録にレビュアーと比較対象の SHA-256 を要求する。比較対象には候補ビルドの SHA、撮影画像の SHA-256、採取元、参照 Pen フレーム、レビュー済みシナリオ、比較領域と評価軸を含める。従来は独立レビュー済みのフラグだけの記録や、別の画像・ビルド・比較領域に紐付け直した記録を受理した。新しい判定器はこれらを `blocked-review` とし、変更後の比較をレビューした記録なら受理する。レビューの独立性はレビュー記録で確認する。

Bun 1.4.4 で判定とスコープの110テスト、TypeScript 型検査、Pen 18参照の照合が通過した。現行 release `6cc835f7` の trusted-base 検査は既存の345件で FAIL。変更前と比較して新規指摘は0件。証跡マニフェスト SHA-256 は `54b99775d83f891c106369a153470cca6e05975bf4d305fdb76c41403fe7c02e`。両 OS の実画面撮影と正式受入は未実施。

### 端末描画時のフォント解析

`c2566385fb1ac650c9d1d940e0d70fe86fa43973` は、端末の描画命令で、登録済みのフォント種別を使う際に未使用のフォント名を組み立てる処理を省いた。macOS の単体差分試験で解析結果1,296件が一致し、96万回の通常形式の解析で確保は192万回から0回。Windows 11 の製品レンダラーを使ったオフスクリーン比較では、明暗テーマと100・125・150・200・225%で全4,742,780ピクセルが一致した。

Windows 11 の同一機で `f864ffee` と交互に再測定した。隔離した実 PTY の1440×900 @2×・30秒負荷で、各条件と各候補を2回ずつ測定。新旧のテストバイナリは実行前に個別のソース SHA と照合し、同一バイト列の Ghostty DLL を使った。

| ペイン | `f864ffee` の全フレーム P95 | `c2566385` の全フレーム P95 | 60 Hz の予定枠欠落（旧 → 試験版） |
| --- | --- | --- | --- |
| 3 | 16.09 / 16.92 ms | 15.43 / 15.69 ms | 73 / 115 → 28 / 46 |
| 6 | 16.70 / 16.77 ms | 16.47 / 16.35 ms | 120 / 154 → 106 / 88 |

試験版は再測定の4試行とも目標の16.67 ms以内。初回の試験版計測では3・6ペインで14.11 / 15.50 msだった。別途、実 PTY 基本動作11項目と、クライアント強制終了後の同一 shell PID・履歴への復帰を確認した。最初の交互試行では旧版の作業ディレクトリ照合と、非同期マウント回収の判定に失敗した。再測定では各ソースを実行前にチェックアウトし、購読解除後にマウント消滅を最大5秒待った。再測定の8試行とも残留0件で、隔離プロセスと作業領域を回収した。

証跡マニフェスト SHA-256 は `269d39ee5ef59a17217d98fad3680d6627611256d4cbd25068acf8cab6fbf89a`。現行 release 上の独立レビュー用差分 `c8d71b08005684738f9f74103237ece9bc3b804d` は1ファイル・2ハンクで trusted-base 検査 FAIL。本試験の性能・描画はオフスクリーンで測定した。実ウィンドウでの提示・操作性能、Windows W5、独立スコープ承認、正式な層受入が残る。[#1236](https://github.com/rebuildup/hoxay/issues/1236)

### `rQn7x` の実 herdr フィクスチャと統合検証

既存の提示中 macOS キャプチャ `d903e785` を Pen `rQn7x` と確認した。画像 SHA-256 は `99fa7c15c19f06c834f44b77c365f1687f438a179c680f7a1ed014bb365d8299`。既存キャプチャには3ペインがあり、タブは1件、ワークスペースの agent 状態は `Unknown` だった。Pen にある4タブ、状態別の行、Attention の表示を検証するための実データ条件が欠けていた。

`scripts/visual/rqn7x-fixture.py` は隔離した herdr 0.9.5 に通常の RPC で `dev`、`tests`、`git`、`shell` と、左60%・右40%の右列を上下等分した3ペインを用意する。4ワークスペースの working・blocked・done・idle、各行の Git branch・先行・遅延・変更件数、フォーカスも照合した。macOS の Unix ソケットと Windows 11 の名前付きパイプで各2回再現し、撮影側のスナップショット検査でも全4件を読めることと、隔離環境の回収を確認した。端末デモの全文と棚全件の組み合わせは実ウィンドウの比較ケースで別途扱う。

ローカル統合候補 `e856c86c6972ecad0ef41538b989927df6314e09` は製品側 `c2566385` に、Pen の判定器・Windows の診断とこのフィクスチャを含む検証系列 `85c415e6` を統合した。製品ファイルは `c2566385` と一致し、統合 SHA で判定およびスコープ110テスト、Pen 18参照を照合した。最新 release `6cc835f7` の trusted-base 検査は367件で FAIL。統合前の製品候補と同じ指摘で、独立承認は未実施。統合 SHA の配布物、実ウィンドウ撮影・提示と操作の比較、Windows W5、正式な層受入が残る。証跡マニフェスト SHA-256 は `b13cf048ba279d9ac0f6d46ebb8c6769bcd51ad3c310149a55736d00e07d4ee4`。[Pen 正本の検証 #1309](https://github.com/rebuildup/hoxay/issues/1309)

### 統合候補の管理更新と復旧

統合候補 `e856c86c6972ecad0ef41538b989927df6314e09` を pc-setup `cd5394a08fadebad064b38fc6ef47e188b2d5797` の通常の管理更新でソースからビルドし、macOS arm64 と Windows 11 x64 の隔離先に導入した。実際に導入したバイト列を ZIP に保存し、展開後のファイルと `--diagnose` で同じソース SHA と CPUI・Ghostty・herdr の構成を照合した。macOS では展開後のバンドル署名、Windows では x64 EXE と Ghostty DLL、隔離 Start メニューのショートカットを確認した。

両 OS で不正な ref の拒否後も選択済み候補と設定が保持された。通常のロールバックで macOS は `f864ffee` の実行ファイル、Windows は `e3bb3925` の EXE と DLL を更新前と同じ SHA-256 に戻した。Windows のショートカットも復元した。両 OS の隔離ランタイムを回収し、所有プロセスの残留は0件だった。

ZIP の SHA-256 は macOS が `d271994e10704251f6eb51a3ba06e59b36513d3a5056dd4f5ff7b861e3112112`、Windows が `a72993b0c722adefd2a1afc9041134be55dadf2fcfd4610c72defa1429cd3bc3`。証跡マニフェスト SHA-256 は `c8c50b7155610fbccd3018dd27fd1a3f895690b3d6bc3f2b31eaf65a41e36c23`。プラグイン構成の収束と macOS の Launch Services 登録は試験範囲外。実ウィンドウの Pen 比較・操作・提示性能、Windows W5、独立スコープ承認、正式な層受入が残る。

### Pen のシェル状態照合

検証側の `8001169946d7579c58d29a3d5886c6c6b7cf3136` で、比較記録と実画面観測の両方に同じ誤状態を記録すると通過するケースを6フレームで再現し、判定を修正した。 `rQn7x`、`oEOh5`、`u67fpV`、`TPVUE`、`kFTd7`、`aP21x` の選択マシン、sidebar、right panel、pane 数と zoom、重なった一時メニューのうち、Pen が明示し製品が観測する条件を判定する。既存のメニュー試験も対応する Pen フレームとテーマを参照するよう修正した。

判定・スコープの110テスト、型検査、Pen 18参照が通過した。trusted-base 検査の既存345件は修正前後で一致。証跡マニフェスト SHA-256 は `d90174194c6104b64b31b302783bec4f5fe076db1d99dd78dc7aa7ecd136d964`。製品バイナリは前節の `e856c86c`。実ウィンドウ撮影、`aP21x` の Thread Details の表示・内容を含む視覚レビュー、Windows W5、正式受入は未実施。

### ドックとサイドバーのリサイズ

保存幅が狭いウィンドウで制限されていると、表示中の境界を16 px動かしても幅が変わらなかった。右パネルは表示400 pxから384 px、サイドバーは360 pxから344 pxへ最初の移動で縮むように修正した。ウィンドウ幅の制限だけでは保存値を書き換えず、右パネルの更新値はドラッグ終了時に保存する。最新 release `6cc835f7` ではサイドバーのレールが押下を受け取れなかったため、既存 `e7e2c8d7` のヒット検出修正を再利用した。

release 上の独立レビュー候補 `13353ea234719c7f2ae44a2bea181e2b4d6ba4d3` で Rust 413件、`e856c86c` の性能変更を含む新しいローカル統合候補 `5fa0dac2648c413032f6c6a00084d59dc56271c3` で Rust 427件が通過した。両方とも macOS のオフスクリーン試験。統合候補の初回は共有 Cargo キャッシュから release のショートカット定義を参照して1件失敗し、`keybinds` を再ビルドして隔離プロファイルで再検証した。統合候補の Bun 110件、型検査、Pen 18参照を照合。trusted-base 検査は独立レビュー候補9件、統合候補372件で FAIL。証跡マニフェスト SHA-256 は `47b015d0716b7aa1c190d026de1fb886d4169f22c8e2391c2a43986f54aa960a`。

`aP21x` の Thread Details は統合候補のヘッダーボタンが開閉状態を更新するところまで。カード描画とデータの既存実装 `582ad94e` は #939/#1006 の凍結対象として保全。新しい統合候補の配布物、実ウィンドウでの比較・操作・提示性能、Windows W5 と正式受入は未実施。

### macOS の File メニューとウィンドウ終了

ローカル候補 `4e8943b5f850c0922aaf460c2db7598a126ee50b` に Pen `z8LOn` の `File → Close Window` を追加した。AppKit の `performClose:` で標準の閉じるボタンと同じ winit の `CloseRequested` 経路に入り、製品の終了処理を通る。 `⌘W` は共通キー定義で `pane.close` に割り当て済みのため、File の項目にはキーを割り当てていない。Pen のショートカット表記との差は残る。 `View` の全画面項目名は `TLhNC` の `Toggle Full Screen` に合わせた。[AppKit の performClose](https://developer.apple.com/documentation/appkit/nswindow/performclose%28_%3A%29?language=objc)

macOS のバイナリ回帰2件、ライブラリ427件、オフスクリーンのシェル操作14件が通過。差分は既存の #1014 / PR #1224 の head `2656c070` に適用可能と確認した。統合候補の trusted-base 検査は373件で FAIL。証跡マニフェスト SHA-256 は `6457ad741f6e5df9c7fdaa6c79bdd7793d0822fa139296dc7bf8e74bc351237e`。実メニューの提示と選択、再起動後の復帰、Windows の Alt メニュー、独立スコープ承認と L1a の正式受入が残る。

### Windows の設定ルートにおけるキャプション

候補 `95205337` の Windows 11 オフスクリーン試験で、ワークスペースでは右端の Close が `1154,4–1200,36` にあり、右パネルを閉じたまま設定に移るとキャプションが消えた。 `cdfa37b2` で設定にもウィンドウの上段を設け、キャプションの所有先をドックの有無で切り替えた。既存の設定コンテンツはそのまま。設定画面で同じ位置に1組だけ表示され、クリックが終了要求を出すこと、全画面で隠れて上端ホバーで戻ること、ドックと重複しないことを確認した。

独立のパネル追加テストが Windows のキャプション領域に重なる固定座標を使っていたため、 `75f7412387f09eda4da2cbd12037b9336299f0d7` で実際のボタンの矩形を使うように直した。最終候補で Windows 11 build 29716 のシェル回帰15件、macOS の14件が通過。Windows の準備工程は既存の Zig 0.17.1・Rust 1.100.1 を直接選んで再開し、試験前後に同一 Ghostty ライブラリを使った。隔離領域を回収し、所有プロセスは0件。trusted-base は374件で FAIL。証跡マニフェスト SHA-256 は `4021b0e41663cf97901456e9c6e7bb1a5653c18455acdbb525a177bdee3339cf`。実ウィンドウでのキャプション操作・Pen 比較・Windows Alt メニューと W5、正式受入は未実施。

### キャプションのウィンドウ終了要求

統合候補 `75ed1a4adb5bf71a09ba771797859d090b41f80f` で、Windows のキャプションとネイティブメニューの終了要求を、OS の閉じるイベントと同じ `App::close_requested` に通すようにした。hoxay の終了コールバックは UI ティッカーを停止する。アプリが明示的に終了を確定したときの `Ui::close_window` は従来の直接終了を維持する。

macOS の Rust ライブラリ427件・シェル操作14件、Windows 11 build 29716 のシェル操作15件が通過。キャプションが直接終了フラグを立てず、終了要求を一度だけ発行することをオフスクリーンで確認した。Windows の隔離領域と所有プロセスを回収済み。実ウィンドウの終了と再起動後の復帰、実 PTY の保持は今回の変更に対して未検証。trusted-base の385件は独立承認待ち。証跡マニフェスト SHA-256 は `933d32b5f335a249829a5e8b691718fefe63b8f218718a804f0a22ce8725119e`。

### Windows 性能診断の計測窓とセッション隔離

検証コミット `ab12f8c85a1f569ef1cf5287d7790a6e80a4eee5` で、既存の CPUI 性能診断を単調時計による指定時間の計測に変更した。CPU 差分、実測の間隔、ワーキングセットとプライベートメモリを同じ採取点で記録する。候補の途中終了は計測未完了とし、負荷用のペイン不足も失敗にする。性能診断の herdr は専用プロファイルに配置し、呼び出し元のソケット指定を試験後に復元する。Windows でログのハンドル解放が遅れた場合は、期限を設けてプロファイル回収を再試行する。

実子プロセスを使った指定1秒の計測は Windows 11 build 29716 で1.031秒、macOS で1.007秒。Windows で指定3秒の途中終了を0.577秒で検出した。Windows の隔離環境で実 herdr の3ペインと名前付きパイプのマーカーを確認し、外側のソケット指定と番兵ファイルを保持した。隔離領域を回収し、所有プロセスは0件。trusted-base の既存385件は変更前後で一致。証跡 SHA-256 は `a2801ad6397d098fe3525df0e73170768ab9d27661806d8f709b29975a13156d`。候補の製品ウィンドウによる性能測定と通常起動の W5 は未実施。[Windows W5](https://github.com/rebuildup/hoxay/issues/1202)

### 管理導入で使う診断コマンドの読み取り専用性

管理更新で生成した `e856c86c` の macOS arm64・Windows x64 配布物を展開し、起動診断を有効にした隔離プロファイルで `--diagnose` を実行した。両 OS で CPUI の識別 JSON に加えて stderr に起動マークが出力され、プロファイルにログが作成された。

統合候補 `52c48cad3cd43131deee5a1bcba851b89777e76f` は診断用の引数を通常起動の初期化より先に処理する。macOS arm64 と Windows 11 build 29716 で同じコードの実行ファイルを用い、`--diagnose`、`--version`、`-V` が CPUI・Ghostty・herdr bridge の識別 JSON を返し、stderr とプロファイルへの書き込みがなく、不正なキーバインド設定も保持することを確認した。Windows の隔離領域を回収し、所有プロセスは0件。

現行 release `6cc835f7` の trusted-base 検査は385件から387件となり、引き続き FAIL。診断差分で指摘が4件増え、変更前のハンクに紐づく2件が消えた。証跡マニフェスト SHA-256 は `641f0fec6b3dd92c6d7e0d587b55f5b0f3fa9fbaf9b57eba13378c0f56a85271`。今回の候補の通常管理導入・実ウィンドウ起動、Windows W5、Pen 比較、正式受入は未実施。[診断契約 #1182](https://github.com/rebuildup/hoxay/issues/1182)・[管理導入 #1007](https://github.com/rebuildup/hoxay/issues/1007)

### `5698fc03` の管理更新とロールバック

`5698fc03ec33d45a38614dfe318154caa3141de8` を、pc-setup `cd5394a0` の管理更新で両 OS の隔離先に導入し、実際に導入したバイト列を macOS arm64 と Windows 11 x64 の ZIP に保存した。配布物の識別 JSON は同じ候補 SHA と CPUI・Ghostty・herdr bridge の構成を返した。macOS の `hoxay.app` は ZIP 展開後の署名を検証し、Windows の `hoxay.exe` と Ghostty DLL はアーカイブとのハッシュ一致、x64 PE、DLL 参照、隔離 Start メニューのショートカットを確認した。

不正な更新指定の後も両 OS で候補と設定の番兵を保持した。ロールバックで macOS は `e856c86c` の実行ファイル、Windows は `e3bb3925` の EXE・DLL とショートカットを復元した。復元した実行ファイルと DLL は更新前のハッシュと一致。両 OS の隔離領域を回収し、所有プロセスは0件。macOS の直接ビルドと管理更新の再ビルドは同じソース SHA を報告し、実行ファイルのハッシュは異なった。配布 ZIP は管理更新で生成した方を採用した。

起動スモーク `fb485e351a7513cbfbffbc0d79c81088b80ab20d` は、初回描画測定で継承した herdr ソケットを使わず、API・端末を隔離した未接続ソケットへ固定する。スタブ実行ファイルで旧スクリプトの環境変数継承を再現し、修正後にソケット指定、起動マーク検査、隔離プロファイルの回収を確認した。Pen の参照18件と判定・スコープ110テストが通過。trusted-base は前後とも同じ387件で FAIL。証跡マニフェスト SHA-256 は `1c7575ec6a9271b96fcb01b049e85024e664c78ece594d5549c90065ed272040`。

今回の管理更新ではプラグインの収束、macOS の Launch Services 登録、実ウィンドウ起動を実施していない。候補の Pen 比較・提示中の操作と性能・Windows W5、正式受入が残る。[管理導入 #1007](https://github.com/rebuildup/hoxay/issues/1007)・[ウィンドウ基盤 #1014](https://github.com/rebuildup/hoxay/issues/1014)

### macOS の配布実ウィンドウと端末入力順序

管理配布物 `5698fc03` の署名と実行ファイルのハッシュを照合し、macOS で実ウィンドウを起動した。専用 herdr 0.9.5 セッションを使い、暗テーマの1440×900 @2×で4ワークスペース・4タブ・3ペインを確認。サイドバー開閉、タブ切替、ペインのズーム・解除、右ドック開閉は CUA の操作と製品フレームログで確認した。File メニューの `Close Window` で製品が終了し、再起動後は同じペイン・シェル PID と端末履歴に復帰した。実行ファイルには隔離ランチャーから環境を渡した。

`rQn7x` との目視比較で、候補のワークスペース行に Git の先行・遅延・変更件数がなく、エージェント棚の数と内容、Usage の表示、端末デモの内容に差があった。候補画像は会話に残る CUA のウィンドウ JPEG (2880×1800) で、PNG 出力と独立レビューを要求する正本判定は未実施。行は既存の `WorktreeIndex` のブランチだけを描画している。Git 増減・変更の既存データ契約は `plugins/code/git.rs` にある。

同一描画フレームに文字と Enter が入ると、文字より Enter が先に PTY へ送られた。 `93e815df2c483e13aa9e714becfbbffafe65f9b5` は、OS キーに対応する入力テキストの位置を CPUI で記録し、文字とキーを到着順に処理する。単体回帰は `CR, w, d` を再現し、修正後は `w, d, CR`。macOS の Rust ライブラリ428件と、両 OS の隔離実 PTY 11項目が通過した。修正版の macOS 実ウィンドウではキーの押下間隔を設けると `pwd` を実行できた。短間隔の自動操作では `wdp` が残り、高速入力の実機確認は継続する。

両 OS の隔離 PTY と macOS のテストウィンドウを回収済み。trusted-base 検査は387件から395件で FAIL。証跡マニフェスト SHA-256 は `16f054fe50b5985a86c4e82b946b7d4b3120d0bfba68a63b4ee54ec601a2ad9b`。修正版の両 OS 管理配布物、Windows の対話動作と W5、両 OS の提示性能・独立 Pen 比較・正式受入が残る。[端末基盤 #938](https://github.com/rebuildup/hoxay/issues/938)・[ウィンドウ基盤 #1014](https://github.com/rebuildup/hoxay/issues/1014)

### `rQn7x` の実ウィンドウ Pen 判定入力

ローカル統合候補 `ab125848b4c3f0959279724e464a89f2cf01eaa7`（ペイン外側シャドウ `1b6486c9` と検証用計測器更新を含む）を隔離 worktree でビルドし、`pen-rqn7x` の使い捨て herdr 0.9.5 フィクスチャ（4ワークスペース・4タブ・左60%右40%の右列上下2分割の3ペイン）に対して `scripts/capture22/cpui.sh` で実ウィンドウを撮影した。1440×900 @2×・暗テーマ・windowed の提示済み PNG（2880×1800）を取得し、観測レコードは present・テーマ dark・シェル live/local・サイドバー開・右パネル閉・3ペイン表示・オーバーレイなし・macOS windowed を記録した。フレーム間でフィクスチャのスナップショット digest `4f339cf1e77544196e0607fdde83f35538cce2bf763643f583349172b4340a68` が一致。

`scripts/visual/verdict.ts` にレビュー済み契約（Pen blob `2145a837`、viewport 1440×900、DPR 2、frame `rQn7x`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と `rQn7x` の Pen 要求（3ペイン・サイドバー開・右パネル閉・非ズーム）の全検査を通過し、残件は canvas の独立視覚レビューのみ。探索的な画素比較（キャプチャを 1440×900 に縮小し `rQn7x.webp` のアプリ領域と比較）では平均絶対差 3.96/255 で、差分はヘッダ・サイドバー・右ペインの文字行（フィクスチャのデモ本文）に集中し、ペイン境界は参照と 1 px 以内で一致した。

独立レビューは `agent review` の週次クォータ枯渇（Gemini 2026-12-15T11:28Z、Claude/GPT 2026-12-18T18:14Z に回復）で未実施。クォータ回復後に同一 PNG バイト列へレビューを実施し `independentReview` 証拠を結び付ける。Windows W5・Windows 対話ウィンドウ・trusted-base の独立承認（419件）・層の正式受入は継続。フィクスチャ用 herdr サーバと一時領域は回収済み。証跡マニフェスト SHA-256 は `f2123de0803f582da7c66682e11dff8a3ceba6541f81fa127cd9b04d4ec4826c`。

### `aP21x` の実ウィンドウ Pen 判定入力

同一統合候補 `1ffaf3708e15a7b5bc98334affd08de6bafb87b6` のバイナリを使い、`pen-rqn7x` フィクスチャを再シードした隔離 herdr セッションへ `CPUI_UI_STATE_JSON` で `herdr-t3:sidebar-open=false` を事前注入し、サイドバー折りたたみ状態を作った。`scripts/capture22/cpui.sh` で 1440×900 @2×・暗テーマ・windowed の提示済み PNG（2880×1800）を取得し、観測レコードは present・テーマ dark・シェル live/local・サイドバー閉・右パネル閉・3ペイン表示・オーバーレイなし・macOS windowed・sidebarHeaderVisible=false を記録した。フィクスチャ snapshot digest は `6c9a7cd41b7105382fac648566be32517a455c852607338814e6ce5a8fae44c2`。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `aP21x`、領域は Workspace Header `QNJRq` と Pane Grid `VkInI`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と `aP21x` の Pen 要求（3ペイン・サイドバー折りたたみ・右パネル閉・非ズーム）の全検査を通過し、残件は canvas の独立視覚レビューのみ。探索的画素比較（キャプチャを 1440×900 に縮小し `aP21x.webp` のアプリ領域と比較）は平均絶対差 3.29/255 で、ペイン縦分割（x≈857-867）と横分割（y≈471-480）は参照と 1 px 以内、キャンバス左端 x=8 も一致した。`aP21x` 固有の Thread Details ドック（Pen `ahr0R`）は本候補では右パネル閉のため非描画であり、領域契約からは除外して別途差分として記録する。

なお今回の撮影では AX raise が効かず window が off-screen（`present:false`）となったため、キャプチャ中に System Events で対象プロセスを frontmost 化する補助を併用した。これは撮影環境側の対処であり、製品コードと証跡契約には影響しない。独立レビューは `rQn7x` と同じく agent review クォータ回復（2026-12-15T11:28Z〜）待ち。フィクスチャ用 herdr サーバは稼働中で、回収は全フレーム撮影後に行う。

### `oEOh5` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e`（release-0-9-0 追従マージ込み）のバイナリを使い、稼働中の `pen-rqn7x` フィクスチャで `w1:t1` の `w1:p3` を `pane.close` して可視ペインを2枚にした。`CPUI_UI_STATE_JSON` で `herdr-t3:right-panel:v1` の scope `local\nw1` に `isOpen=true`・`git:w1:p1` surface を事前注入し、`scripts/capture22/cpui.sh` で 1440×900 @2×・暗テーマ・windowed の提示済み PNG を取得した。観測レコードは present・テーマ dark・シェル live/local・サイドバー開・右パネル docked・2ペイン表示・オーバーレイなし・macOS windowed を記録し、フィクスチャ snapshot digest は `459e008c9853474585bcb300293253f185ac30cbf2c32dc5d916210a2000160a`（3ペイン版 `6c9a7cd4…` からの変更分を含む）。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `oEOh5`、領域は Sidebar `fBzBt`・Workspace Header `G0jnH`・Canvas `g3iGmm`・Right Panel `N69q2W`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と `oEOh5` の Pen 要求（2ペイン・サイドバー開・右パネル docked・非ズーム）の全検査を通過し、残件は canvas と right-panel の独立視覚レビューのみ。探索的画素比較（キャプチャを 1440×900 に縮小し `oEOh5.webp` のアプリ領域 y=24 以降と比較、平均絶対差 12.9/255）は、サイドバー右端 x=264-265・ヘッダ下端 y=60・キャンバス左端 x=8 が参照と一致し、ドック右パネルはタブバーとサーフェス host を描画する。パネルルート背景 #000 は canonical `bg-background` トークンどおりで、サーフェス本体は #1006 の plugin 配線待ち placeholder（git/agent-details 以外は実データ未接続）のため Pen の内容物とは差があるが、サーフェス内容は層別スコープとして記録する。

撮影時の補足: `pane.close` でフィクスチャを変更したため、以降の3ペイン系フレーム撮影前に `w1:t1` へペインを再分割するか fixture を再シードする必要がある。また AX raise が再び off-screen 化したため、System Events の frontmost 対象プロセス名は `hoxay` ではなく `hoxay-cpui`（実行ファイル名）である必要があることを確認した。独立レビューは `rQn7x`/`aP21x` と同じく agent review クォータ回復（2026-12-15T11:28Z〜）待ち。

### `CyyNH` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、`oEOh5` 用に閉じた `w1:p3` の代わりに `w1:p2` を下分割して `w1:p7` を作り、`w1:t1` を再び3ペインに戻した。`scripts/capture22/cpui.sh` の撮影中に CGEvent の右クリックを注入し、フォーカス中の `w1:p1` にペイン用コンテキストメニュー（`pane-menu` オーバーレイ、9項目）を開いた。観測レコードは present・テーマ dark・シェル live/local・サイドバー開・右パネル閉・3ペイン（`w1:p1`/`w1:p2`/`w1:p7`）・`pane-menu` オーバーレイを両ショットで記録し、フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `CyyNH`、領域は Sidebar `FLWZ2`・Workspace Header `J4Kqpy`・Canvas `o3GF5Q`・Context Menu `uFYEd`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と `CyyNH` の Pen 要求（`pane-menu` を最前面オーバーレイ）の全検査を通過し、残件は canvas と context-menu の独立視覚レビューのみ。サイドバー右端 x=264-265・ヘッダ下端 y=60 は参照と一致した。オーバーレイ注入は macOS の右クリック CGEvent による撮影環境側の対処であり、製品コードと証跡契約には影響しない。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### `d8olD` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、タブストリップ上の `w1:t1` タブへ CGEvent 右クリックを注入し、`tab-menu` オーバーレイ（5項目）を開いた。`scripts/capture22/cpui.sh` の提示済み PNG で、観測レコードは present・テーマ dark・シェル live/local・サイドバー開・右パネル閉・3ペイン・`tab-menu` オーバーレイを両ショットで記録した。フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`（`CyyNH` と同一の再シード状態）。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `d8olD`、領域は Sidebar `fWymu`・Workspace Header `eiyn6`・Canvas `gbhrc`・Context Menu `x9lDb`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測、シェル状態と `d8olD` の Pen 要求（`tab-menu` を最前面オーバーレイ）の全検査を通過し、残件は canvas と context-menu の独立視覚レビューのみ。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### `nhwoS` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、サイドバー内の別ワークスペース行 `w4` へ CGEvent 右クリックを注入し、`workspace-menu` オーバーレイ（focus/rename/new-workspace/copy-id/close の5項目）を開いた。`scripts/capture22/cpui.sh` の提示済み PNG で、観測レコードは present・テーマ dark・シェル live/local・サイドバー開・右パネル閉・3ペイン（`w1:p1`/`w1:p2`/`w1:p7`）・`workspace-menu` オーバーレイを両ショットで記録した。フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`（`CyyNH`/`d8olD` と同一の再シード状態）。探索的に y=0.78 の行を試した初回はエージェント行へ当たり `agent-menu`（対象 `w2:p1`）が開いたため、座標を調整して y=0.28 のワークスペース行へ当て直した。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `nhwoS`、領域は Sidebar `rbfDJ`・Workspace Header `SuCjt`・Canvas `Ab67V`・Context Menu `t2XJN`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と `nhwoS` の Pen 要求（`workspace-menu` を最前面オーバーレイ）の全検査を通過し、残件は canvas と context-menu の独立視覚レビューのみ。サイドバー右端 x=264-265・ヘッダ下端 y=60 は参照と一致した。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### `hNwFL` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、`CPUI_XDG_STATE_HOME=/tmp/hNwfl-state` に `endpoints.json`（`{version:1, ssh:[fixture-alpha, fixture-beta]}`、32hex id・`.invalid` target）を事前配置し、マシン一覧を local+2台のグループ表示にした。`scripts/capture22/cpui.sh` の撮影中に CGEvent 右クリックを `local` フォルダヘッダ行へ注入し、`device-menu` オーバーレイ（disconnect/new-workspace の2項目）を開いた。観測レコードは present・テーマ dark・シェル live/local・サイドバー開・右パネル閉・3ペイン・`device-menu` オーバーレイを両ショットで記録し、フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `hNwFL`、領域は Sidebar `dszeP`・Workspace Header `nfvQ7`・Canvas `fwpFu`・Context Menu `Y9S8vQ`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と `hNwFL` の Pen 要求（`device-menu` を最前面オーバーレイ）の全検査を通過し、残件は canvas と context-menu の独立視覚レビューのみ。デバイス行は `machines.len() > 1` のときだけ描画されるため、endpoints.json シードは本フレームの前提条件であり、他の単一マシン系フレームへ持ち越さない。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### `nuoTs` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、撮影中に System Events 経由で Cmd+K を1回だけ注入し、`command-palette` オーバーレイを開いた。観測レコードは settled ショットで present・テーマ dark・シェル live/local・サイドバー開・右パネル閉・3ペイン・`command-palette` オーバーレイを記録し、フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`。初回は keystroke を4回送ったためトグルが偶数回で閉じてしまい frame 観測が null になった。奇数回（1回）への修正で palette が開いたまま settled ショットを取得できた。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `nuoTs`、領域は Sidebar `Plcd0`・Workspace Header `AfYcU`・Canvas `ikvNp`・Command Palette `NnxDT`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と `nuoTs` の Pen 要求（`command-palette` を最前面オーバーレイ）の全検査を通過し、残件は canvas と command-palette の独立視覚レビューのみ。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### `TPVUE` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、サイドバー左下フッタの Settings コントロール（28×28、フッタ行中央）へ CGEvent 左クリックを注入し、`#/settings` ルートへ遷移させた。観測レコードは両ショットで present・テーマ dark・`canvas: "settings"`・workspace/tab/pane 系フィールド null・可視ペイン0・サイドバー開・右パネル閉・オーバーレイなし・macOS windowed を記録し、フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`。設定画面はワークスペース canvas 上のルーティング済みサーフェスとして描画され、一時オーバーレイは持たない（`PEN_SHELL_STATES` の "routed settings surface" 要件どおり）。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `TPVUE`、領域は Sidebar `ajZEa`・Workspace Header `gX74E`・Canvas `sPcRx`・Settings Modal `CGRyJ`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態の全検査を通過し、残件は canvas と settings-modal の独立視覚レビューのみ。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### `rN8DH` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、撮影中に Ctrl+Cmd+F を注入して macOS fullscreen へ遷移させ、さらに画面左上（サイドバー幅内・ヘッダ高内）へ CGEvent マウス移動を継続注入して `fullscreen_header_visible`（`pointer_in_region(0,0,sidebar_width,HEADER_HEIGHT)` かつ `window_active`）を成立させた。settled ショットの観測は present・テーマ dark・シェル live/local・3ペイン・サイドバー開・右パネル閉・`window: {platform: macos, mode: fullscreen, sidebarHeaderVisible: true}` を記録し、`PEN_WINDOW_STATES` の `rN8DH` 要求と一致した。フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`。初回は fx=0.5（画面中央）をホバーしたためヘッダ領域外で `sidebarHeaderVisible:false` のままだった。ヘッダ可視はポインタ位置依存のため、撮影中は上端ホバー注入を継続する必要がある。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `rN8DH`、領域は Sidebar `t9Can`・Workspace Header `x5VnTN`・Canvas `ooByU`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態と window 状態の全検査を通過し、残件は canvas の独立視覚レビューのみ。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### `u67fpV` の実ウィンドウ Pen 判定入力

統合候補 `aec52af069f226e520f26e823d539074177f3d0e` のバイナリで、ssh トランスポート経由の実リモートマシンを用意した。`endpoints.json`（`<XDG_STATE_HOME>/herdr/client/`）へ `target: localhost`・`session: pen-rmt` の ssh エンドポイントを、`ssh-metadata/<id>.json` へ `executable: /tmp/hx-pen-remote-herdr.sh` をシードし、メタデータの POSIX executable はプローブなしで信頼される経路（`resolve_herdr`）を使った。wrapper は使い捨て herdr セッション `pen-rmt`（`fixture-remote.py`、rQn7x と同一シード）の XDG/HERDR env を export して実 herdr を exec し、ssh localhost は専用鍵 `~/.ssh/hoxay_pen_lab`（`Host localhost` stanza 追加）で認証する。リモート側 `herdr pane zoom w1:p1` でズームを立て、撮影中にサイドバーの pen-remote フォルダ配下 ui-a 行へ CGEvent 左クリックを注入してリモートワークスペースへ遷移させた。テーマは `herdr-t3:appearance="light"` を ui-state シードで light に固定した（u67fpV は light フレーム）。両ショットの観測は present・テーマ light・`machine: bb000000000000000000000000000001`（local 以外）・canvas live・`zoomed: true`・可視ペイン `[w1:p1]` のみ・サイドバー開・右パネル閉・オーバーレイなし・macOS windowed を記録し、`PEN_SHELL_STATES` の u67fpV 要求（remote machine・zoomed・1 pane）と一致した。フィクスチャ snapshot digest は `7422a17fa27e7b241fc52bdac90cb3d6eee9c140648ba7c86bc27a645f5a9bef`。なおリモート attach のターミナル内容はリモート fixture の実シェル出力であり、ズームは herdr レイアウト状態としてリモートセッション側で立てた。

`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `u67fpV`、領域は Sidebar `bqRdF`・Workspace Header `BeDfh`・Canvas `FWgdG`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態の全検査を通過し、残件は canvas の独立視覚レビューのみ。独立レビューは他フレームと同じく agent review クォータ回復待ち。

### リモートマシン ssh トランスポートの実証と `kFTd7` の到達状況

`u67fpV`/`kFTd7` が要求する実リモートマシン状態を、ssh localhost トランスポートで再現可能にした。`~/.ssh/hoxay_pen_lab` 専用鍵を生成し `Host localhost` stanza と `authorized_keys` へ追加（実機・実セッションには触れない）。`<XDG_STATE_HOME>/herdr/client/endpoints.json` に `target: localhost`・`session: pen-rmt` の ssh エンドポイント、`ssh-metadata/<id>.json` に `{"metadata":{"os":"macos","executable":"/tmp/hx-pen-remote-herdr.sh"}}` をシードした。POSIX の metadata executable は `resolve_herdr` でプローブなしに信頼され、wrapper が使い捨て herdr セッション `pen-rmt`（`fixture-remote.py`、rQn7x と同一シード）の env を export して実 herdr を exec するため、リモート側は完全に隔離された fixture セッションである。`ssh ... remote-api-bridge` の実コマンドが fixture snapshot を返すことを確認済み。

`kFTd7`（offline remote canvas: `canvas: down|stale`、`machine !== local`、可視ペイン0）は ssh トランスポート切断で到達・撮影済み。`verdict.ts` にレビュー済み契約（Pen blob `2145a837`、frame `kFTd7`、領域は Sidebar `n4Upd4`・Workspace Header `vDGPR`・Canvas `HNsAI`・Canvas State `cUYa3`）と計測エビデンスを渡した結果は `blocked-review`。Pen 参照との結合、候補 SHA、画像 digest、画素寸法、観測ビューポート/DPR/テーマ、フィクスチャ digest、シェル状態の全検査を通過し、残件は canvas と canvas-state の独立視覚レビューのみ。独立レビューは他フレームと同じく agent review クォータ回復待ち。

到達手順と判明した事実:

- リモート fixture の `herdr server` daemon（socket owner を `lsof` で特定。`herdr --session pen-rmt server` の launcher を kill しても daemon は残り、自動再起動で復帰する）を停止し、さらに `/tmp/hx-pen-remote-herdr.sh` wrapper を退避させて ssh トランスポート自体を断った。wrapper 欠落による `ssh exited 127` は `classify_ssh_failure` で Error 系に分類され、machine status が `Online → Reconnecting → Error` と遷移して `machine_stale` に到達する。held snapshot があるため `resolve_canvas_session` は `Stale` を返し、canvas は `canvas_empty`（"pen-remote is error" + socket_error detail + Reconnect）を描画、`visiblePaneIds` は 0 になった。
- server kill だけでは `Online → Reconnecting` の自動再試行に留まり `Live` が維持される（wrapper 生存時の失敗分類が stale 系に届かない）。また remote herdr は server 不在時に自動で `herdr server` を再起動し得るため、kill のみでは offline が持続しない。トランスポート断（wrapper 退避）が決定的な差分だった。
- `machine_disconnect`（device menu の Disconnect → status `Offline`）は引き続き製品の正規切断経路だが、device-menu 項目への CGEvent 合成クリックは popup の `press_inside(panel)` が偽を返して dismiss のみになり発火しない。メニュー項目は視覚上 popup 内に描画されるが hit 領域が一致しない可能性があり、FO9PY の `agent-hover-card` flicker と同じ overlay hit-test 系の問題として要調査。キーボード（Down/Enter）でも不安定で、少なくとも1回は Disconnect が発火したが再現せず。
- 補足: machine status の stale 遷移は session 内部の再試行失敗が `mark_failure` に届くまでのラグがあり、cpui.sh 既定の surface 待機（45s）では間に合わないことがある。本撮影は `CPUI_SURFACE_TIMEOUT_MS=90000` で待機を延ばして対応した。
