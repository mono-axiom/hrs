# 架構決策紀錄索引（Architecture Decision Records）

本目錄收錄 `mono-axiom/hrs` 於 Phase 1.0 憲法凍結（M0）階段收斂之所有架構決策紀錄（ADR）。

## 命名與引用規範

1. **禁止流水號**：檔名與內文引用一律使用全小寫英文與連字號 `-` 連接的簡短語意短句（`kebab-case`，建議 2–5 個字），**禁止**使用四位數字流水號前綴或 `ADR-` 加數字格式之編號，以防多分支並行時撞號。
2. **YAML Frontmatter 必填欄位**：每份決策檔頂端必須包含 `id`（須與檔名主體完全一致）、`date`（ISO 8601 `YYYY-MM-DD`）、`status`（`accepted`／`superseded`）、`related_oq`（對應議題清單）、`supersedes`（若取代舊決策則填舊 slug，否則為 `null`）。
3. **引用格式**：在白皮書、規則檔或其他 ADR 中引用時，一律使用相對連結或語意 slug ID。
4. **同步維護**：新增、修改或取代任何決策檔時，必須同步更新本索引表與受影響之 [WHITEPAPER.md](../WHITEPAPER.md) 章節。

## 已定案決策清單

| 決策 ID（Slug） | 對應 OQ | 狀態 | 日期 | 摘要 |
| --- | --- | --- | --- | --- |
| [product-north-star](product-north-star.md) | `OQ-01` | `accepted` | 2026-12-26 | v0.1 主北極星鎖定為「宇宙規則培養皿／人工生命沙盒」；低 TVD 與 $d_{\text{eff}}$ 為軟加分，保留 `causal-logic-candidate` 標籤供 Phase 2 轉軌。 |
| [dual-track-cardinality](dual-track-cardinality.md) | `OQ-02` | `accepted` | 2026-12-26 | 採「守恆軌＋受限膨脹軌」雙軌搜尋與獨立排行榜；`EdgeLimitReached` 中性化、設 `E_warm`／`E_hard` 雙門檻與孤點保留。 |
| [single-rule-binary-arity](single-rule-binary-arity.md) | `OQ-03` | `accepted` | 2026-12-26 | 嚴守單規則 × 2 元有向邊（格式保留 `arity` 欄位）；鎖定雙軌首輪搜尋池、`2→4` 基準與枯竭後備順序。 |
| [graph-matching-semantics](graph-matching-semantics.md) | `OQ-04` | `accepted` | 2026-12-26 | 核心狀態採具獨立 `EdgeId` 之有向多重邊集合與可配單射；首輪搜尋濾網鎖定嚴格單射、無自迴圈、無範本重邊與 RHS 邊子圖弱連通。 |
| [batch-oldest-first-policy](batch-oldest-first-policy.md) | `OQ-05` | `accepted` | 2026-12-26 | 預設最大不重疊批次＋`Oldest-First` 全序鍵；明訂 ID 分配序、批內同步隔離、`SeededRandom` 前置排序與截斷語意。 |
| [causal-history-retention](causal-history-retention.md) | `OQ-06` | `accepted` | 2026-12-26 | `MetricsOnly`／`SlidingWindow(N=10,000)`／`Full` 三段留存；死邊真回收、$O(1)$ 統計、三態邊來源與 `TruncatedAncestor` 邊界。 |
| [canonical-rule-dedup](canonical-rule-dedup.md) | `OQ-07` | `accepted` | 2026-12-26 | 同步標準型＋反向對偶去重與嚴格恆等判定；區分 `NoInitialMatch`／`FrozenEarly`，標準籽圖反向封閉並標註 $R^{\text{rev}}$。 |
| [verification-thresholds-scoring](verification-thresholds-scoring.md) | `OQ-08` | `accepted` | 2026-12-26 | 標準平衡檔位、參數化爆炸判別、實驗 A–D 操作定義、Stage 2 權重與公式、`causal-logic-candidate`、效能基準與 Phase 1.3 出閘／退場。 |
| [observer-projection-sandbox](observer-projection-sandbox.md) | `OQ-09` | `accepted` | 2026-12-26 | 2D 增量穩定投影＋因果 DAG 焦點視窗＋分岔沙盒（含膨脹軌視覺隔離、私有雜湊定位備援、自迴圈容錯與 $R^{\text{rev}}$ 重啟）。 |
| [rust-determinism-stack](rust-determinism-stack.md) | `OQ-10` | `accepted` | 2026-12-26 | 6-Crate 全 Rust Workspace（`eframe/egui` 原生＋WASM 雙目標）、Clippy 靜態隔離、`SplitMix64` 位元級核心確定性、JSON／CSV 契約與 `MIT OR Apache-2.0`。 |
