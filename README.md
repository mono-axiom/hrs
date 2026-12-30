# mono-axiom/hrs

單一公理超圖重寫遊戲引擎（Hypergraph Rewriting System, HRS）：在不預先寫入空間座標、物理公式或語意標籤的前提下，探索僅憑一套單一、局部、確定性的 2 元有向超圖重寫公理，能否湧現出空間拓撲、因果時間、類光錐傳播與穩定拓撲缺陷。

## 目前狀態

- **階段：** Phase 1.0–1.3 完工（全 6-Crate Workspace ＋ 全量雙軌探索與 6+1 策展定案，準備 **`v0.1.0`** 封版）
- **規格基線：** `v1.0-frozen` / tag `spec-v1.0-frozen`（[docs/WHITEPAPER.md](docs/WHITEPAPER.md)）
- **策展精選：** 6 條主發現池核心宇宙 ＋ 1 條純邊反轉機制對照組（[docs/CURATION_V0_1.md](docs/CURATION_V0_1.md)、[examples/v0.1-curated-atlas.json](examples/v0.1-curated-atlas.json)）
- **授權條款：** `MIT OR Apache-2.0`

## Workspace 架構（6 Crates）

| Crate | 職責 |
| --- | --- |
| `hrs-rules` | 規則與籽圖 JSON Schema（SemVer `1.x`）、`arity == 2` 與弱連通／變數邊界驗證、穩定型別 |
| `hrs-core` | 純整數確定性超圖重寫核心（`SplitMix64`、有向多重邊集合、最大不重疊批次＋`Oldest-First`、三段因果留存） |
| `hrs-metrics` | 唯讀實驗 A–D（湧現維度 $d_{\text{eff}}$／$R^2$、光錐擾動傳播、缺陷壽命追蹤、短循環與爆炸判別）、`causal_drift_test`、1-WL 雜湊與 Stage 2 評分 |
| `hrs-search` | 雙軌三層自動探索漏斗（同步標準型＋反向對偶去重、Stage 1 快篩、Stage 2 全套評測、`causal-logic-candidate` 標註、Rule Atlas／CSV 匯出） |
| `hrs-observer` | `eframe/egui` 唯讀 2D 除錯器、因果 DAG 焦點視窗與暫停 Fork & Flip 沙盒（原生桌面 ＋ `wasm32-unknown-unknown` 雙目標，僅經 JSON 載入 Rule Atlas） |
| `hrs-cli` | 無頭 CLI 入口（`validate`、`run`、`resume`、`probe`、`diff`、`search`、`export-atlas`） |

## 快速上手

### 1. 驗證工作區測試

```bash
cargo test --workspace
```

### 2. 驗證版控精選 Rule Atlas（6+1 條）

```bash
cargo run --release -p hrs-cli -- validate --atlas examples/v0.1-curated-atlas.json
```

### 3. 重現 Phase 1.3 全量雙軌規則探索

```bash
cargo run --release -p hrs-cli -- search \
  --track both \
  --out-dir out/v0.1-full-discovery \
  --threads 4
```

輸出檔案位於 `.gitignore` 忽略目錄 `out/v0.1-full-discovery/`（`search_report.json`、`rule_atlas.json`、`leaderboard_conservative.csv`、`leaderboard_bounded_expanding.csv`）。

### 4. 啟動 `hrs-observer`（原生桌面／WASM）

**原生桌面版：**

```bash
cargo run --release -p hrs-observer
```

**瀏覽器 WASM 版（需安裝 `trunk` 與 `wasm32-unknown-unknown` target）：**

```bash
rustup target add wasm32-unknown-unknown
# 例如安裝 trunk 0.22.3 後：
trunk serve --release --config crates/hrs-observer/Trunk.toml
# 或進入 crates/hrs-observer/ 目錄執行：
# trunk serve --release
```

開啟視窗後，可直接將 [examples/v0.1-curated-atlas.json](examples/v0.1-curated-atlas.json) 拖放至畫布，或透過左側 **JSON I/O → Import JSON... / Paste JSON...** 載入，並於 **Rule Atlas (7 entries)** 點選 `Init R`、`R^rev` 或 `R^rev+S^rev` 啟動探索。

## 核心文件導覽

- [docs/CURATION_V0_1.md](docs/CURATION_V0_1.md) — Phase 1.3 全量雙軌探索戰報、6+1 策展宇宙解讀與視覺抽檢紀錄
- [examples/v0.1-curated-atlas.json](examples/v0.1-curated-atlas.json) — v0.1.0 版控精選 Rule Atlas（可直接匯入 `hrs-observer`）
- [docs/WHITEPAPER.md](docs/WHITEPAPER.md) — 技術規格白皮書定案版（`v1.0-frozen`）
- [docs/adr/README.md](docs/adr/README.md) — 架構決策紀錄索引（10 份無流水號 `kebab-case` ADR）
- [AGENTS.md](AGENTS.md) — 憲法不變量（`INV-01 ~ INV-06`）、Crate 單向相依邊界與開發規範
- [docs/RESEARCH_NOTES.md](docs/RESEARCH_NOTES.md) — 外部生態調研、理論脈絡與 Phase 2.0 候選探針備忘（非規範性背景參考）

## 授權條款（License）

本專案採 **`MIT OR Apache-2.0`** 雙授權，使用者可任選其一遵循：

- [LICENSE-MIT](LICENSE-MIT) — MIT License（`Copyright (c) 2026 mono-axiom contributors`）
- [LICENSE-APACHE](LICENSE-APACHE) — Apache License, Version 2.0（`Copyright 2026 mono-axiom contributors`）

除非你另有明確聲明，凡提交至本倉庫之貢獻均預設採相同 `MIT OR Apache-2.0` 雙授權條款釋出。
