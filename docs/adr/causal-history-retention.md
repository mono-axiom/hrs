---
id: causal-history-retention
date: 2026-12-26
status: accepted
related_oq:
  - OQ-06
supersedes: null
---

# 三段因果歷史留存與邊來源標記（causal-history-retention）

## 背景與問題（Context）

固有因果深度（最長上游因果路徑）本身可透過在每條存活邊上維護整數欄位 `birth_depth` 以 $O(1)$ 增量更新，無須保留完整歷史 DAG。相對地，若在高速無頭搜尋中強制留存完整事件明細與死邊，將造成記憶體與配置開銷急劇膨脹；反之若在除錯器中缺少近期歷史，則無法呈現因果 DAG 視圖。

## 決策內容（Decision）

採用 **三段可配置因果歷史留存模式（Three-Tier Retention Modes）**：

| 模式 | 預設使用端 | 記憶體複雜度 | 留存內容 |
| --- | --- | --- | --- |
| **`MetricsOnly`** | `hrs-search`（無頭快篩） | $O(|E_{\text{alive}}|)$ | 不保存事件明細與因果邊；僅保留存活邊 `birth_depth`、來源標記與 $O(1)$ `CausalDagStats` 計數器。 |
| **`SlidingWindow(N)`** | `hrs-observer`（預設 `N = 10,000` 事件，可組態） | $O(|E_{\text{alive}}| + N)$ | 環形緩衝保留最近 `N` 筆事件與其因果邊；單批事件數超過 `N` 時直接保留最新 `N` 筆 `EventId` 並推進視窗下界。 |
| **`Full`** | Phase 1.1 短程回歸與精準匯出 | 有界上限 | 保留完整事件與因果 DAG，受硬上限 `max_full_event_log = 200,000` 保護。 |

## 強制邊界與契約（Invariants & Contracts）

1. **真實記憶體回收與 ID 單調性**：`MetricsOnly` 與 `SlidingWindow(N)` 必須真正回收已消耗死邊的底層儲存空間（使記憶體收斂於 $O(|E_{\text{alive}}|)$ 與 $O(|E_{\text{alive}}| + N)$，不得無限累積死邊），同時邏輯上的 `EdgeId` / `NodeId` / `EventId` 嚴格單調遞增且永不重用。
2. **$O(1)$ 因果統計與起算基準**：除存活邊 `birth_depth` 與全域 `max_causal_depth` 外，`MetricsOnly` 必須同步以 $O(1)$ 計數器維護 `total_events` 與 `total_causal_edges`（供直接推算平均扇入）。起算基準釘死為：
   - 初始籽邊 `birth_depth = 0`；
   - 新生成邊 `birth_depth = max(consumed.birth_depth) + 1`（首批重寫事件產生深度為 `1`）。
3. **三態邊來源標記與視窗邊界**：
   - 每條存活邊必須明確標記來源為 `Seed`、`Event(EventId)` 或 `ExternalPerturbation`（供實驗 B 與沙盒單邊擾動使用，不得偽裝為 `Seed` 或常態重寫事件）。
   - `ExternalPerturbation` 產生的邊繼承原被替換邊之 `birth_depth`，且**不計入**常態 `total_events`。
   - `SlidingWindow` 或載入未附帶完整日誌的快照時，若遇到早於視窗下界的 `EventId`，統一解析標示為 `TruncatedAncestor`（不得與 `Seed` 混淆）。
4. **`Full` 模式上限行為（嚴守 `INV-06`）**：`Full` 模式觸及硬上限 `max_full_event_log` 時，禁止靜默丟棄事件日誌；必須立即停止演化並回傳明確狀態碼 `StepStatus::EventLogLimitReached`。
5. **跨模式等價性與快照契約**：`birth_depth`、來源標記與留存模式純屬唯讀觀測中繼資料（嚴守 `INV-02`、`INV-05`），不得影響匹配或衝突消解。相同輸入於三種模式下執行，其最終存活拓撲、ID 序列與 `CausalDagStats` 必須完全位元一致（`INV-04`）。宇宙快照（FR-08）一律保存存活邊 `birth_depth`、來源標記、各 ID 游標與 `CausalDagStats`；事件視窗／明細列為可選附帶欄位。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：兼顧無頭高速枚舉、除錯器長時間不爆記憶體的培養皿觀測，以及短程完整追溯；快照續跑時因果深度與 ID 序列不斷鏈。
- **代價**：`SlidingWindow` 與 DAG 檢視器需正確呈現 `TruncatedAncestor` 斷鏈邊界。

## 關聯決策（Related Decisions）

- [batch-oldest-first-policy](batch-oldest-first-policy.md)
- [verification-thresholds-scoring](verification-thresholds-scoring.md)
- [observer-projection-sandbox](observer-projection-sandbox.md)
- [rust-determinism-stack](rust-determinism-stack.md)
