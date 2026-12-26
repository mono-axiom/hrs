---
id: single-rule-binary-arity
date: 2026-12-26
status: accepted
related_oq:
  - OQ-03
supersedes: null
---

# 單一規則與 2 元有向超邊邊界（single-rule-binary-arity）

## 背景與問題（Context）

`hrs` 雖在概念模型上預留 $k$ 元有向超邊擴充性（`NFR-06`），但若在 v0.1 同步納入 3 元超邊或允許多規則組合，將導致枚舉空間呈數量級膨脹、匹配與同構去重複雜度劇增，並使 2D 投影辨識度下降。此外，`mono-axiom` 的哲學核心為驗證「單一公理」的湧現能力，需要在 v0.1 明確釘死規則數量與雙軌首輪簽名池。

## 決策內容（Decision）

v0.1 嚴格鎖定 **「單規則 × 2 元有向邊」（Single-Rule, Binary Directed Edge）**，對外資料契約預留未來 $k$ 元超邊擴充欄位。

### 雙軌首輪搜尋簽名池與枯竭後備

| 軌道 | 首輪主力池 | 基準對照 | 枯竭後備升級順序 |
| --- | --- | --- | --- |
| **受限膨脹軌** | `2→3`（恰引入 `1` 個新節點，且出現於 `>= 1` 條 RHS 邊） | 至少 `1` 條已知 `2→4` 流形基準規則（如 `{{x,y},{x,z}} -> {{x,z},{x,w},{y,w},{z,w}}`） | (1) 開啟無自迴圈／無規則內重邊之 `2→4`（1 新節點）→ (2) `3→4` 分層抽樣 |
| **守恆軌** | `3→3`（`0` 新節點；參數化枚舉所有弱連通 LHS 拓撲形狀） | `2→2` 全枚舉基準對照 | 放寬 `hrs-search` 首輪濾網（`injective = false` 或規則內重邊）→ `4→4` 分層抽樣 |

## 強制邊界與契約（Invariants & Contracts）

1. **嚴守單一公理與防過度設計**：每個宇宙嚴格限單條規則（Single-Rule），v0.1 不支援多規則組合。規則與快照 JSON 格式採有序節點陣列（如 `[u, v]`）並保留顯式 `arity` 欄位以滿足 `NFR-06`，但 v0.1 `hrs-rules` 驗證器強制 `arity == 2`；明確禁止在 `hrs-core` 提前實作通用任意 $k$ 元匹配引擎。
2. **受限膨脹軌新節點約束**：首輪 `2→3` 主池強制「每次重寫恰引入 `1` 個新節點，且該新節點至少出現於 `1` 條 RHS 邊中」，排除 `0` 新節點之 `2→3` 規則，避免極簡籽圖迅速密集成結或撞上樞紐上限。
3. **`2→4` 基準規則校準**：核心回歸與實驗 A 校準須納入至少一條已知 `2→4` 流形基準規則；主回歸基準固定為 `injective = true`，另設一組 `injective = false` 次要對照測試以驗證核心支援非單射與平行重邊／自迴圈情境（見 [graph-matching-semantics](graph-matching-semantics.md)）。
4. **守恆軌 LHS 參數化與孤點統計**：`3→3` 搜尋簽名池必須參數化列出所有弱連通 LHS 拓撲形狀（避免預設只測單一路徑而漏掉叉狀／星狀等 4 節點 3 邊樹型）。報表必須區分因舊 LHS 節點未被 RHS 提及而產生的孤點比例，且嚴禁自動清除孤點（`INV-06`）。
5. **與匹配語意解耦**：本決策不鎖死單射約束、平行重邊或自迴圈條件；相關語意與預設濾網統一由 [graph-matching-semantics](graph-matching-semantics.md) 規範。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：搜尋空間落在單機數分鐘內可掃描的規模；核心可針對 2 元邊高效實作增量匹配；2D 視覺呈現清晰。
- **代價**：3 元面片超邊原生生成的流形特性需留待 Phase 2.0 探索。

## 關聯決策（Related Decisions）

- [dual-track-cardinality](dual-track-cardinality.md)
- [graph-matching-semantics](graph-matching-semantics.md)
- [canonical-rule-dedup](canonical-rule-dedup.md)
- [verification-thresholds-scoring](verification-thresholds-scoring.md)
