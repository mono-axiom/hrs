---
id: product-north-star
date: 2026-12-26
status: accepted
related_oq:
  - OQ-01
supersedes: null
---

# 終極產品形態與評估北極星（product-north-star）

## 背景與問題（Context）

`mono-axiom/hrs` 的核心命題是在不預設座標、物理公式或語意標籤的前提下，驗證單一局部超圖重寫公理能否湧現空間拓撲、因果時間、類光錐傳播與穩定局部結構。不同的產品終極形態會直接改變三層規則過濾漏斗的評分權重、硬淘汰條件與除錯器互動重心：

- 若鎖定「拓撲邏輯／因果解謎」，必須強制低 TVD（近似因果不變性）與極乾淨訊號，小規模 2 元規則池容易枯竭。
- 若鎖定「非歐空間敘事探索」，則幾乎綁定大尺度流形幾何收斂與 3D 觀察視角，局部「實體互動」湧現較弱。
- 若鎖定「宇宙規則培養皿／人工生命沙盒」，則可優先尋找長期自持、具穩定動態缺陷與有限光錐的候選宇宙，大幅提高 v0.1 首輪淘金成功率。

## 決策內容（Decision）

將 `hrs` v0.1 的主北極星鎖定為 **「宇宙規則培養皿／人工生命沙盒」（Artificial Life / Universe Petri Dish）**：

1. **評分導向**：三層規則過濾漏斗優先獎勵長期動態活躍平衡、可跨代存活的局部拓撲缺陷與有限光錐局部性。
2. **軟加分指標**：低 TVD（近似因果不變性）與有效維度收斂（$d_{\text{eff}}$ 落在有限區間且具足夠擬合度）於 v0.1 列為 **「加分與輔助觀測指標」**，不設為硬淘汰門檻。
3. **保留 Phase 2 轉軌彈性**：本次決策僅鎖定 v0.1 的預設評分權重，不排除未來轉向「拓撲邏輯／因果機械」玩法。

## 強制邊界與契約（Invariants & Contracts）

- **`causal-logic-candidate` 候選標籤**：在三層漏斗輸出報表與 Rule Atlas 中，必須替同時滿足「低 TVD、乾淨有限光錐、穩定動態局部缺陷」的倖存規則額外標記 `causal-logic-candidate`（精確量化門檻見 [verification-thresholds-scoring](verification-thresholds-scoring.md)）。
- **因果檢視能力保留**：`hrs-observer` 除批次推進外，必須保留單步事件推進與因果 DAG 檢視能力（見 [batch-oldest-first-policy](batch-oldest-first-policy.md) 與 [observer-projection-sandbox](observer-projection-sandbox.md)）。
- **防亂麻圖偏置**：雖不將 $d_{\text{eff}}$ 列為硬淘汰，仍保留幾何加分項與最大連通分量佔比（`lcc_ratio`），避免排行榜完全被缺乏空間結構的糾纏亂麻圖佔滿。
- **憲法遵守**：評估指標與標籤皆屬於唯讀觀測層（`INV-05`），不得回傳影響模擬核心演化。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：顯著降低 v0.1 候選規則枯竭風險；報表同時保留原始指標與 `causal-logic-candidate` 標籤，讓 Phase 2 轉向因果機械或空間探索時不需重跑整個枚舉。
- **代價**：v0.1 產出的候選宇宙不保證皆具備高度可預測的邏輯閘或明確通關目標，需搭配人工於 `hrs-observer` 進行策展篩選。

## 關聯決策（Related Decisions）

- [dual-track-cardinality](dual-track-cardinality.md)
- [batch-oldest-first-policy](batch-oldest-first-policy.md)
- [verification-thresholds-scoring](verification-thresholds-scoring.md)
- [observer-projection-sandbox](observer-projection-sandbox.md)
