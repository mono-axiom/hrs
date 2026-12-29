---
id: observer-projection-sandbox
date: 2026-12-26
status: accepted
related_oq:
  - OQ-09
supersedes: null
---

# 2D 增量投影除錯器與分岔實驗沙盒（observer-projection-sandbox）

## 背景與問題（Context）

無座標超圖在除錯過程中存在兩大風險：

1. **解碼視覺欺騙**：若每幀重新隨機初始化布局，劇烈翻轉會讓觀察者把渲染雜訊誤判成宇宙湧現行為。
2. **觀察者越界污染（`INV-05`）**：若允許使用者直接點擊修改執行中宇宙以觀察光錐，將破壞原宇宙確定性重播流。

同時，若在 v0.1 強行納入 3D 軌道攝影機、3D 弧線重邊與 3D 射線拾取，將大幅拉長 Phase 1.2 工期。

## 決策內容（Decision）

v0.1 `hrs-observer` 鎖定 **「2D 增量穩定投影 ＋ 因果 DAG 焦點視圖 ＋ 分岔實驗擾動（Fork & Flip Edge）沙盒」**，並以 **`eframe/egui` 原生桌面 ＋ `wasm32-unknown-unknown` 瀏覽器預覽雙目標**交付（支援無頭雲端透過本機 HTTP 伺服器即時互動預覽）；3D 投影視角明確延後至 Phase 2.0。

- **投影與穩定化**：採熱啟動增量力導向／彈簧布局（承襲上一幀座標、阻尼穩定），減輕跨幀翻轉；平行重邊以微曲弧線或重複度標記區分；孤點置於外圍停靠區不隱藏（`INV-06`）。
- **分岔沙盒（不污染原宇宙）**：暫停時使用者可點擊任一非自迴圈邊啟動「分岔光錐實驗」——複製對照／實驗雙副本，僅於實驗副本對目標 `EdgeId` 施加 `ExternalPerturbation`（預設反轉 `(u, v) -> (v, u)`），雙副本同步推進並呈現差異高亮。
- **基礎操作**：播放／暫停／調速、批次與單事件步進切換、載入規則／快照、匯出快照與分岔實驗差異摘要。

## 強制邊界與契約（Invariants & Contracts）

1. **膨脹軌分岔視覺隔離**（對齊 [verification-thresholds-scoring](verification-thresholds-scoring.md)）：
   - 守恆軌預設採同座標疊加差異高亮。
   - 受限膨脹軌因雙副本分歧後新 `NodeId` 各自遞增分配，**嚴禁直接依原始 `NodeId` 盲目疊圖**（會製造假波前跳動）；改以基準共用節點空間高亮並以獨立色標警示分歧新生節點，或切換為並排雙視圖（Side-by-Side）。
2. **新節點定位備援與私有雜湊**（對齊 `INV-04`、`INV-05`）：
   - 正常情況將新節點置於消耗邊端點質心加確定性微擾。
   - 找不到消耗邊端點時（如冷載入無日誌快照、`MetricsOnly` 模式或多批跳進），退回該新節點當下存活且已定位鄰居之質心；若仍無已定位鄰居則置於外圍停靠區。
   - 微擾必須由 `hrs-observer` 基於 `NodeId` 之**私有確定性雜湊**產生，嚴禁讀取或消耗 `hrs-core` 的 PRNG。
3. **自迴圈與多連通分量容錯**（對齊 [graph-matching-semantics](graph-matching-semantics.md)）：
   - 自迴圈 `(u, u)` 須以節點旁小迴環視覺化且不得崩潰；點擊時明確提示「反轉無操作」，不得靜默失敗。
   - 多連通分量須加入弱向心約束或分區擺放，防止斷開子圖因排斥力飛離視窗。
   - 節點拖曳／釘選屬**選配**之純唯讀視覺操作，絕不寫回模擬核心。
4. **分岔沙盒同步、終止、還原與 Rule Atlas 動作**：
   - 分岔瞬間雙副本鎖定相同 `UpdatePolicy`、推進模式與 PRNG 狀態；`ExternalPerturbation` 繼承原邊 `birth_depth` 且不計入常態 `total_events`。
   - 任一副本觸發 `Frozen`、`HubBlowup`、`EdgeLimitReached`、`EventLogLimitReached` 或 `MatchBudgetExceeded` 時，UI 必須明確顯示該副本狀態碼並停止推進。
   - 退出分岔必須完整還原分岔前凍結之原宇宙快照。
   - 支援匯出分岔實驗快照／差異摘要；載入 Rule Atlas 條目時支援 **「以反向對偶規則 $R^{\text{rev}}$ 重新初始化宇宙」**（禁止運行中熱替換規則）。
5. **視覺規模護欄與 DAG 焦點視窗**：
   - `SlidingWindow(N = 10,000)` 為記憶體緩衝上限；因果 DAG 視圖預設僅渲染近期焦點視窗（約最新 `200–500` 筆事件或選取事件之局部上下游，明確標示 `Seed`、`Event`、`ExternalPerturbation` 與 `TruncatedAncestor`）。
   - 2D 力導向布局採空間近似排斥與每幀迭代預算控制；`2,000` 邊 `>= 30 FPS` 參考目標適用於原生桌面建置，WASM 瀏覽器預覽共用相同每幀迭代預算與 `> 5,000` 邊唯讀視覺端節流護欄（嚴禁改變核心模擬步進語意）。WASM 建置以 Web File API／拖放載入與瀏覽器下載匯出取代原生 `std::fs` 檔案對話框。
6. **GUI 技術解耦**：視窗框架與語言堆疊統一由 [rust-determinism-stack](rust-determinism-stack.md) 定案。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：在 Phase 1.3 人工策展時能直接「戳一下宇宙看光錐」而不污染重播流；2D 畫面精準好點選、防視覺欺騙且效能可控。
- **代價**：需實作雙副本同步推進與膨脹軌分歧節點隔離呈現；3D 空間觀察留待 Phase 2.0。

## 關聯決策（Related Decisions）

- [product-north-star](product-north-star.md)
- [graph-matching-semantics](graph-matching-semantics.md)
- [causal-history-retention](causal-history-retention.md)
- [canonical-rule-dedup](canonical-rule-dedup.md)
- [verification-thresholds-scoring](verification-thresholds-scoring.md)
- [rust-determinism-stack](rust-determinism-stack.md)
