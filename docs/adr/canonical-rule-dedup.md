---
id: canonical-rule-dedup
date: 2026-12-26
status: accepted
related_oq:
  - OQ-07
supersedes: null
---

# 同步標準型與反向對偶規則去重（canonical-rule-dedup）

## 背景與問題（Context）

離散規則枚舉若不做同構標準化，變數重新命名與邊排列會使搜尋空間暴增數十倍；若進一步加入反向對偶 `(u, v) <-> (v, u)` 去重，可再節省近半運算量，但同時隱藏兩個陷阱：

1. 若獨立標準化 LHS 與 RHS，會破壞變數對應關係並誤刪有效規則。
2. 若標準籽圖套件未對反向對偶封閉，將出叉規則去重成入叉規則後，可能在單一不對稱籽圖上因零初始匹配而被冤死淘汰。

此外，重寫系統的終止性在理論上不可判定，故應排除可能誤殺邊界湧現規則的靜態啟發式剪枝。

## 決策內容（Decision）

`hrs-search` 採用 **「同步同構正規化（變數置換＋邊序標準型）＋ 反向對偶去重」**，並強制搭配 **「標準籽圖套件反向封閉」** 與 `NoInitialMatch` 狀態區分；明確排除靜態啟發式終止／爆炸預剪枝。

## 強制邊界與契約（Invariants & Contracts）

1. **同步標準化與嚴格恆等判定**：
   - 標準型計算必須將 `(LHS, RHS)` 視為一對，**同步套用**「既有變數置換、新變數置換（若有）與全邊同步反轉旗標 `(u, v) <-> (v, u)`」後取字典序最小代表；嚴禁各自獨立標準化 LHS 與 RHS。
   - 恆等無操作規則（No-op）嚴格定義為：`num_new_vars == 0` 且在**同一組變數標號下** LHS 與 RHS 之邊多重集合完全相等。例如路徑反轉 `{(x,y),(y,z)} -> {(z,y),(y,x)}` 屬有效重寫，不得誤刪。
2. **區分 `NoInitialMatch` 與 `FrozenEarly`**：
   - `NoInitialMatch`：初始籽圖即無任何合法匹配（標記為結構不適用，**不計分、不懲罰淘汰**）。
   - `FrozenEarly`：曾至少觸發 `1` 次重寫，但在抵達評估終點前無可用匹配而凍結（淘汰）。
   - 膨脹軌極簡籽圖套件須涵蓋出叉、入叉與有向路徑等反向封閉形狀；單一 2 邊 LHS 規則僅針對具初始匹配的適用籽圖計分。
3. **反向封閉與 `EdgeId` 等價性誠實界定**：
   - 成對收錄之 `(S, S^rev)` 籽圖（例如 `random_2out` 配 `random_2in`）必須採 **「保留原 `EdgeId` 分配順序的全邊反轉複本」**，方能達成 `Oldest-First` 下的嚴格動態等價。
   - 若某籽圖採單一圖論自對偶設計（如 `10×10–14×14` 環面），必須在規格與報表中明確註記：在 `Oldest-First` 策略下僅保證拓撲覆蓋，不保證初始邊編號序逐位元等價。
4. **核心與枚舉器邊界**（對齊 [batch-oldest-first-policy](batch-oldest-first-policy.md)）：標準化與對偶去重僅發生於 `hrs-search` 產生代表規則階段；一旦規則定稿寫入檔案，`hrs-core` 必須嚴格依檔內實際宣告的 LHS／RHS 邊序執行，絕不暗中重排。
5. **Rule Atlas 反向對偶標記**：候選排行榜與 Rule Atlas 須明確註明每條代表規則同時涵蓋其全邊反向對偶 $R^{\text{rev}}$，並保留於 `hrs-observer` 以 $R^{\text{rev}}$ 重新初始化宇宙之能力（禁止運行中熱替換）。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：消除排列重複與近 50% 鏡像規則浪費；零靜態啟發式誤殺風險；避免排行榜充斥成對鏡像宇宙。
- **代價**：標準化實作需維護同步置換與反轉旗標；籽圖套件設計必須遵守成對反轉與適用性分流規則。

## 關聯決策（Related Decisions）

- [single-rule-binary-arity](single-rule-binary-arity.md)
- [graph-matching-semantics](graph-matching-semantics.md)
- [batch-oldest-first-policy](batch-oldest-first-policy.md)
- [observer-projection-sandbox](observer-projection-sandbox.md)
