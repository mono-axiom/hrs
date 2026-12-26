---
id: graph-matching-semantics
date: 2026-12-26
status: accepted
related_oq:
  - OQ-04
supersedes: null
---

# 多重邊狀態、單射匹配與連通性語意（graph-matching-semantics）

## 背景與問題（Context）

平行重邊、自迴圈、單射（injective）匹配與 RHS 連通性彼此高度耦合：

- 若在狀態層強制簡單圖（合併重邊），會破壞守恆軌邊數守恆與因果血統唯一性，或迫使匹配檢查隱式負條件。
- 若允許非單射匹配，即使規則本身無 `(x, x)`，在 2-環上套用仍可能意外生成自迴圈。
- 若將搜尋層偏好的乾淨濾網直接寫死進核心驗證器，會剝奪未來啟用寬鬆後備池的擴充性。

## 決策內容（Decision）

採用 **「寬鬆多重邊核心 ＋ 嚴格首輪搜尋濾網」** 的分層語意：

1. **宇宙狀態（`hrs-core`）**：底層邊集為**有向多重集（Directed Multiset）**，每條邊擁有獨立且單調遞增的 `EdgeId`；允許狀態層存在平行重邊，絕不合併或以 `(u, v)` 鍵覆蓋。
2. **核心驗證邊界（`hrs-rules` / `hrs-core`）**：僅強制驗證 `arity == 2`、LHS 弱連通（`INV-03`）、變數邊界合法性，以及規則顯式宣告之 `injective: bool` 欄位；不強制無自迴圈、規則範本無重邊或 RHS 連通。
3. **首輪搜尋濾網（`hrs-search`）**：首輪主池組態鎖定：
   - `injective = true`（嚴格單射匹配）；
   - 規則 LHS／RHS 與所有標準初始籽圖均不含自迴圈 `(x, x)`；
   - 規則範本內部不含重複邊；
   - **RHS 邊子圖弱連通**（在膨脹軌中確保新節點必連回既有 LHS 節點）。

## 強制邊界與契約（Invariants & Contracts）

1. **基準規則與單射語意釘死**：Phase 1.1 之 `2→4` 基準規則回歸測試主回歸基準固定為 `injective = true`；另設一組 `injective = false` 次要對照測試，以驗證核心支援非單射與平行重邊／自迴圈情境，並於測試紀錄明確註記兩者及標準 Wolfram 非單射版本在出現平行邊時軌跡可能分歧，不得混淆。
2. **局部連通性與全域多連通分量容忍**：「RHS 邊子圖弱連通」僅約束局部替換塊自身，並不保證宇宙全域永遠維持單一連通分量（重寫仍可能切斷橋樑或遺留未提及的舊變數孤點）。`hrs-metrics` 與 `hrs-observer` 必須正確處理多連通分量與孤點（嚴守 `INV-06`）。
3. **無自迴圈封閉前提與後備容錯**：`hrs-search` 所有標準初始籽圖必須無自迴圈，且核心分配的新節點 ID 嚴格不重複，以確保首輪在數學上對無自迴圈封閉。然而 `hrs-metrics` 與 `hrs-observer` **不得寫死「絕不會出現 `(u, u)`」而崩潰**，以保留未來啟用 `injective = false` 後備開關的相容性。
4. **多重邊契約貫穿下游**：
   - `hrs-core`：候選匹配追蹤與 `Oldest-First` 消解一律以獨立 `EdgeId` 區分平行邊，不得僅用 `(u, v)` 鍵覆蓋。
   - `hrs-metrics`：光錐差異比對採邊多重集對稱差；1-WL 結構雜湊與度數統計均計入平行邊重複度。
   - `hrs-observer`（唯讀層）：必須以微曲弧線或重複度標記區分平行邊，避免視覺重疊誤導判讀。
5. **層級隔離**：`injective = true`、無自迴圈、規則範本無重邊與 RHS 邊子圖弱連通均屬於 `hrs-search` 組態濾網，嚴禁硬寫死進核心驗證器。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：精準守住守恆軌邊數與因果 DAG 唯一父邊血統；首輪搜尋有效剪除自迴圈退化與局部碎裂規則；保留未來一鍵切換寬鬆後備池的能力。
- **代價**：狀態索引、度數／1-WL 統計、光錐差異與 2D 渲染皆須原生支援平行重邊與多連通分量。

## 關聯決策（Related Decisions）

- [single-rule-binary-arity](single-rule-binary-arity.md)
- [batch-oldest-first-policy](batch-oldest-first-policy.md)
- [canonical-rule-dedup](canonical-rule-dedup.md)
- [observer-projection-sandbox](observer-projection-sandbox.md)
