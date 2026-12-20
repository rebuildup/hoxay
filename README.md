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

## 開発

```bash
mise install
bun install
./scripts/dev.sh    # Bun bridge (:4738) + Vite dev server (:5737) — ブラウザ開発
bun run desktop:dev # Electron 開発 (Vite dev URL を読む)
bun run desktop     # Electron 本番相当 (build + desktop:build + electron .)
```

品質ゲート: `./scripts/ci.sh`

## 導入 (macOS / Windows 11)

`rebuildup/pc-setup` が導入の正本 (Issue で追跡)。インストール/更新/
ロールバックは `v*` タグまたはフル SHA を対象に、ビルドして配置する。
常駐サービスや別途のブリッジサーバーは持たない — アプリが herdr に直接
接続する。

### macOS

```bash
# 既定 (native / GPUI shell)
rebuildup/pc-setup/components/hoxay/install.sh

# Electron へ明示的に切り替える (Web fallback)
rebuildup/pc-setup/components/hoxay/install.sh --flavor electron
```

flavor は導入時に記録され、`update.sh` と `rollback.sh` は記録された
flavor を維持する (更新が暗黙に backend を変えない)。`--flavor native`
は GPUI shell (`herdr-ui`)、`--flavor electron` は Chromium ベースの
デスクトップアプリ (Main プロセスが herdr に直接接続し `dist/` を
`file://` で読み込む)。

### Windows 11

```powershell
rebuildup/pc-setup\components\hoxay\install.ps1
```

Windows の導入経路は Electron の 1 系統のみ (native/GPUI の Windows
bundle は未整備 — Issue #744)。

### 対応状況の要約

| OS | backend | 状態 |
| --- | --- | --- |
| macOS (arm64) | native (GPUI) | 既定 |
| macOS (arm64) | Electron | 明示 opt-in |
| macOS (arm64) | CPUI | 明示 opt-in — v0.10.0 の機能単位 (Core workflow)。層ゲート・RC 検証は freeze SHA で実施 (#1081/#1474) |
| Windows 11 | Electron | 既定 |

macOS の native 経路は v0.9.0 で正規化され、herdr 未起動状態からの
自動起動・接続 (ADR-0039) を含む。macOS Intel は未検証。

### 既知の制約

- macOS の Electron 経路は明示 opt-in (既定は native/GPUI)。5 秒の
  起動契約は実測で満たす (packaged 実測 3.8 秒、負荷依存の変動あり)。
- Windows 11 の Electron 経路は既定。起動契約・corpus (gui/workflow) は
  実機で検証済み。IME の実機検証と `tui`/`native` corpus
  leg は未実施 (POSIX 依存のため Windows 未対応)。OSC 52 clipboard /
  BEL は herdr 側の配送経路がなく現状 end-to-end で動作しない
  (issue #1101、既知の制約)。

## ドキュメント

- `AGENTS.md` — エージェント向け常時契約 (bridge invariants / design invariants)
- `docs/release-spec.md` — 次の release train の OS × backend × 配布経路の行列と受入契約
- `docs/adr/` — 設計決定記録
- `docs/upstream.md` — 参照した上流コミットの固定
- `constitution/`, `organization/` — project-init の運用モデル
