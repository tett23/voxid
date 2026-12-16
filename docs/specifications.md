# voxid 仕様書

この文書は、`voxid` の現在の振る舞いとリポジトリ構成を定義する。
未実装の機能は [docs/roadmap.md](roadmap.md) に記載し、ここには書かない。

## リポジトリ構成

リポジトリは単一の Rust クレートとして構成している。
現在の実装は最小限のスケルトンであり、音声処理および GUI の機能はまだ実装していない。

| パス | 役割 |
| --- | --- |
| `Cargo.toml` | クレート定義（名称 `voxid`、Rust edition 2024、ライセンス MIT） |
| `src/main.rs` | 最小限のエントリポイントとプレースホルダテスト |
| `docs/adr/` | Architecture Decision Record の格納先 |
| `docs/specifications.md` | 現在の振る舞いの仕様書 |
| `docs/roadmap.md` | 実装予定の項目と未決事項 |
| `.githooks/pre-commit` | `adr-guard pre-commit` を実行する Git フック |
| `.github/workflows/ci.yml` | 文書変更判定、ADR 検査、Rust ビルドとテストを実行する CI ワークフロー |
| `scripts/ci-docs-only.sh` | 文書のみの変更を判定するスクリプト |

## 現在の振る舞い

`src/main.rs` のバイナリを実行すると、標準出力へ `voxid` を出力して終了する。
テストスイートはプレースホルダの単体テストを 1 件のみ持つ。

## 技術前提

実装言語には Rust（edition 2024）を用いる。
GUI フレームワークには GPUI を用いる予定である。
音声処理はステレオを前提とする。
