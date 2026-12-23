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
| `scripts/` | リポジトリ全体の自動化入口 (`ci.sh`、`dev.sh`、`build/`、`icons/` 等) |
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

`rebuildup/pc-setup` が導入の正本 (Issue で追跡)。インストール/更新/
ロールバックは `v*` タグまたはフル SHA を対象に、ビルドして配置する。
常駐サービスや別途のブリッジサーバーは持たない — アプリが herdr に直接
接続する。

### macOS

```bash
# 既定 (native / GPUI shell)
rebuildup/pc-setup/hoxay/lifecycle/install.sh

# Electron へ明示的に切り替える (Web fallback)
rebuildup/pc-setup/hoxay/lifecycle/install.sh --flavor electron

# CPUI (現行製品の移行先) を明示選択
rebuildup/pc-setup/hoxay/lifecycle/install.sh --flavor cpui
```

flavor は導入時に記録され、`update.sh` と `rollback.sh` は記録された
flavor を維持する (更新が暗黙に backend を変えない)。`--flavor native`
は GPUI shell (`herdr-ui`)、`--flavor electron` は Chromium ベースの
デスクトップアプリ (Main プロセスが herdr に直接接続し `web/dist/` を
`file://` で読み込む)、`--flavor cpui` は CPUI 候補
(`crates/ui-cpui` → `hoxay-cpui.app`)。

### Windows 11

```powershell
rebuildup/pc-setup\hoxay\lifecycle\install.ps1
```

Windows も `electron` / `native` / `cpui` の flavor をサポートする
(pc-setup#576 / hoxay#1202 の lifecycle contract)。ただし flavor 未記録の
既存 install と新規 install の fallback は `electron` で、Windows での
CPUI packaged leg の実機検証は RC 証跡の範囲外 (POSIX 依存 leg も未実施)。

### 対応状況の要約

| OS | backend | 状態 |
| --- | --- | --- |
| macOS (arm64) | native (GPUI) | 既定 |
| macOS (arm64) | Electron | 明示 opt-in |
| macOS (arm64) | CPUI | 明示 opt-in — v0.10.0 の機能単位 (Core workflow)。層ゲート・RC 検証は freeze SHA で実施 (#1081/#1474) |
| Windows 11 | Electron | fallback/既定 (flavor 未記録時) |
| Windows 11 | native (GPUI) / CPUI | サポート済み — packaged 実機 leg は未検証 |

macOS の native 経路は v0.9.0 で正規化され、herdr 未起動状態からの
自動起動・接続 (ADR-0039) を含む。macOS Intel は未検証。

### 既知の制約

- macOS の Electron 経路は明示 opt-in (既定は native/GPUI)。5 秒の
  起動契約は実測で満たす (packaged 実測 3.8 秒、負荷依存の変動あり)。
- Windows 11 は flavor 未記録時 Electron が fallback。起動契約・corpus
  (gui/workflow) は Electron 経路で実機検証済み。IME の実機検証と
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
