# mono-axiom/hrs 背景調研與理論備忘（RESEARCH_NOTES）

> [!IMPORTANT]
> **非規範性文件（Informative / Non-Normative）：** 本文件僅記錄截至 `2026-12-29` 的外部生態系調研、設計哲學脈絡、理論物理邊界評估與 Phase 2.0 靈感池，**不構成任何實作約束**，亦不覆蓋 [WHITEPAPER.md](WHITEPAPER.md)（`v1.0-frozen`）、[docs/adr/README.md](adr/README.md) 或 [AGENTS.md](../AGENTS.md)。實作 Agent 在 v0.1（Phase 1.1–1.3）期間**不得**將本文件內的 Phase 2.0 構想提前寫入程式碼。

* **整理日期：** `2026-12-29`
* **文件定位：** 外部競品地圖、科學邊界與未來擴充參考（非憲法規格）

---

## 1. 生態系與競品調研地圖（Ecosystem & Prior Art Landscape）

截至 `2026-12-29` 檢索結果，相關開源生態明顯分裂為「純理論物理／數學重寫派」與「傳統 2D 網格／粒子人工生命派」；尚少見將 **「純 Rust 位元級確定性超圖核心 ＋ 雙軌量化規則淘金漏斗 ＋ 支援點邊分岔光錐的原生／WASM 互動顯微鏡」** 整合成單一系統的專案。

| 專案 | 技術棧／規模 | 核心定位 | 與 `mono-axiom/hrs` 的關鍵差異 |
| --- | --- | --- | --- |
| [maxitg/SetReplace](https://github.com/maxitg/SetReplace) | C++ / Wolfram Language（~253★，活躍） | Wolfram Physics Project 官方集合與超圖重寫套件。 | 綁定 Wolfram 生態、偏理論研究工具；無面向培養皿探索的雙軌漏斗與 WASM 互動沙盒。 |
| [met4citizen/Hypergraph](https://github.com/met4citizen/Hypergraph) | JavaScript / Three.js（~117★） | 網頁 3D 超圖重寫視覺化器，支援單路與 Multiway。 | 屬手動輸入規則之展示工具；無位元級 Rust 核心、無自動枚舉與四大量化探針。 |
| [sjqtentacles/multiway](https://github.com/sjqtentacles/multiway) | Rust（~2★） | 零依賴、位元級確定性、帶 e-graph 狀態共享的多路超圖引擎。 | 聚焦底層多路狀態共享函式庫；無雙軌淘金漏斗、實驗 A–D 探針或互動 GUI。 |
| [lguibr/wolfram-physics-explorer](https://github.com/lguibr/wolfram-physics-explorer) | TypeScript / React / Three.js / Web Workers | 瀏覽器 3D 超圖重寫與規則實驗場。 | 前端展示導向，非嚴格靜態隔離之無頭批次搜尋平台。 |
| [pfischer1687/wolfram-physics-project](https://github.com/pfischer1687/wolfram-physics-project) | Mathematica（Wolfram Winter School 專題） | 研究超圖中類基本粒子之非平面拓撲障礙（$K_5$、$K_{3,3}$）。 | 屬單次學術研究 Notebook，非可重複運轉的獨立軟體引擎。 |
| [hellas-ai/open-hypergraphs](https://github.com/hellas-ai/open-hypergraphs) | Rust（~24★） | 開放超圖與字串圖（String Diagram）資料平行重寫庫。 | 偏範疇論語法轉換與可微編程，非湧現空間模擬。 |
| [advancedresearch/avatar_hypergraph_rewriting](https://github.com/advancedresearch/avatar_hypergraph_rewriting) | Rust（~5★，久未更新） | 帶 Avatar 概念之 Wolfram 超圖符號區分實驗。 | 偏直覺邏輯與理論探索，無量化規則搜尋與除錯沙盒。 |
| [SakanaAI/asal](https://github.com/SakanaAI/asal) | Python / Notebook（~497★，arXiv:2412.17799） | 以基礎模型自動搜尋開放式人工生命（ALife）規則。 | 目前全跑在傳統 2D 網格／歐氏粒子基板（Lenia、Particle Life、NCA），尚未切入無座標超圖。 |
| [danielegrattarola/GNCA](https://github.com/danielegrattarola/GNCA) / [mbaranr/graph-growing-nca](https://github.com/mbaranr/graph-growing-nca) / [mbaranr/alife2025](https://github.com/mbaranr/alife2025) | PyTorch / 動態圖自動機 | 從單點生長動態圖與圖細胞自動機（DGCA / GNCA）。 | 仰賴神經網路權重（GNN），而非純離散單一符號公理。 |
| [chrxh/alien](https://github.com/chrxh/alien) | C++ / CUDA | 高效能人工生命、化學與自複製模擬器。 | 底層仍為 2D 歐氏空間連續粒子物理。 |
| *Unexplored* / *Unexplored 2*（Ludoscope / PhantomGrammar） | 獨立遊戲 PCG 圖文法 | 開局前以圖重寫生成具鎖鑰結構的地下城拓撲。 | 圖重寫僅用於關卡生成（PCG），遊戲進行時仍為傳統 2D 座標物理。 |

### 值得於未來階段借鏡的三個外部思路

1. **借鏡 `pfischer1687/wolfram-physics-project`**：若未來實驗 C 的 3-環／度數異常不足以精準辨識穩定「粒子」，可評估加入局部非平面障礙（如 $K_5$／$K_{3,3}$ 子圖特徵）作為進階缺陷指標。
2. **借鏡 `sjqtentacles/multiway`**：Phase 2.0 若啟動 Multiway Graph（平行時間線檢視器），其 e-graph 風格狀態共享可顯著降低分支狀態記憶體膨脹。
3. **借鏡 `SakanaAI/asal`**：Phase 1.3 漏斗若篩出過多數學合格但人工難以全覽的候選宇宙，未來可於 Stage 3 策展層評估以視覺語言模型（VLM）輔助瀏覽 2D 演化序列截圖並標記具生命力形態。

---

## 2. 設計哲學備忘：單規則、元數演進與光錐觀念釐清

### 2.1 為何維持單規則（`mono-axiom`）？

- 專案核心命題在於驗證「單一極簡局部公理」本身能否湧現空間、光錐與穩定缺陷，避免滑向人工拼裝多套規則。
- 若開放 2 條規則配對，搜尋空間會呈平方級 $O(N^2)$ 暴增並引入規則間優先級歧義。未來若需要更強表達力，正統擴充路徑是**維持單規則、提升超邊元數（2 元 → 3 元）**，而非退回多規則組合。

### 2.2 為何 v0.1 用 2 元、Phase 2.0 升級 3 元？

* **工程與搜尋 MVP 考量：** 2 元有向邊在規則空間規模、單邊反轉擾動唯一性（`(u, v) -> (v, u)`）、增量匹配與 2D 視覺可讀性上皆最乾淨可控；同時透過 `arity` 欄位與有序節點陣列預留 $k$ 元擴充（`NFR-06`）。
* **物理理論中的「元數」對照：** 現代物理並無單一公認元數，不同理論指向不同歸納偏置（且數學上任何 $k$ 元超圖皆可藉 Levi 二分關聯圖無損編碼回 2 元——差異如同 **RISC vs. CISC** 的歸納偏置，而非計算能力上限）：

| 理論框架 | 對應元數 | 核心觀點 |
| --- | --- | --- |
| **因果集理論（Causal Set Theory）** | **2 元** | 底層為事件間的 2 元因果偏序 $x \prec y$，幾何與光錐由因果網統計湧現。 |
| **BCFW 散射振幅與定向面片** | **3 元** | 規範場與重力樹圖振幅可由 3 點基本振幅遞迴建構；3 頂點亦是定義定向三角形與手性的最小單元。 |
| **CDT / 迴圈量子重力（LQG）** | **4 元／5 元** | 3D 最小非零量子體積為四面體（4 頂點），3+1D 時空積木為 4-單純形（5 頂點）。 |

* **直覺綜合：** 現實結構可視為「因果層天然 2 元（Causal DAG 永為 2 元偏序）× 空間與交互層最具自然偏置的是 3 元超邊（三角面片與 3 點交互）」，故 v0.1 採 2 元、Phase 2.0 採 3 元單規則超邊是兼顧務實與物理直覺的演進階梯。

### 2.3 釐清「2D」與「光錐」

- **底層光錐並不是 2D 的**：依 `INV-01`，`hrs-core` 與 `hrs-metrics` 完全無座標。實驗 B 的光錐由**無向圖跳距（`R_front(t)`）與 Causal DAG 相依鏈**定義，對 1 維鍊、2 維面、分形或 3 維立體皆 100% 通用。
- **「2D」僅指 v0.1 `hrs-observer` 的視覺投影**：避免 3D 深度遮擋影響滑鼠點邊（Fork & Flip），並讓平行重邊弧線與自迴圈保持高可讀性；若 Phase 1.3 篩出 $d_{\text{eff}} \approx 3$ 宇宙，Phase 2.0 只需替換／擴充 3D 視覺投影層，無須更動核心與光錐演算法。

---

## 3. 科學驗證邊界、量子詮釋與 Phase 2.0 候選探針池

### 3.1 現實期望與能力邊界

- **v0.1 高確定性保底成果**：一套跨平台位元一致、純淨隔離、支援原生／WASM 瀏覽器互動的 Rust 超圖模擬與自動化規則研究平台。
- **上限成果（視規則淘金結果）**：湧現具空間維度、有限光錐與可動碰撞拓撲缺陷的「異世界玩具宇宙」（類似不固定棋盤的拓撲版 *Game of Life* / *Lenia*）。
- **誠實邊界**：Phase 1.x 未含動態粗粒化壓縮前，流暢互動規模約 `2,000–5,000` 活躍邊（離線硬上限 `20,000`），無法逼近真實普朗克尺度巨觀世界；同時 2 元單規則空間內兼具空間感與穩定缺陷的規則可能相當稀有，須仰賴雙軌搜尋、後備池與枯竭診斷報告（見 [verification-thresholds-scoring](adr/verification-thresholds-scoring.md)）。

### 3.2 單路確定性 vs. 量子非局域性（為何 Multiway 仍是 `mono-axiom`）

- **Multiway Graph 並未違反 `mono-axiom`**：它依然只使用**同一條單一規則**，差別在於當圖上出現彼此衝突的合法匹配時，不強加人為的 `UpdatePolicy`（如 `Oldest-First`），而是讓所有合法分支同時展開並在可重逢處合併。從公理極簡角度，Multiway 反而比單路少了一條人工挑序假設；v0.1 先採單路搭配低 TVD（近似因果不變性）純粹是為了控管分支指數爆炸。
- **貝爾定理邊界**：單路、嚴格局部（`INV-03`）且確定性（`INV-04`）之系統可湧現古典波動疊加與局域干涉，但屬局域隱變數系統，CHSH 相關性上限受限於 $\le 2$（無法重現量子糾纏之 $2\sqrt{2}$）。理論上突破貝爾定理的三條路徑：
  1. **Multiway Graph（Phase 2.0 正統預留主線）**：放棄單一歷史，於分支空間（Branchial Space）容納跨空間關聯與路徑干涉。
  2. **拓撲蟲洞／捷徑邊（架構原生副產品）**：底層超圖局部邊若跨越巨觀流形遠端，光錐探針會自然觀察到遠端次波前；無須刻意修改核心。
  3. **超決定論（不採用）**：需宇宙級初始微調關聯，對極簡籽圖沙盒與遊戲引擎不具實作價值。

### 3.3 為何難以證明「撞中現實宇宙唯一公理」

理論物理對離散基礎模型的嚴格認證通常分為五階：
1. 湧現 $3$ 維空間／$3+1$ 維因果時空與譜維度流動（$d_s$ 由微觀 $\approx 2$ 流向巨觀 $4$）；
2. 離散曲率於連續極限推導出愛因斯坦場方程；
3. Multiway 系統推導出量子干涉、Born 定則與貝爾違反；
4. 零自由參數推導標準模型群結構與無量綱常數（如 $\alpha \approx 1/137$、$m_p/m_e$、三代費米子）；
5. 提出可被實驗檢驗或證偽的微弱新預言（如高能色散異常、CMB 遺跡或重力波回聲）。

受限於統計物理的**普適類與紅外線抹除（Universality Class / Underdetermination）**——眾多不同微觀規則經粗粒化後可能流向相同巨觀物理——加上**計算不可約性**，從低能觀測幾乎無法唯一反證某條候選規則即為現實宇宙唯一機器碼。因此本專案務實聚焦於創造自洽、可量測、具探索樂趣的湧現宇宙。

**第 4 關（零調參推導基本常數）物理現況補充：** 截至 `2026` 年底，尚無任何理論通過第 4 關——標準模型約 `19–26` 個無量綱基本參數仍須靠實驗量測輸入。常見參考案例如下：
- **格點 QCD（Lattice QCD）：** 能由第一性原理算出質子／強子質量（揭示質子約 99% 質量源自強交互作用動態能量），但仍須輸入裸夸克質量與耦合尺度，並非零參數。
- **弦論（String Theory）：** 面臨約 $10^{500}$ 種真空解之「弦論景觀（String Landscape）」，無法唯一零調參預測我們宇宙的常數。
- **小出公式（Koide Formula, 1981）：** $(m_e + m_\mu + m_\tau) / (\sqrt{m_e} + \sqrt{m_\mu} + \sqrt{m_\tau})^2 \approx 2/3$ 與帶電輕子質量高度吻合，但至今缺乏第一性原理推導。
- **零參數推導 $\alpha$ 提案（Eddington／Wyler 至 `2025–2026` 量子資訊／群論預印本）：** 均未獲主流共識，主因包含事後挑選組合（numerology）疑慮、隱性假設，以及無法從同一套公理同時推導全部標準模型常數。

### 3.4 Phase 2.0 候選科學探針池（Phase 1.3 出閘後再評估）

- **譜維度（Spectral Dimension $d_s$）**：以隨機遊走回返機率 $P(\sigma) \sim \sigma^{-d_s/2}$ 補充靜態球體積維度 $d_{\text{eff}}$，檢驗多尺度維度流動。
- **離散 Ollivier–Ricci 曲率**：以局部鄰域隨機遊走之 Wasserstein 最佳傳輸距離量測離散曲率，觀察拓撲缺陷周圍是否出現類重力幾何彎曲。
- **非平面拓撲障礙偵測**：補充局部缺陷特徵識別（借鏡 $K_5$／$K_{3,3}$ 障礙概念）。
- **Multiway Graph（e-graph 狀態共享）**：探索單一公理的平行分支合併結構與近似因果不變性視覺化。

### 3.5 Phase 2.0「規則景觀（Rule Landscape）」與搜尋策略升級

v0.1 的 2 元單規則空間如同可全量窮舉的小島（數百至數千條標準規則）；進入 Phase 2.0 的 3 元單規則超邊後，規則數將跳升至數十萬至數百萬以上，在結構上類似弦論的「景觀問題」。但兩者的策略處境恰好相反：弦論必須解釋**唯一的現實宇宙**，因此景觀構成識別危機；而 `mono-axiom/hrs` 的北極星是**宇宙規則培養皿／人工生命沙盒（`OQ-01`）**，多樣且各具脾氣的湧現宇宙反而是物種圖鑑式的**多樣性紅利**。

Phase 2.0 可在完全沿用模擬核心與實驗 A–D 探針的前提下，將 `hrs-search` 前端由「窮舉枚舉器」升級為啟發式／多樣性搜尋：
1. **MAP-Elites（品質－多樣性搜尋）：** 依 $d_{\text{eff}} \times \text{缺陷壽命} \times \text{TVD}$ 等指標切分特徵生態位格網，於每個生態位各保留最強代表宇宙。
2. **多保真度過濾（Multi-Fidelity Filtering）：** 先以極短預算（如 `20` 批）快速淘汰約 95% 凍結／爆炸規則，將算力集中於倖存候選的完整實驗 B/C/D 評估。
3. **行為聚類與視覺策展：** 將動態高度雷同的宇宙自動聚類去重（呼應 `SakanaAI/asal`），讓人工審閱聚焦於真正展現不同湧現現象的代表樣本。

---

## 4. 執行環境與算力分流策略

| 階段 | 建議主力環境 | 考量與備註 |
| --- | --- | --- |
| **v0.1（Phase 1.1 – 1.3）** | **Antigravity 雲端（Remote Agents）** | 無頭 Rust 編譯、測試與大規模規則快篩零耗本機資源；搭配 `eframe/egui` WASM 瀏覽器預覽即可在雲端完成 Phase 1.2/1.3 互動策展。開發 `egui` 時建議於單一雲端對話內集中完成 PR，以攤平冷編譯耗時。 |
| **Phase 2.0（日常寫碼與測試）** | **Antigravity 雲端（Remote Agents）** | 延續乾淨的雲端開發與 PR 工作流。 |
| **Phase 2.0（3 元大搜尋／Multiway／3D 順跑）** | **SSH 持久雲端 Linux 機（算力）＋ 原生執行檔（3D 體驗）** | 補上臨時雲端容器無持久 `target/` 快取與大實驗磁碟之限制，並避開單執行緒 WASM 於數萬邊 3D 渲染下的效能天花板。 |
