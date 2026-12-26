---
id: batch-oldest-first-policy
date: 2026-12-26
status: accepted
related_oq:
  - OQ-05
supersedes: null
---

# 預設推進模式與最舊邊優先調度（batch-oldest-first-policy）

## 背景與問題（Context）

當多個合法匹配同時存在且共用邊時，推進模式（單事件 vs. 批次）與衝突消解順序會直接影響因果結構與吞吐量。尤其對於具對稱性的 LHS（例如 `{{x,y},{x,z}}`），同一組無序邊集合可能產生多種變數綁定並導致不同重寫結果，必須定義嚴格的**全序平手鍵（Total-Order Tie-Breaking Key）**以確保位元級確定性（`INV-04`）。

## 決策內容（Decision）

1. **預設推進模式**：`hrs-search` 與四大壓力實驗預設採用 **最大不重疊批次（Maximal Disjoint Batch）**；`hrs-core` 同時支援 **單事件步進（Single-Event Stepping）**，供 `hrs-observer` 與精細因果追蹤使用。
2. **預設衝突消解策略**：採用 **最舊邊優先（Oldest-First）**，全序鍵嚴格定義為：
   `(sorted_asc(consumed_EdgeIds), ordered_LHS_EdgeIds)`
   先依排序後消耗邊集合字典序升冪（保護最舊邊不被餓死），再依規則 LHS 宣告位置對應的有序邊 ID 元組確定性破除對稱綁定平手。
3. **因果偏移對照策略**：提供 **`SeededRandom`** 作為 `causal_drift_test`（「順序敏感度（TVD）」／`causal_stability_bonus` 探針識別字）的對照組策略。
4. **範圍邊界**：v0.1 明確不實作 `Earliest-Ready (FIFO)` 策略，避免無謂擴張範圍。

## 強制邊界與契約（Invariants & Contracts）

1. **單事件內部 ID 分配順序**：
   - 批內錄取之匹配依貪婪錄取順序分配單調遞增 `EventId`。
   - 單次重寫內部，新 `NodeId` 必須嚴格依規則新變數宣告順序分配；新 `EdgeId` 必須嚴格依規則 RHS 邊宣告順序分配，杜絕隱藏實作順序破壞 `INV-04`。
2. **批次同步隔離語意**：同一批次 $t$ 內新產生的邊不得在該批次內再參與匹配或消耗（一律延至批次 $t+1$ 才進入候選表）；單一匹配內部禁止重複消耗同一條 `EdgeId`。
3. **`SeededRandom` 確定性洗牌前置規範**：`causal_drift_test`（「順序敏感度（TVD）」／`causal_stability_bonus` 探針識別字）的隨機序對照組必須**先依同一條 `Oldest-First` 全序鍵完成標準排序**，再以 `SplitMix64` PRNG 洗牌（嚴禁直接洗牌內部容器走訪序），並於實驗報表完整記錄對照組隨機種子。
4. **雙門檻與批次截斷語意**（對齊 [dual-track-cardinality](dual-track-cardinality.md)）：
   - 受限膨脹軌暖機截斷 `E_warm` 於 **完整批次結束後** 首次滿足 `alive_edges >= E_warm && alive_edges <= E_hard` 時停下，進入實驗 B 擾動評估。
   - 批內貪婪錄取時，若錄取該筆匹配將使預測總邊數超過 `E_hard`，立即停止該批後續錄取，提交可確定重現的已錄取前綴，回傳 `StepStatus::EdgeLimitReached`，並於報表標記該批為截斷批（truncated batch）。
5. **跨推進模式預期說明**：「單事件步進」與「最大不重疊批次」僅各自保證位元級確定性（`INV-04`）；兩者因貪婪獨立集切片邊界不同，不保證產出相同演化軌跡。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：批次模式天然對應離散時間刻度與光錐波前；全序平手鍵徹底消除對稱 LHS 的非確定性；`Oldest-First` 降低舊邊長期飢餓風險；吞吐量顯著高於單事件。
- **代價**：最大不重疊批次本質為順序相依的貪婪極大獨立集，可能帶有輕微同步邊界效應；觀察者與研究人員可透過 `hrs-observer` 單事件模式與 TVD 指標交叉檢驗。

## 關聯決策（Related Decisions）

- [dual-track-cardinality](dual-track-cardinality.md)
- [graph-matching-semantics](graph-matching-semantics.md)
- [canonical-rule-dedup](canonical-rule-dedup.md)
- [rust-determinism-stack](rust-determinism-stack.md)
