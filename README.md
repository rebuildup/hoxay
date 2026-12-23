# hoxay

旧称 herdr-t3。[herdr](https://github.com/herdrdev/herdr) ターミナル
マルチプレクサのセッションを、T3 Code のデザインシステムで操作する
パーソナル向け GUI クライアント。macOS と Windows 11 が対象。

- herdr が pty・scrollback・agent 状態の正本。このリポジトリはブリッジと
  クライアントだけを持ち、独自のセッション所有・Provider 実行・Orchestrator は
  持たない。
- UI は [T3 Code](https://github.com/pingdotgg/t3code) (MIT) の実装を正本として
  移植する。[Ovis](https://github.com/devswha/ovis) (MIT) の herdr ブリッジ知見を
  土台にする。由来とライセンスは `THIRD_PARTY_NOTICES.md` と
  `docs/upstream.md` を参照。
- T3 Tools Inc. / Ovis とは無関係の個人プロジェクト。

## リポジトリ構成

| パス | 内容 |
| --- | --- |
| `crates/ui-cpui` | **現行製品** — CPUI (Rust immediate-mode UI) のプロダクトクレート。`hoxay-cpui` バイナリが製品 entry |
| `crates/herdr-ui` | GPUI シェル (`herdr-ui` → `hoxay.app`)。CPUI が同等性 evidence を通過するまでの出荷 native canonical (ADR-0041) |
| `web/` | ブラウザ / Electron クライアント — Vite + React の `src/`、herdr ブリッジ `server/`、Electron Main/Preload `desktop/`。bun workspace メンバー |
| `shared/` | Rust と Web が共同消費する契約/データ (`protocol.ts`、`keybinds.json`、`agent-icons.json` + `agent-icons/` の共有 SVG) |
| `crates/` (その他) | terminal-*/state-projections/herdr-bridge 等の共有エンジン・ブリッジ crate |
| `scripts/` | リポジトリ全体の自動化入口 (`ci.sh`、`dev.sh`、`build/`、`release/`、`icons/` 等) |
| `lifecycle/` | hoxay 自身の install/update/rollback (bash + PowerShell)。公開 artifact を stage し、app bundle にも同梱される (#1666) |
| `quality/` | 検証正本 — harness/、lint-plugin/、perf-reports/、terminal-parity corpus |
| `docs/` | ADR・設計・ブランド正本 (`docs/brand/` に icon 原本と生成物 `icons/`) |

## 開発

```bash
mise install
bun install          # ルートで実行 — bun workspace (web/) を含む単一 lockfile

# Web クライアント (ブラウザ)
./scripts/dev.sh     # Bun bridge (:4738) + Vite dev server (:5737)
# または web/ 内で: bun run dev / bun run build / bun run server / bun run storybook

# Electron デスクトップ (web/desktop の Main+Preload、dist/ を file:// で読む)
bun run desktop:dev  # Vite dev URL を読む開発起動
bun run desktop      # build + desktop:build + electron . (本番相当)

# Native (Rust) — 現行製品は CPUI
cargo run -p ui-cpui --bin hoxay-cpui   # CPUI プロダクトを直接起動
bun run native                          # GPUI シェル (herdr-ui) を起動
bun run native:build [--release]        # native-dist.noindex/ へバンドル
bun scripts/build/native.ts --ui cpui  # CPUI 候補バンドル (hoxay-cpui.app)
```

ルートの `package.json` は互換 entrypoint と electron-builder の配布 manifest
(`main`/`build`/`version`) を持つ。クライアント固有の依存とコマンドは
`web/package.json` が正本 (bun workspaces、lockfile はルートの `bun.lock` のみ)。

品質ゲート: `./scripts/ci.sh`

## 導入 (macOS / Windows 11)

配布・更新の正本は hoxay 自身 (rebuildup/hoxay#1664)。GitHub Releases
が `v*` タグごとにプラットフォーム別のビルド済み artifact
(`hoxay-macos-arm64.zip` / `hoxay-macos-x64.zip` /
`hoxay-windows-x64.zip`)、`hoxay-release-manifest.json`、
`hoxay-SHA256SUMS.txt` を公開する。導入・更新・ロールバックは
`lifecycle/` のスクリプトが artifact をダウンロード・sha256 検証・
配置する — git clone もソースビルドも toolchain も不要。
常駐サービスや別途のブリッジサーバーは持たない — アプリが herdr に直接
接続する。

### macOS

```bash
# lifecycle スクリプトをタグから取得して実行 (state.sh と同じ dir に必要)
d="$(mktemp -d)" && cd "$d" && \
  curl -fsSLO https://raw.githubusercontent.com/rebuildup/hoxay/refs/tags/v0.10.4/lifecycle/state.sh && \
  curl -fsSLO https://raw.githubusercontent.com/rebuildup/hoxay/refs/tags/v0.10.4/lifecycle/install.sh && \
  bash install.sh

# 特定タグを指定する場合: bash install.sh v0.10.3
```

`install.sh` は最新 stable リリース (または指定タグ) の artifact を
`~/Applications/hoxay.app` へステージする。公開 artifact は CPUI
製品 (`hoxay.app`) で、flavor 記録は `cpui`。

### Windows 11

```powershell
# GitHub のタグページまたは raw URL から lifecycle/state.ps1 と
# lifecycle/install.ps1 を同じディレクトリに保存して実行
.\install.ps1
# 特定タグ: .\install.ps1 -Ref v0.10.3
```

展開先は `%LOCALAPPDATA%\Programs\hoxay\<tag>\` で、`current_app`
マーカーと Start Menu shortcut が現行リリースを選択する。

### 更新とロールバック

- GUI: Settings の update check が GitHub の latest release と
  manifest を見て新版を通知し、"Prepare in background" (stage) →
  "Update & restart" (apply) の 2 段階で更新する。アプリを終了・
  置換・再起動するのは apply の明示操作だけ。
- CLI: `update.sh [tag]` → `update.sh --apply` (Windows は
  `update.ps1` / `-Apply`)。`rollback.sh` / `rollback.ps1` が
  1 つ前のリリースへ戻す。いずれも state マーカー
  (`current`/`previous`/`pending`) を共有する。

### pc-setup について (任意 adapter)

`rebuildup/pc-setup` の `hoxay/lifecycle` はソースビルド型の外部
adapter として残る。`electron` / `native` (GPUI) flavor の managed
install や、既存の pc-setup 管理環境はこちらを使い続けられる。
artifact lifecycle と state マーカー契約は同一なので、既存 managed
install は hoxay の `install.sh`/`install.ps1` を一度実行するか、
同梱 lifecycle が stage した更新を apply すれば、以降は toolchain
なしの artifact 経路へ移行する。GUI は bundle 同梱の lifecycle を
優先し、pc-setup deploy dir は fallback としてのみ解決する。

### 対応状況の要約

| OS | backend | 状態 |
| --- | --- | --- |
| macOS (arm64) | CPUI artifact (`hoxay.app`) | 公開 artifact の既定製品パス |
| macOS (arm64) | native (GPUI) | pc-setup source-build のみ (既定から移行中) |
| macOS (arm64) | Electron | pc-setup source-build の明示 opt-in (Web fallback) |
| Windows 11 | CPUI artifact (`hoxay.exe`) | 公開 artifact の製品パス — packaged 実機 leg は未検証 |
| Windows 11 | Electron / native / CPUI source-build | pc-setup adapter 経路 |
| macOS (Intel) | any | 未検証 — artifact は arm64/x64 とも公開、Intel 実機は未確認 |

macOS の native 経路は v0.9.0 で正規化され、herdr 未起動状態からの
自動起動・接続 (ADR-0039) を含む。macOS Intel は未検証。

### 既知の制約

- 公開 artifact は ad-hoc 署名の CPUI ビルド。Developer ID 署名・
  notarization は未実施で、初回起動時に Gatekeeper の確認が入る
  場合がある。
- Windows の CPUI artifact leg は packaged 実機検証が未了。起動契約・
  corpus (gui/workflow) の実績は Electron 経路側にある。IME の実機検証と
  `tui`/`native` corpus leg は未実施 (POSIX 依存のため Windows 未対応)。
  OSC 52 clipboard /
  BEL は herdr 側の配送経路がなく現状 end-to-end で動作しない
  (issue #1101、既知の制約)。

## ドキュメント

- `AGENTS.md` — エージェント向け常時契約 (bridge invariants / design invariants)
- `docs/release-spec.md` — 次の release train の OS × backend × 配布経路の行列と受入契約
- `docs/development.md` — ブラウザ/Electron クライアントの開発・配布経路
- `docs/adr/` — 設計決定記録
- `docs/upstream.md` — 参照した上流コミットの固定
- `constitution/`, `organization/` — project-init の運用モデル
