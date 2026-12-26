---
id: dual-track-cardinality
date: 2026-12-26
status: accepted
related_oq:
  - OQ-02
supersedes: null
---

# 雙軌基數搜尋策略（dual-track-cardinality）

## 背景與問題（Context）

v0.1-draft 白皮書在基數策略上存在內部矛盾：

- 實驗 A（流形幾何湧現）要求「由極簡初始籽圖長出有限維度流形」，數學上只能由淨增邊／節點的膨脹型規則達成。
- FR-10 列出「規則網格、帶弦環、隨機稀疏圖」等中規模標準籽圖，適合邊數與節點池固定的守恆型規則。
- FR-07 與快篩層原本將「觸發總邊數上限」直接視為淘汰條件；若納入膨脹型規則，正常多項式生長終將觸及邊數上限，不應與指數爆炸混為一談。

## 決策內容（Decision）

v0.1 規則搜尋與實驗評測正式採用 **「雙軌搜尋」（Dual-Track Search）**，同時驗證「封閉培養皿長期演化」與「極簡籽圖空間湧現」：

1. **守恆軌道（Conservative Track）**：總邊數與節點池固定不增減；於中規模標準籽圖（約 200–400 邊）執行固定輪數，評估空間維持、動態活躍平衡、局部缺陷與光錐。
2. **受限膨脹軌道（Bounded-Expanding Track）**：允許淨增點／邊；由極簡籽圖生長至暖機目標規模後執行觀測與光錐擾動，並區分受控多項式生長與指數爆炸。

## 強制邊界與契約（Invariants & Contracts）

1. **狀態碼中性化與判讀分離**：`hrs-core` 回傳之 `StepStatus::EdgeLimitReached` 為中性資源事件，不代表錯誤或失敗。由 `hrs-search` 依軌道別賦予語意：
   - 守恆軌觸發 `EdgeLimitReached`：視為異常並淘汰。
   - 受限膨脹軌觸發 `EdgeLimitReached`：作為正常的規模評估截斷（或前綴截斷批，見 [batch-oldest-first-policy](batch-oldest-first-policy.md)）。
2. **受限膨脹軌的「爆炸 vs. 多項式」判別**：嚴禁僅憑「是否撞到邊數上限」判定爆炸。必須同步記錄從極簡籽圖抵達目標規模所需的世代數／因果深度，以及 `alive_edges >= 100` 區間內的成長曲線斜率與相鄰輪成長比值，並依規則理論最大單批成長倍率參數化閾值（精確公式見 [verification-thresholds-scoring](verification-thresholds-scoring.md)）。
3. **雙門檻預留實驗緩衝**：受限膨脹軌必須明確區分：
   - 暖機目標規模 `E_warm`（預設 `2,000` 邊）；
   - 安全硬上限 `E_hard`（預設 `20,000` 邊，必須滿足 `E_hard > E_warm`）。
   此緩衝確保實驗 B 在抵達 `E_warm` 並施加單邊擾動後，仍有足夠預算再演化固定 `k` 批。
4. **雙軌獨立排行與守恆孤點語意**：
   - `hrs-search` 必須分別產出守恆軌與受限膨脹軌兩份獨立排行榜，禁止強行混排單一總分。
   - 守恆軌定義為「總邊數與節點池不增減」；若演化過程中產生度數為 `0` 的孤點，**嚴禁自動清除**（嚴守 `INV-06`），並必須在報表額外列出 `active_node_ratio = |V_active| / |V_total|`。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：徹底解除實驗 A 與 FR-10 之間的規格衝突；同時涵蓋 Wolfram 式生長宇宙與封閉培養皿生態，大幅降低候選枯竭風險。
- **代價**：`hrs-search`、`hrs-metrics` 與實驗 A–D 必須明確維護兩套軌道停止條件與評估視窗，規格與報表結構略較單軌複雜。

## 關聯決策（Related Decisions）

- [product-north-star](product-north-star.md)
- [single-rule-binary-arity](single-rule-binary-arity.md)
- [batch-oldest-first-policy](batch-oldest-first-policy.md)
- [verification-thresholds-scoring](verification-thresholds-scoring.md)
