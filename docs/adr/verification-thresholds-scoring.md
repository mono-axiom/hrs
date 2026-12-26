---
id: verification-thresholds-scoring
date: 2026-12-26
status: accepted
related_oq:
  - OQ-08
supersedes: null
---

# 驗證門檻、評分公式與出閘標準（verification-thresholds-scoring）

## 背景與問題（Context）

v0.1-draft 白皮書的多項資源上限、壓力實驗操作定義、Stage 2 評分權重、`causal-logic-candidate` 門檻、`NFR-04` 效能基準與 Phase 1.3 出閘條件均停留在定性區間。同時審查發現數個關鍵數學陷阱：

- 極簡籽圖初期僅 2–10 條邊時，單點度數佔比天然偏高，須設最小生效邊數護欄。
- 從 $E_0 = 2$ 出發之 `2→3` 規則單批理論最大倍率僅 `1.5`（17 批極限約 1,971 < 2,000），固定 `< 15` 批與 `> 1.8` 倍率會完全漏網爆炸判別。
- 膨脹軌雙副本分歧後新生 `NodeId` 各自遞增，若直接取聯集圖量測光錐會產生假蟲洞。

## 決策內容（Decision）

鎖定 **「標準平衡檔位（Standard Balanced Profile）」** 作為 v0.1 基準預設值（**全部閾值須支援透過組態檔覆寫**），搭配培養皿主權重與量化驗收紅線。

### 1. 資源安全煞車與短週期偵測

| 參數 | v0.1 預設值 | 觸發條件／狀態碼 |
| --- | --- | --- |
| `E_warm` | `2,000` | 受限膨脹軌暖機目標（完整批次結束後首次達到且 `<= E_hard`）。 |
| `E_hard` | `20,000` | 全域安全硬上限，回傳中性狀態碼 `StepStatus::EdgeLimitReached`。 |
| `max_hub_ratio` | `0.20` | `max(in_deg + out_deg) / alive_edges > 0.20`（僅於 `alive_edges >= 100` 生效），回傳 `StepStatus::HubBlowup`。 |
| `max_backtrack_steps` | `50,000` | 單步回溯搜尋展開預算（防零匹配卡死），回傳 `StepStatus::MatchBudgetExceeded`（診斷子原因 `BacktrackStepsExceeded`）。 |
| `max_candidates_per_step` | `50,000` | 單步暫存候選上限（防記憶體溢位），回傳 `StepStatus::MatchBudgetExceeded`（診斷子原因 `CandidateCapExceeded`）。 |
| `max_full_event_log` | `200,000` | `Full` 留存模式事件硬上限，回傳 `StepStatus::EventLogLimitReached`。 |
| 短週期視窗 `W` | `32` 批 | 確定性 3 輪 1-WL 無標籤結構雜湊（計入平行重邊重複度）於滑動視窗內重複。 |

### 2. Stage 1 雙軌快篩

- **守恆軌**：標準籽圖約 `200–400` 邊（如 `10×10–14×14` 環面、對稱帶弦環、成對反向隨機稀疏圖）；執行 `200` 批。淘汰 `FrozenEarly`、`HubBlowup`、`MatchBudgetExceeded`、`EdgeLimitReached`（守恆軌異常）或短週期（`W = 32`）。
- **受限膨脹軌**：於具初始匹配之適用極簡籽圖執行，上限 `200` 批抵達 `E_warm = 2,000`。淘汰 `FrozenEarly`、`HubBlowup`、`MatchBudgetExceeded`、短週期（`W = 32`），或**參數化指數爆炸**：
  - 僅於 `alive_edges >= 100` 區間啟用；
  - 令規則理論最大單批成長倍率 $r_{\max} = |RHS| / |LHS|$（如 `2→3` 為 `1.5`、`2→4` 為 `2.0`）；
  - 若連續 `5` 批相鄰邊數比 $E_{t+1} / E_t > 1 + 0.70 \cdot (r_{\max} - 1)$（即 `2→3` 為 `> 1.35`、`2→4` 為 `> 1.70`），**或**在 $E \ge 100$ 區間內指數擬合顯著優於多項式擬合（$R^2_{\text{exp}} > R^2_{\text{poly}} + 0.05$ 且倍增所需批數 $< \lceil 2.0 / \log_2 r_{\max} \rceil$），則判為指數爆炸淘汰。

### 3. 四大壓力實驗操作定義

- **實驗 A（流形幾何湧現）**：以 `SplitMix64` 於最大弱連通分量 `V_lcc` 確定性抽樣 `min(64, |V_lcc|)` 節點，做無向 BFS（跳距計算忽略平行重邊重複度）；於未飽和半徑區間（$r \ge 2$ 且 $N(r) \le 0.5 |V_{\text{lcc}}|$，至少需 `3` 個有效半徑點）對 $\ln N(r)$ vs $\ln r$ 線性迴歸得 $d_{\text{eff}}$ 與 $R^2$；若有效半徑點 `< 3`，JSON 報告必須輸出 `d_eff = null`、`R² = null`（嚴禁偽造數值）且 `manifold_geometry_bonus = 0.0`；同步輸出 `lcc_ratio = |V_lcc| / |V_active|`。`d_eff ∈ [1.5, 3.5]` 與 `R² >= 0.85` **僅為加分條件，非硬淘汰**。
- **實驗 B（光錐與局部擾動）**：
  - 暖機點：守恆軌第 `100` 批末；膨脹軌首次 `alive_edges >= E_warm`（且 `<= E_hard`）之完整批末。
  - 中央邊選取（無座標確定性）：於 `V_lcc` 內選取對抽樣節點具最小偏心率／平均 BFS 距離之節點，平手取最小非自迴圈關聯 `EdgeId`（嚴格排除 `(u, u)`）。
  - 擾動與視窗：複製雙副本，對實驗副本施加 `ExternalPerturbation` 反轉 `(u, v) -> (v, u)`。膨脹軌視窗固定 `k = 20` 批；守恆軌採動態視窗 `k_eff = min(20, max(5, floor(0.6 * D_lcc)))` 並量測早期波前速度 `R_front(t) / t`。其中 `D_lcc` 定義為：`|V_lcc| <= 512` 時採全圖精確無向 BFS 直徑；`|V_lcc| > 512` 時採確定性 `SplitMix64` 抽樣 `min(64, |V_lcc|)` 之最大偏心率作為估計值，並於報表標記 `estimated`。
  - 量測空間：邊多重集對稱差 $|\Delta E(t)|$ 與波前最大跳距 `R_front(t)` **一律以基準副本之分岔前共用節點空間量測**（嚴禁於膨脹軌直接取雙副本原始 ID 聯集圖以防假蟲洞）；分岔後新生分歧節點另行計數並於報表標註編號錯位影響。
  - 硬門檻（可組態預設值）：禁止非局部級聯與瞬時全圖污染——有效視窗（膨脹軌 `k = 20`、守恆軌 `k_eff`）內若已覆蓋邊比例 `>= 0.80`，或早期檢查點 `t_early = max(1, min(5, k_eff))` 之平均波前速度 `R_front(t_early) / t_early > 3.0` 跳／批，判定為非局部級聯污染淘汰（註記：最大不重疊批次之貪婪平手可能產生跨規則半徑的骨牌級聯，`3.0` 屬初始可調線）。
- **實驗 C（拓撲缺陷存活）**：每批偵測稀有高密度局部連通團塊——成員節點參與無向 3-環，**或**總度數嚴格大於 `median + 2σ`（當 `σ == 0` 時安全退回僅採 3-環條件），且**單一團塊**規模佔 `|V_active| < 15%`。跨批以節點集合 Jaccard `>= 0.30` 追蹤；「期間有重寫互動」定義為該團塊關聯 `EdgeId` 集合跨批有變動（**100% 相容 `MetricsOnly`，無須事件日誌**）。連續存活 `L >= 10` 批且具重寫互動者計為穩定缺陷。
- **實驗 D（樞紐與短週期耐壓）**：守恆軌 `1,000` 批；膨脹軌執行至 `E_hard = 20,000` 或 `500` 批（先到即停）。

### 4. Stage 2 雙軌獨立評分與正規化公式（滿分 100）

| 子指標 | 權重 | 映射到 `[0, 1]` 之明確公式與防灌爆上限 |
| --- | --- | --- |
| `active_balance` | **`25%`** | 對 `active_saturation`（膨脹軌**僅於 `alive_edges >= 100` 後**納入平均）採梯形映射：`[0.10, 0.25]` 平台為 `1.0`，線性遞減至 `0.0`（左）與 `>= 0.50`（右）處為 `0.0`。 |
| `defect_persistence` | **`25%`** | `0.5 * min(1.0, longest_defect_life / 50.0) + 0.5 * min(1.0, stable_defect_count / 5.0)`（封頂防碎團塊數量灌爆）。 |
| `light_cone_locality` | **`20%`** | 若 `|ΔE| == 0` 為 `0.0`；否則 `clamp(1.0 - covered_ratio_end / 0.80, 0.0, 1.0) * clamp(1.0 - max(0.0, mean_front_speed - 1.5) / 2.5, 0.2, 1.0)`。 |
| `manifold_geometry_bonus` | **`15%`**（軟加分） | `dim_score * r2_score * lcc_ratio`；其中 `dim_score` 於 `[1.5, 3.5]` 為 `1.0` 並線性遞減至 `0.5`／`4.5` 為 `0.0`，`r2_score = clamp((R² - 0.50) / 0.35, 0.0, 1.0)`。若實驗 A 有效半徑點 `< 3`，JSON 報告輸出 `d_eff = null`、`R² = null`（不偽造數值）且本項固定為 `0.0`。 |
| `causal_stability_bonus` | **`15%`**（軟加分） | `clamp(1.0 - tvd_mean / 0.50, 0.0, 1.0)`；`tvd_mean` 取**固定 3 組對照種子**平均值（預設 `["0x0000000000000001", "0x0000000000000002", "0x0000000000000003"]`；守恆軌於 Stage 1 結束點 `batch = 200` 比對，若提前終止則以實際終止批計算並於報表揭露；膨脹軌於 `Oldest-First` 抵達 `E_warm` 的同一批數截面比對）。 |

- **多籽圖彙總與報表留存**：以適用籽圖算術平均作為總分排序依據，JSON 報表同時保存 `min`、`median`、五項原始指標、五項正規化子分數與當次權重組態（支援離線重排與 Pareto 檢視）。
- **確定性排序鍵**：排行榜一律按 `(total_score desc, canonical_rule_key asc)` 排序（規則層級平行完工序不得影響輸出順序）。

### 5. `causal-logic-candidate` 標籤門檻（三項同時滿足）

1. 固定 3 組對照種子平均 **`TVD <= 0.10`**（種子值記錄於報表）。
2. 有限光錐且於有效視窗末**已覆蓋率 `< 0.60`**（即未波及比例 `> 40%`）且具非零有限波前推進。
3. 實驗 C 偵測到 **`>= 1` 類**連續存活 **`L >= 10` 批**且具重寫互動之動態局部缺陷。

### 6. `NFR-04` 參考硬體效能基準

- 參考環境：現代 8 核桌面 CPU、規則層級平行執行。此為**基準測試目標，非 CI 硬失敗紅線**。
- 首輪單軌 Stage 1 快篩壁鐘目標 **`<= 5 分鐘`**（單規則 × 單籽圖 200 批中位耗時 `< 50 ms`；由預算上限防止尾端慢規則拖垮總時間）。
- `hrs-observer` 於 **`2,000` 活躍邊**下預設檢視 UI 渲染與操作回應 **`>= 30 FPS`**（`> 5,000` 邊允許於唯讀視覺端降低布局迭代頻率，嚴守 `INV-05`）。

### 7. Phase 1.3 出閘標準與枯竭退場機制

- 各軌匯出前 `10–30` 條至 Rule Atlas。
- **通過條件**：雙軌**合計至少 `3` 條**（不設單軌最低配額）完成實驗 A–D 全套量測、滿足硬性條件（實驗 D 無失控／樞紐／短循環；實驗 B 非瞬時全圖污染），並經人工於 `hrs-observer` 策展確認。實驗 A（$d_{\text{eff}}$、$R^2$）與實驗 C 維持加分與策展依據，嚴禁暗中改回硬淘汰。
- **枯竭退場**：若主池與 [single-rule-binary-arity](single-rule-binary-arity.md) 全部後備池掃描完畢仍不足 `3` 條，必須輸出完整淘汰分布與診斷報告交由人工決策（禁止無限補篩或私下放寬門檻）。

## 強制邊界與契約（Invariants & Contracts）

- 所有閾值、權重與對照種子組必須由外部組態驅動並回寫至報表 JSON，禁止寫死不可審計常數。
- 指標計算不得讀取或修改核心 PRNG；BFS 抽樣一律使用獨立確定性 `SplitMix64` 實例。
- 禁止於 `hrs-metrics` 或 `hrs-observer` 將軟加分項暗中提升為硬淘汰。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：消除全部定性模糊描述；修補 `2→3` 爆炸判別漏洞與膨脹軌光錐假蟲洞問題；所有指標 100% 支援 `MetricsOnly` 無頭高速篩選與跨版本回歸比對。
- **代價**：線性加權總分仍包含先驗偏好，但透過保存原始指標與子分數供離線重排與 Pareto 檢視加以緩解。

## 關聯決策（Related Decisions）

- [product-north-star](product-north-star.md)
- [dual-track-cardinality](dual-track-cardinality.md)
- [single-rule-binary-arity](single-rule-binary-arity.md)
- [causal-history-retention](causal-history-retention.md)
- [observer-projection-sandbox](observer-projection-sandbox.md)
- [rust-determinism-stack](rust-determinism-stack.md)
