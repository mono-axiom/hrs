# 單一公理超圖重寫遊戲引擎（mono-axiom/hrs）技術規格白皮書

* **所屬組織／倉庫：** `mono-axiom` / `mono-axiom/hrs`
* **文件版本：** `v1.0-frozen`（Phase 1.0 憲法凍結定案版）
* **文件定位：** 系統需求與架構定案規格書（Specification Only；不含程式碼與實作檔）
* **核心範式：** 超圖重寫系統（Hypergraph Rewriting System, HRS）
* **授權條款：** `MIT OR Apache-2.0`（詳見 [rust-determinism-stack](adr/rust-determinism-stack.md)）
* **配套治理文件：** [決策紀錄索引](adr/README.md) ｜ [Agent 規範](../AGENTS.md)

---

## 1. 執行摘要與願景（Executive Summary & Vision）

### 1.1 專案背景與核心命題

當代多數強調「真實感」的沙盒或模擬遊戲，仍仰賴工程師針對物理、流體、化學、材料與人工智慧分別設計多套子系統，再以預先定義的物件類別（方塊、材質、剛體、道具配方）加以拼裝。這類做法雖能兼顧手感與效能，卻在底層預設了空間網格、物質種類與互動上限。

本專案（以下簡稱 **hrs**，隸屬 `mono-axiom` 組織）旨在驗證一條替代路徑：**能否不預先寫入空間座標、物理公式或材質標籤，僅憑一套單一、局部、確定性的超圖重寫公理，讓空間拓撲、因果時間、類光錐傳播與穩定結構（可視為「物質」或「現象」）自底層湧現？** 本規格僅涵蓋 `hrs` 範式；跨範式共用原則將於未來需要時獨立抽出。

### 1.2 產品北極星與 v0.1 定位

依 [product-north-star](adr/product-north-star.md)，v0.1 主北極星定案為 **「宇宙規則培養皿／人工生命沙盒」（Artificial Life / Universe Petri Dish）**：

- 三層規則過濾漏斗優先尋找具備長期動態活躍平衡、穩定局部拓撲缺陷與有限光錐局部性的候選宇宙。
- 低順序敏感度（低 TVD，近似因果不變性）與有效維度收斂（$d_{\text{eff}}$ 落在有限區間）列為**加分與輔助觀測指標**，不作為硬淘汰門檻，以降低候選枯竭風險並避免亂麻圖壟斷排行榜。
- 報表額外標記 `causal-logic-candidate` 標籤，且除錯器完整保留單步事件推進與因果 DAG 檢視能力，為 Phase 2 轉向「拓撲邏輯／因果機械」玩法保留彈性。

### 1.3 v0.1 階段目標

1. 建立一套嚴格遵守公理純淨度的**無頭（Headless）離散演化核心**，支援位元級跨平台確定性重播、多重邊狀態與三段因果歷史留存。
2. 建立一組**量化觀測指標與四大壓力測試**，客觀判定一條規則是否具備空間感、局部光錐、穩定缺陷與長期耐壓性。
3. 建立一套**雙軌離散規則自動枚舉與三層過濾漏斗**（守恆軌＋受限膨脹軌），從有限規則空間中篩出值得人眼深入觀察的候選宇宙。
4. 建立一個與模擬核心完全解耦的**唯讀 2D 雙視圖除錯器與分岔實驗沙盒**，將無座標的超圖狀態與因果歷史翻譯為人類可判讀且不污染重播流的視覺介面。

### 1.4 明確非目標（Non-Goals for v0.1）

為了控制探索風險，以下項目明確排除於 v0.1 交付範圍外：

* 不追求寫實 3D 繪圖、光影渲染、音效合成、3D 投影視角或擬真機械手感（3D 視角列為 Phase 2.0）。
* 不實作通用任意 $k$ 元核心匹配引擎、多規則組合（Multi-Rule Sets）或 `Earliest-Ready (FIFO)` 調度策略。
* 不實作動態粗粒化編譯器（將穩定拓撲團塊壓縮為複合巨節點）——列為 Phase 2.0 擴充介面。
* 不內建任何劇情腳本、任務系統、背包合成表、預設角色控制或跨網路即時對戰同步。

---

## 2. 核心哲學與系統公理（Axioms & Invariants）

以下六條不變量（Invariants）構成系統的「宇宙憲法」；任何功能擴充、最佳化或除錯工具皆不得違反：

| 編號 | 名稱 | 規格定義 | 違反判定範例 |
| --- | --- | --- | --- |
| **INV-01** | **無內建幾何座標** | 系統底層狀態不得包含任何空間座標、角度、距離、速度或加速度欄位；所有「遠近」僅能由圖拓撲連通與跳數定義。 | 在節點上附加 `x, y, z` 供重寫規則讀取或判定。 |
| **INV-02** | **無硬編碼語意標籤** | 系統不得定義材質、元素、生物或狀態類別（如石頭、水、火、玩家）；所有差異只能源自拓撲結構形狀。`birth_depth` 與邊來源標記純屬唯讀觀測中繼資料，不得參與規則匹配。 | 在邊或節點上新增 `kind`、`weight` 或 `color` 影響規則觸發。 |
| **INV-03** | **嚴格局部性** | 單次重寫僅能匹配並改動與規則左側樣式（LHS）直接相連的局部弱連通有界子圖；禁止全域條件觸發。 | 規則依賴「全圖總邊數達到閾值」或跨遠端節點直接連線。 |
| **INV-04** | **確定性重播** | 相同規則、相同初始籽圖、相同更新策略、相同推進模式與相同隨機種子，跨作業系統／CPU 架構多次執行必須產生完全位元一致的存活拓撲、ID 序列、`CausalDagStats` 與事件序列。 | 因 `HashMap` 迭代順序、`usize` 雜湊、溢位差異或執行緒完工序導致重跑結果不同。 |
| **INV-05** | **觀察者唯讀隔離** | 幾何投影、渲染、統計分析、指標計算、UI 節流與未來的任務／記分層，對核心宇宙狀態僅具唯讀權限，不得寫回或消耗核心 PRNG。 | 力導向視覺布局或微擾雜湊讀取核心 PRNG 或反向決定重寫順序。 |
| **INV-06** | **無特例補丁與資源邊界** | 禁止為特定異常現象加入規則外的條件式修補（如手動清孤點、強制邊界反彈、靜默丟棄事件日誌或靜默轉型不相容 JSON 主版本）；核心須在超出資源上限時優雅中止並回傳明確中性狀態碼。 | 出現孤點或超級樞紐時偷偷刪邊，而非回報狀態碼並保留原狀。 |

> **受控例外說明（`ExternalPerturbation`）：** 僅在「實驗 B 光錐探針」與「`hrs-observer` 分岔沙盒」模式下，允許外部對**獨立複製的實驗副本**施加一次性明確擾動事件（預設為反轉單一非自迴圈邊 `(u, v) -> (v, u)`）。該邊必須顯式標記為 `ExternalPerturbation`、繼承原邊 `birth_depth`、不計入常態 `total_events`，且絕不影響原宇宙副本。

---

## 3. 領域概念模型（Conceptual Domain Model）

本章定義系統抽象實體與精確語意（對應 [single-rule-binary-arity](adr/single-rule-binary-arity.md)、[graph-matching-semantics](adr/graph-matching-semantics.md)、[batch-oldest-first-policy](adr/batch-oldest-first-policy.md) 與 [causal-history-retention](adr/causal-history-retention.md)）：

* **基元節點（Node）：** 宇宙中不可分割的最小識別個體，具備全域唯一且單調遞增、永不重用的 `NodeId`（定寬 `u64`）；無座標、無屬性、無語意類型。演化產生的度數為 `0` 之孤點一律保留，嚴守 `INV-06`。
* **有向關係邊（Edge / Hyperedge-Ready）：** 底層狀態為**有向多重邊集合（Directed Multiset）**，允許平行重邊。每條邊具備：
  * 唯一且單調遞增、永不重用的 `EdgeId`（`u64`）；平行重邊以 `EdgeId` 區分，絕不以 `(u, v)` 覆蓋。
  * 有序節點陣列（對外格式含 `arity` 欄位以預留 $k$ 元擴充；v0.1 驗證器強制 `arity == 2`，即 `(u, v)`，禁止提前實作通用 $k$ 元核心匹配）。
  * 唯讀因果中繼資料：`birth_depth`（籽邊為 `0`，新邊為 `max(consumed.birth_depth) + 1`）與三態來源標記 `EdgeProvenance`（`Seed`｜`Event(EventId)`｜`ExternalPerturbation`）。
* **重寫規則（Rewrite Rule）：** v0.1 每個宇宙嚴格限**單條規則（Single-Rule）**，由左側樣式（LHS）與右側樣式（RHS）構成，並宣告：
  * `arity`：v0.1 強制為 `2`。
  * `injective: bool`：LHS 不同變數是否必須綁定至相異節點。
  * 新節點變數宣告清單（依宣告序決定單事件新 `NodeId` 分配順序）。
  * RHS 邊宣告清單（依宣告序決定單事件新 `EdgeId` 分配順序）。
  * **核心驗證契約（`hrs-rules`／`hrs-core`）：** 僅強制 `arity == 2`、LHS 弱連通（`INV-03`）、變數邊界合法性及顯式 `injective` 宣告。
  * **首輪搜尋濾網（`hrs-search`，非核心硬限制）：** `injective = true`、無自迴圈 `(x, x)`（含標準籽圖）、規則範本無重複邊、RHS 邊子圖弱連通。
* **重寫事件（Rewrite Event）：** 單次原子因果單元，具備單調遞增 `EventId`（`u64`）、所消耗 `EdgeId` 集合與所生成 `EdgeId` 集合。單一匹配內禁止重複消耗同一條 `EdgeId`。
* **因果統計與三段留存模式（Causal History Retention）：**
  * `CausalDagStats`：常駐 $O(1)$ 維護 `max_causal_depth`、`total_events`、`total_causal_edges`（供直接推算平均扇入）。
  * `MetricsOnly`（`hrs-search` 預設）：回收死邊，記憶體 $O(|E_{\text{alive}}|)$，僅保留存活邊 `birth_depth`、來源標記與 `CausalDagStats`。
  * `SlidingWindow(N)`（`hrs-observer` 預設 `N = 10,000`，可組態）：環形緩衝留存最新 `N` 筆事件（單批超過 `N` 筆時保留最新 `N` 筆並推進視窗下界），記憶體 $O(|E_{\text{alive}}| + N)$；視窗下界前的上游事件統一標示為 `TruncatedAncestor`（不得與 `Seed` 混淆）。
  * `Full`（Phase 1.1 回歸與短程匯出）：保留完整 DAG，上限 `max_full_event_log = 200,000`；觸頂時停止演化並回傳 `StepStatus::EventLogLimitReached`（嚴禁靜默丟棄）。
  * 同一輸入於三種留存模式下執行，其存活拓撲、ID 序列與 `CausalDagStats` 必須完全位元一致。
* **推進模式與更新調度策略（Update Policy）：**
  * **最大不重疊批次（預設）：** 同時觸發一組不共用 `EdgeId` 的合法匹配；批內 $t$ 新生邊一律延至批 $t+1$ 方參與匹配（同步隔離）。
  * **單事件步進（除錯／精細追蹤）：** 逐一觸發單筆匹配；與批次模式各自保證位元級確定性，不保證跨模式軌跡相同。
  * **`Oldest-First`（預設策略）：** 候選匹配以全序鍵 **`(sorted_asc(consumed_EdgeIds), ordered_LHS_EdgeIds)`** 升冪排序，保護最舊邊不被餓死並確定性破除對稱 LHS 綁定平手。批內依錄取序遞增分配 `EventId`，單事件內依宣告序分配新 `NodeId` 與新 `EdgeId`。
  * **`SeededRandom`（TVD 對照組）：** 必須**先依 `Oldest-First` 全序鍵標準排序**，再以零依賴 `SplitMix64` 洗牌（禁止洗牌內部容器走訪序）。
* **宇宙狀態碼（`StepStatus`）：** `hrs-core` 回傳之中性結構化狀態碼，由上游依軌道解讀：

| 狀態碼 | `hrs-core` 中性語意 | 守恆軌解讀（`hrs-search`） | 受限膨脹軌解讀（`hrs-search`） |
| --- | --- | --- | --- |
| `Active` | 正常完成該步／批次推進 | 繼續演化 | 若批末 `alive_edges >= E_warm`（且 `<= E_hard`），進入實驗 B |
| `Frozen` | 當下無任何合法匹配 | 若曾觸發 `>= 1` 次：`FrozenEarly` 淘汰；若初始即無：`NoInitialMatch`（不適用，不懲罰） | 同左 |
| `EdgeLimitReached` | 總邊數將超過 `E_hard`（批內採可重現前綴截斷並標記） | 異常並淘汰 | 正常評估截斷 |
| `HubBlowup` | `alive_edges >= 100` 時最大總度數佔比 `> 0.20` | 異常並淘汰 | 異常並淘汰 |
| `MatchBudgetExceeded` | 超過 `max_backtrack_steps` 或 `max_candidates_per_step`（附診斷子原因 `BacktrackStepsExceeded`／`CandidateCapExceeded`） | 預算超限淘汰 | 預算超限淘汰 |
| `EventLogLimitReached` | `Full` 留存模式觸及 `max_full_event_log` | 停止並回報（嚴禁靜默丟棄） | 同左 |

* **宇宙快照（Universe Snapshot）：** 含 SemVer `schema_version` 之確定性 JSON，**一律保存**規則參照、存活邊（含 `EdgeId`、端點、`birth_depth`、`EdgeProvenance`）、ID 分配游標、`CausalDagStats`、PRNG 狀態與推進策略；事件視窗／完整日誌列為可選附帶欄位。

---

## 4. 模組邊界與 Rust 工作區架構（System Architecture & Contracts）

依 [rust-determinism-stack](adr/rust-determinism-stack.md)，專案採用單一 **Rust Cargo Workspace（6 Crates）**，以編譯期相依圖搭配 Clippy 靜態規則強制守住單向依賴與核心純淨度：

```mermaid
flowchart LR
    rules["hrs-rules\n(零內部相依)"]
    core["hrs-core\n(純整數・零 I/O)"]
    metrics["hrs-metrics\n(唯讀指標與探針)"]
    search["hrs-search\n(枚舉與三層漏斗)"]
    observer["hrs-observer\n(eframe/egui 2D・Native/WASM)"]
    cli["hrs-cli\n(I/O 組裝入口)"]

    core --> rules
    metrics --> rules
    metrics --> core
    search --> rules
    search --> core
    search --> metrics
    observer --> rules
    observer --> core
    observer --> metrics
    cli --> rules
    cli --> core
    cli --> metrics
    cli --> search
    cli --> observer
```

| Crate | 核心職責 | 允許相依與靜態禁令 |
| --- | --- | --- |
| **`hrs-rules`** | 規則／籽圖定義、JSON 序列化與核心驗證（`arity == 2`、LHS 弱連通、變數邊界、`injective`）。 | 零內部相依；**禁** `std::time`／`std::fs`／`std::env`／`HashMap`／`HashSet`。 |
| **`hrs-core`** | 多重邊狀態、增量匹配、`Oldest-First`／`SeededRandom`、三段因果留存、安全煞車與讀寫分離 API。 | 僅 `hrs-rules`；**禁**浮點、`usize` 雜湊／序列化、`std::time`／`std::fs`／`std::env`／`HashMap`／`HashSet`；保留 WASM 可編譯純淨度。 |
| **`hrs-metrics`** | 透過唯讀介面計算 $d_{\text{eff}}$、光錐、拓撲缺陷、TVD、3 輪 1-WL 簽名與實驗 A–D。 | 僅 `hrs-rules`、`hrs-core`；BFS 抽樣用獨立 `SplitMix64`；`f64` 固定加總序。 |
| **`hrs-search`** | 雙軌簽名生成、同步標準型／反向對偶去重、多籽圖三層過濾漏斗與雙軌獨立排行榜／Rule Atlas 輸出。 | `hrs-rules`、`hrs-core`、`hrs-metrics`；平行執行須確保輸出按 `(total_score desc, canonical_rule_key asc)` 確定排序。 |
| **`hrs-observer`** | `eframe/egui` 2D 增量穩定投影、因果 DAG 焦點視圖與分岔實驗沙盒（原生桌面 ＋ `wasm32-unknown-unknown` 瀏覽器雙目標；**僅透過 JSON 讀取 Rule Atlas**）。 | `hrs-rules`、`hrs-core`、`hrs-metrics`（**禁依賴 `hrs-search`**）；布局層僅持唯讀參照或快照；微擾用私有 `NodeId` 雜湊；以薄平台抽象隔離原生 `std::fs` 與 Web File API。 |
| **`hrs-cli`** | 薄 CLI／啟動入口，集中承接無頭 CLI 之檔案、組態、時鐘與環境變數 I/O（GUI 互動讀寫與幀計時歸 `hrs-observer`）。 | 可組裝上述所有 crate。 |

> **註：** `eframe/egui` 預設字型不含繁體中文字形，v0.1 `hrs-observer` 介面初期採精簡英文技術術語，或預留載入／內建 CJK 字型資源，避免缺字方塊。

---

## 5. 功能規格需求（Functional Requirements）

| 編號 | 需求名稱 | 定案規格說明 | 對應階段 |
| --- | --- | --- | --- |
| **FR-01** | 規則載入與驗證 | 接受含 `schema_version` 之 JSON 規則描述（含 `arity` 有序端點陣列）；核心驗證 `arity == 2`、LHS 弱連通、變數邊界與 `injective` 宣告，不相容主版本或非法規則須明確拒絕（`INV-06`）。 | Phase 1.1 |
| **FR-02** | 雙軌基數支援 | 核心同時支援守恆型與膨脹型單規則重寫且不需分支邏輯；`hrs-search` 以守恆軌與受限膨脹軌獨立評分與排行（[dual-track-cardinality](adr/dual-track-cardinality.md)）。 | Phase 1.1 / 1.3 |
| **FR-03** | 雙推進模式 | 同時支援「最大不重疊批次（預設，含批內同步隔離與前綴截斷）」與「單事件步進（除錯／精細追蹤）」。 | Phase 1.1 |
| **FR-04** | 確定性調度策略 | 內建 `Oldest-First`（全序鍵 `(sorted_asc(consumed_EdgeIds), ordered_LHS_EdgeIds)`）與 `SeededRandom`（前置同全序鍵排序＋`SplitMix64` 洗牌）。 | Phase 1.1 |
| **FR-05** | 增量局部候選更新 | 重寫後僅重檢受影響局部鄰域的新增候選匹配；語意必須與獨立基準全圖暴力匹配完全一致（含多重邊 `EdgeId` 區分）。 | Phase 1.1 |
| **FR-06** | 三段因果留存與來源標記 | 支援 `MetricsOnly`、`SlidingWindow(N=10,000)` 與 `Full`；真正回收死邊並保留單調 ID、`birth_depth`、三態來源標記與 `TruncatedAncestor`（[causal-history-retention](adr/causal-history-retention.md)）。 | Phase 1.1 |
| **FR-07** | 中性安全煞車與狀態碼 | 每步回傳明確 `StepStatus`：`Active`、`Frozen`、`EdgeLimitReached`、`HubBlowup`、`MatchBudgetExceeded`（附診斷子原因 `BacktrackStepsExceeded`／`CandidateCapExceeded`）、`EventLogLimitReached`。 | Phase 1.1 |
| **FR-08** | 快照保存、載入與比較 | JSON 快照一律保存存活邊 `birth_depth`、來源標記、ID 游標與 `CausalDagStats`（日誌視窗可選）；支援匯出邊多重集對稱差與度數分布差異摘要。 | Phase 1.1–1.2 |
| **FR-09** | 四大壓力實驗套件 | 內建一鍵執行之實驗 A（流形維度）、B（光錐）、C（拓撲缺陷，相容 `MetricsOnly`）、D（樞紐與短週期耐壓），輸出結構化 JSON 報告。 | Phase 1.2 |
| **FR-10** | 雙軌規則枚舉漏斗 | 依雙軌簽名池（[single-rule-binary-arity](adr/single-rule-binary-arity.md)）執行同步標準型＋反向對偶去重（[canonical-rule-dedup](adr/canonical-rule-dedup.md)）、反向封閉籽圖套件快篩、Stage 2 獨立排行與 `causal-logic-candidate` 標註，輸出 JSON Rule Atlas 與 CSV 排行榜。 | Phase 1.3 |
| **FR-11** | 唯讀 2D 除錯器與分岔沙盒 | 採 `eframe/egui` 原生桌面 ＋ WASM 瀏覽器預覽雙目標，呈現熱啟動 2D 增量投影（弧線重邊、小迴環自迴圈、外圍孤點停靠區、多連通分量向心約束）、近期焦點因果 DAG 視圖、即時指標面板與「分岔光錐實驗（Fork & Flip）」沙盒；支援載入 Rule Atlas 並以 $R^{\text{rev}}$ 重新初始化宇宙（[observer-projection-sandbox](adr/observer-projection-sandbox.md)）。 | Phase 1.2 |

---

## 6. 非功能規格需求（Non-Functional Requirements）

* **NFR-01｜跨平台位元級確定性：** `hrs-core` 採純整數演算、零依賴 `SplitMix64`、定寬 `u32`/`u64` 與顯式 little-endian 位元組序、`checked`/`saturating` 算術並鎖定 `Cargo.lock` 與 Rust toolchain；跨 Windows／Linux／macOS 與 x86_64／ARM64 之狀態雜湊、存活邊／ID 序列與 `CausalDagStats` 必須 100% 位元一致。`hrs-metrics` 之 IEEE-754 `f64` 固定加總序，跨平台 CI 以 `10^-12` 容差比對（規格明記極端壓線閾值具極低翻轉可能）。
* **NFR-02｜核心純淨度與 WASM 就緒：** `hrs-rules` 與 `hrs-core` 由 Clippy `disallowed-types`/`disallowed-methods` 與 CI 掃描封鎖 `std::time`、`std::fs`、`std::env` 與 `HashMap`/`HashSet`，不依賴視窗、圖形 API 或網路。
* **NFR-03｜資源可控與防掛死：** 任何病態規則皆受 `E_hard = 20,000`、`max_hub_ratio = 0.20`（`alive_edges >= 100`）、`max_backtrack_steps = 50,000`、`max_candidates_per_step = 50,000` 與 `max_full_event_log = 200,000` 護欄保護，必於可預測預算內優雅截停。
* **NFR-04｜參考硬體效能基準（非 CI 硬失敗紅線）：** 於現代 8 核桌面 CPU 並採規則層級確定性平行執行時：
  * 首輪單軌 Stage 1 快篩壁鐘目標 **`<= 5 分鐘`**（單規則 × 單籽圖 200 批中位耗時 **`< 50 ms`**）。
  * `hrs-observer` 原生桌面建置於 **`2,000` 活躍邊**規模下預設檢視 UI 渲染與操作回應 **`>= 30 FPS`**；WASM 瀏覽器預覽共用相同每幀迭代預算與 `> 5,000` 邊唯讀視覺端節流護欄（嚴守 `INV-05`）。
* **NFR-05｜可審計純文字格式契約：** 規則、快照、實驗報告與 Rule Atlas 採固定鍵序 UTF-8／LF JSON（排行榜另出 CSV），小數點固定為 `.`，強制含 SemVer `schema_version`（主版本不相容直接報錯拒絕）；`u64` 全範圍種子與 1-WL 雜湊一律序列化為字串（如 `"0x0000000000000001"`）以防 JS 工具超過 $2^{53}-1$ 失真。
* **NFR-06｜長遠擴充相容性：** 對外邊與規則契約一律採用有序節點陣列與顯式 `arity` 欄位，使 Phase 2 可無痛擴展至 3 元超邊與動態粗粒化壓縮層；下游 `hrs-metrics` 與 `hrs-observer` 容許自迴圈、平行重邊與多連通分量。

---

## 7. 觀測指標、實驗與過濾漏斗規格（Metrics & Verification Spec）

本章所有預設數值皆屬「標準平衡檔位（Standard Balanced Profile）」（詳見 [verification-thresholds-scoring](adr/verification-thresholds-scoring.md)），**全部閾值與權重須支援透過外部組態檔覆寫並回寫至報表 JSON**。

### 7.1 核心量化指標定義

| 指標名稱 | 精確操作定義 | 角色定位 |
| --- | --- | --- |
| **有效維度 $d_{\text{eff}}$ 與 $R^2$** | 以 `SplitMix64` 自 `V_lcc` 抽樣 `min(64, |V_lcc|)` 節點做無向 BFS（跳距忽略平行重邊），於 $r \ge 2$ 且 $N(r) \le 0.5 |V_{\text{lcc}}|$（至少 3 點）迴歸 $\ln N(r)$ vs $\ln r$。同步回報 `lcc_ratio = |V_lcc| / |V_active|`。 | 軟加分（`15%`）；健康加分區間 `[1.5, 3.5]`、`R² >= 0.85`（**非硬淘汰**）。 |
| **最大度數佔比** | `max(in_deg + out_deg) / alive_edges`（僅於 `alive_edges >= 100` 生效）。 | 硬護欄：`> 0.20` 回傳 `HubBlowup` 淘汰。 |
| **活躍匹配飽和度** | 本批錄取不重疊匹配數 $\div$ 該批開始前 `alive_edges`（膨脹軌僅在 `alive_edges >= 100` 後納入平均）。 | 主評分（`25%`）；平台健康區間 `[0.10, 0.25]`。 |
| **固有因果深度與扇入** | 籽邊 `birth_depth = 0`，新邊 `= max(consumed.birth_depth) + 1`；同步維護 `total_events` 與 `total_causal_edges`。 | 觀測指標與膨脹軌成長速率參照（$O(1)$ 維護）。 |
| **順序敏感度（TVD）** | `Oldest-First` 與固定 3 組對照種子 `SeededRandom`（預設 `"0x0000000000000001"`、`"0x0000000000000002"`、`"0x0000000000000003"`；守恆軌於 Stage 1 結束點 `batch = 200`，若提前終止則以實際終止批計算並於報表揭露；膨脹軌於相同抵達 `E_warm` 批數截面）之度數分布總變差距離平均值。 | 軟加分（`15%`）；`<= 0.10` 為 `causal-logic-candidate` 條件之一。 |
| **拓撲短週期簽名** | 確定性 3 輪 1-WL 無標籤結構雜湊（計入平行重邊重複度），於滑動視窗 `W = 32` 批內比對重複。 | 硬淘汰（短週期循環）。 |
| **光錐擴散曲線** | 分岔雙副本對 `V_lcc` 確定性中央非自迴圈邊施加 `ExternalPerturbation` 反轉後，嚴格於**基準副本分岔前共用節點空間**量測邊多重集對稱差 $|\Delta E(t)|$、波前最遠跳距 `R_front(t)` 與已覆蓋率（新生分歧節點另計）。 | 硬門檻（非瞬時全圖污染）＋主評分（`20%`）。 |
| **活躍節點比例** | `active_node_ratio = |V_active| / |V_total|`（統計保留孤點比例，不偷清除）。 | 守恆軌必填觀測指標（`INV-06`）。 |

### 7.2 雙軌搜尋池與籽圖反向封閉契約

依 [single-rule-binary-arity](adr/single-rule-binary-arity.md) 與 [canonical-rule-dedup](adr/canonical-rule-dedup.md)：

* **守恆軌：** 主池為 `3→3`（參數化涵蓋所有弱連通 4 節點 3 邊／3 節點 LHS 形狀，`0` 新節點），基線對照 `2→2`。標準籽圖規模約 `200–400` 邊（如 `10×10–14×14` 環面、對稱帶弦環、成對反轉 `random_2out`／`random_2in` 稀疏圖）。後備升級順序：放寬濾網（`injective = false` 或規則內重邊）→ `4→4` 分層抽樣。
* **受限膨脹軌：** 主池為 `2→3`（強制恰引入 `1` 個新節點且出現於 `>= 1` 條 RHS 邊），並保留至少一條已知 `2→4` 流形基準規則（如 `{{x,y},{x,z}} -> {{x,z},{x,w},{y,w},{z,w}}`；主回歸基準固定為 `injective = true`，另設一組 `injective = false` 次要對照測試以驗證核心支援非單射與平行重邊／自迴圈情境，並區別標準 Wolfram 非單射參考軌跡）。極簡籽圖涵蓋出叉、入叉與有向路徑等反向封閉形狀。後備升級順序：無自迴圈／無範本重邊 `2→4`（1 新節點）→ `3→4` 分層抽樣。
* **反向封閉誠實聲明：** 成對 `(S, S^rev)` 籽圖必須保留原 `EdgeId` 分配序反轉全邊方達嚴格動態等價；單一圖論自對偶籽圖（如環面）僅保證拓撲覆蓋，不保證 `Oldest-First` 初始邊編號序逐位元等價。
* **去重深度：** 僅對 `(LHS, RHS)` 同步套用變數置換、新變數置換與全邊反轉取字典序最小代表，嚴格恆等判定為「`num_new_vars == 0` 且同標號下 LHS 與 RHS 邊多重集相等」。規則定稿後 `hrs-core` 嚴格依檔內宣告序執行。

### 7.3 四大壓力實驗規格

1. **實驗 A｜流形幾何湧現測試：** 依 7.1 節於 `V_lcc` 抽樣迴歸 $d_{\text{eff}}$ 與 $R^2$，回報 `lcc_ratio`；僅作加分與輔助觀測，不作硬淘汰。
2. **實驗 B｜光錐與局部擾動測試：** 暖機點為守恆軌第 `100` 批末、膨脹軌首次完整批末 `alive_edges >= E_warm`（`<= E_hard`）。無座標確定性選取 `V_lcc` 最小偏心率／平均 BFS 距離節點（平手取最小非自迴圈關聯 `EdgeId`）施加反轉擾動。膨脹軌視窗 `k = 20` 批；守恆軌動態視窗 `k_eff = min(20, max(5, floor(0.6 * D_lcc)))` 併用早期波前速度 `R_front(t)/t`。禁止瞬時全圖污染（視窗末已覆蓋邊比例 `< 0.80`）。
3. **實驗 C｜拓撲缺陷存活測試：** 每批偵測「參與無向 3-環 **或** 總度數嚴格 `> median + 2σ`（`σ == 0` 時退回僅採 3-環）」且單一團塊規模 `< 15%` of `|V_active|` 之高密度局部連通團塊。跨批以節點集合 Jaccard `>= 0.30` 追蹤，以關聯 `EdgeId` 集合跨批有變動判定具重寫互動（100% 相容 `MetricsOnly`）。連續存活 `L >= 10` 批且具互動者計為穩定缺陷。
4. **實驗 D｜樞紐與短週期耐壓測試：** 守恆軌執行 `1,000` 批；膨脹軌執行至 `E_hard = 20,000` 或 `500` 批（先到即停），驗證無失控、無超級樞紐與無短週期循環。

### 7.4 三層規則過濾漏斗與評分公式

1. **Stage 1 快篩層（淘汰）：**
   * 僅於具初始匹配之適用籽圖評分（零初始匹配標記 `NoInitialMatch` 不懲罰）。
   * 守恆軌跑 `200` 批，淘汰 `FrozenEarly`、`HubBlowup`、`MatchBudgetExceeded`、`EdgeLimitReached` 或短週期（`W = 32`）。
   * 受限膨脹軌上限 `200` 批達 `E_warm = 2,000`，除同上淘汰（`EdgeLimitReached` 改為正常截斷）外，於 `alive_edges >= 100` 啟用**參數化指數爆炸判別**（令 $r_{\max} = |RHS|/|LHS|$）：連續 `5` 批 $E_{t+1}/E_t > 1 + 0.70\cdot(r_{\max}-1)$（`2→3` 為 `> 1.35`、`2→4` 為 `> 1.70`），或指數擬合顯著優於多項式擬合（$R^2_{\text{exp}} > R^2_{\text{poly}} + 0.05$ 且倍增批數 $< \lceil 2.0 / \log_2 r_{\max} \rceil$），則淘汰。
2. **Stage 2 評分層（雙軌獨立排行，滿分 100）：**

| 子指標 | 權重 | 正規化至 `[0, 1]` 公式 |
| --- | --- | --- |
| `active_balance` | **`25%`** | 梯形映射：`[0.10, 0.25]` 平台為 `1.0`，線性遞減至 `0.0` 與 `>= 0.50` 處為 `0.0`。 |
| `defect_persistence` | **`25%`** | `0.5 * min(1.0, longest_defect_life / 50.0) + 0.5 * min(1.0, stable_defect_count / 5.0)`。 |
| `light_cone_locality` | **`20%`** | `|ΔE| == 0` 為 `0.0`；否則 `clamp(1.0 - covered_ratio_end / 0.80, 0.0, 1.0) * clamp(1.0 - max(0.0, mean_front_speed - 1.5) / 2.5, 0.2, 1.0)`。 |
| `manifold_geometry_bonus` | **`15%`** | `dim_score * r2_score * lcc_ratio`（`dim_score` 於 `[1.5, 3.5]` 為 `1.0` 遞減至 `0.5`／`4.5` 為 `0.0`；`r2_score = clamp((R² - 0.50) / 0.35, 0.0, 1.0)`）。 |
| `causal_stability_bonus` | **`15%`** | `clamp(1.0 - tvd_mean / 0.50, 0.0, 1.0)`（固定 3 組種子平均）。 |

   * 多籽圖採適用籽圖算術平均，JSON 另存 `min`、`median`、五項原始指標、正規化子分數與權重組態；排行榜確定性排序鍵為 `(total_score desc, canonical_rule_key asc)`。
   * **`causal-logic-candidate` 標籤（三項全滿足）：** 固定 3 組種子平均 `TVD <= 0.10`、有效視窗末**已覆蓋率 `< 0.60`**（未波及 `> 40%`）且具非零有限波前推進、實驗 C 具 `>= 1` 類連續存活 `L >= 10` 批之動態缺陷。
3. **Stage 3 策展層（人眼審閱）：** 每軌匯出前 `10–30` 條至 Rule Atlas（明確標註覆蓋反向對偶 $R^{\text{rev}}$），交由人工於 `hrs-observer` 實際觀察與互動擾動確認。

---

## 8. 階段里程碑與閘門驗收標準（Phases & Release Gates）

| 階段 | 交付產出 | 過關閘門（Exit Criteria） | 狀態 |
| --- | --- | --- | --- |
| **Phase 1.0｜憲法凍結** | 定案版 `WHITEPAPER.md (v1.0-frozen)`、10 份無流水號 `docs/adr/<slug>.md`、`docs/adr/README.md` 索引、`AGENTS.md` 規範檔 | `OQ-01 ~ OQ-10` 全數拍板；無任何未決占位標記、無流水號引用、跨題一致性驗證通過且無實作程式碼混入。 | **已完成（M0）** |
| **Phase 1.1｜無頭核心** | `hrs-rules`、`hrs-core`、確定性測試與基礎 CLI | 通過 `FR-01 ~ FR-07`、快照基礎（`FR-08`）與 `NFR-01 ~ NFR-03`；`2→4` 主回歸基準（固定 `injective = true`）、`injective = false` 次要對照測試與守恆範例皆可跨模式位元一致重播；增量匹配與全圖基準完全一致；Clippy 靜態隔離通過。 | 待啟動 |
| **Phase 1.2｜探針與除錯器** | `hrs-metrics`、四大壓力實驗、`hrs-observer`（`eframe/egui` 原生桌面 ＋ `wasm32-unknown-unknown` 瀏覽器預覽雙目標，含 2D＋DAG＋分岔沙盒） | 一鍵輸出實驗 A–D 結構化 JSON 報告；除錯器滿足平行重邊弧線、自迴圈小迴環、膨脹軌分岔隔離與私有雜湊定位備援，不影響核心重播雜湊；通過 `wasm32-unknown-unknown` 建置驗證與 Cargo 單向依賴檢查（`hrs-observer` 不依賴 `hrs-search`）。 | 待啟動 |
| **Phase 1.3｜規則淘金** | `hrs-search`、雙軌三層過濾漏斗、Rule Atlas（JSON）與排行榜（CSV） | 每軌匯出前 `10–30` 條，雙軌**合計至少 `3` 條**（不設單軌配額）完成 A–D 量測、通過硬性條件（實驗 D 無失控／樞紐／短循環；實驗 B 非瞬時全圖污染）並經人工策展確認。若主池加全部後備池仍不足 `3` 條，輸出完整淘汰分布診斷報告交人工決策（禁私下放寬門檻或無限補篩）。 | 待啟動 |
| **Phase 2.0｜預留擴充（不在 v0.1 內）** | 3 元超邊、動態粗粒化壓縮、3D 投影視角、受限無特權玩家介入介面、Multiway Graph 檢視器、依標籤轉軌拓撲邏輯玩法 | 僅於 Phase 1.3 出閘並經人工確認候選宇宙具遊戲潛力後啟動。 | 延後 |

---

## 9. 風險緩解與已凍結決策總覽（Risks & Decision Registry）

### 9.1 主要技術風險與緩解措施

* **計算不可約性與規模天花板：** 透過 `MetricsOnly` 死邊回收、`E_warm`/`E_hard` 雙門檻、回溯與候選雙預算護欄與參考硬體效能基準控管成本。
* **候選規則枯竭風險：** 透過雙軌搜尋、軟化 $d_{\text{eff}}$／TVD 為加分項、參數化 `2→3` 爆炸判別、`NoInitialMatch` 分流與明確後備升級路徑（`2→4`、`3→4`、放寬濾網、`4→4`）加上枯竭診斷退場機制加以緩解。
* **解碼視覺欺騙與假蟲洞：** 採熱啟動增量 2D 布局、私有 `NodeId` 微擾雜湊、重邊弧線與孤點停靠區；膨脹軌光錐量測與除錯器分岔視覺嚴格限定於分岔前共用節點空間。
* **跨平台隱性漂移：** 鎖定零依賴 `SplitMix64`、定寬 little-endian 整數、`checked`/`saturating` 算術、Clippy 禁用非確定性容器與 `std::time`/`fs`/`env`，並以雙軌 CI 驗證核心位元一致與指標 `10^-12` 容差。

### 9.2 已凍結決策紀錄總表（`OQ-01` ~ `OQ-10`）

所有開放議題已於 `2026-12-26` 全數拍板並存為無流水號決策檔（詳見 [docs/adr/README.md](adr/README.md)）：

| 議題編號 | 決策主題 | 對應 ADR（Slug 連結） | 狀態 |
| --- | --- | --- | --- |
| **OQ-01** | 終極產品形態與評估北極星 | [product-north-star](adr/product-north-star.md) | `accepted` |
| **OQ-02** | 雙軌基數策略預設 | [dual-track-cardinality](adr/dual-track-cardinality.md) | `accepted` |
| **OQ-03** | 單規則邊界、超邊元數與雙軌搜尋規模 | [single-rule-binary-arity](adr/single-rule-binary-arity.md) | `accepted` |
| **OQ-04** | 多重邊、自迴圈、單射匹配與 RHS 連通性 | [graph-matching-semantics](adr/graph-matching-semantics.md) | `accepted` |
| **OQ-05** | 預設推進模式、衝突消解與平手全序鍵 | [batch-oldest-first-policy](adr/batch-oldest-first-policy.md) | `accepted` |
| **OQ-06** | 三段因果歷史留存、來源標記與上限政策 | [causal-history-retention](adr/causal-history-retention.md) | `accepted` |
| **OQ-07** | 同步標準型與反向對偶去重深度 | [canonical-rule-dedup](adr/canonical-rule-dedup.md) | `accepted` |
| **OQ-08** | 壓力門檻量化數值、評分公式與出閘標準 | [verification-thresholds-scoring](adr/verification-thresholds-scoring.md) | `accepted` |
| **OQ-09** | 2D 增量投影除錯器與分岔實驗沙盒 | [observer-projection-sandbox](adr/observer-projection-sandbox.md) | `accepted` |
| **OQ-10** | 跨平台確定性、全 Rust 堆疊、格式契約與授權 | [rust-determinism-stack](adr/rust-determinism-stack.md) | `accepted` |

---

*(本白皮書為 `mono-axiom/hrs` 之 Phase 1.0 憲法凍結定案規格 `v1.0-frozen`；後續開發應依 [AGENTS.md](../AGENTS.md) 嚴格按 Milestone 推進。)*
