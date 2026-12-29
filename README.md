# mono-axiom/hrs

單一公理超圖重寫遊戲引擎（Hypergraph Rewriting System, HRS）：在不預先寫入空間座標、物理公式或語意標籤的前提下，探索僅憑一套單一、局部、確定性的 2 元有向超圖重寫公理，能否湧現出空間拓撲、因果時間、類光錐傳播與穩定拓撲缺陷。

## 目前狀態

- **階段：** Phase 1.0 — 憲法凍結完成（`v1.0-frozen` / tag `spec-v1.0-frozen`）
- **下一階段：** Phase 1.1 — 無頭核心（6-Crate Rust Cargo Workspace；目前倉庫尚未包含程式碼實作）
- **授權條款：** `MIT OR Apache-2.0`

## 核心文件導覽

- [docs/WHITEPAPER.md](docs/WHITEPAPER.md) — 技術規格白皮書定案版（`v1.0-frozen`）
- [docs/adr/README.md](docs/adr/README.md) — 架構決策紀錄索引（10 份無流水號 `kebab-case` ADR）
- [AGENTS.md](AGENTS.md) — 憲法不變量（`INV-01 ~ INV-06`）、Crate 單向相依邊界與開發規範
- [docs/RESEARCH_NOTES.md](docs/RESEARCH_NOTES.md) — 外部生態調研、理論脈絡與 Phase 2.0 候選探針備忘（非規範性背景參考）

## 授權條款（License）

本專案採 **`MIT OR Apache-2.0`** 雙授權，使用者可任選其一遵循：

- [LICENSE-MIT](LICENSE-MIT) — MIT License（`Copyright (c) 2026 mono-axiom contributors`）
- [LICENSE-APACHE](LICENSE-APACHE) — Apache License, Version 2.0（`Copyright 2026 mono-axiom contributors`）

除非你另有明確聲明，凡提交至本倉庫之貢獻均預設採相同 `MIT OR Apache-2.0` 雙授權條款釋出。
