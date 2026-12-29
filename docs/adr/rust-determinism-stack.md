---
id: rust-determinism-stack
date: 2026-12-26
status: accepted
related_oq:
  - OQ-10
supersedes: null
---

# 全 Rust 工作區、跨平台確定性與檔案契約（rust-determinism-stack）

## 背景與問題（Context）

`hrs` 需要同時滿足：核心絕對確定性重播（`INV-04`）、五子系統嚴格單向依賴與唯讀隔離（`INV-05`）、無頭高速規則枚舉、跨版本可審計純文字格式（`NFR-05`），以及流暢的 `2,000` 邊 2D 互動除錯器。跨語言（Rust + Web）雙工具鏈雖具 UI 客製彈性，但會引入序列化邊界與雙環境維護負擔。

## 決策內容（Decision）

1. **技術棧**：採用 **全 Rust 單一 Cargo Workspace**，除錯器採用 **`eframe/egui` 雙目標（原生桌面 ＋ `wasm32-unknown-unknown` 瀏覽器 WebAssembly 預覽）**，2D Canvas 直繪、零跨語言橋接，可於雲端 Remote Agents 無頭環境透過本機 HTTP 伺服器進行 Live App Preview，無須仰賴本機運算資源。
2. **跨平台確定性**：`hrs-core` 強制跨作業系統（Windows／Linux／macOS）與跨 CPU 架構（x86_64／ARM64）**位元級完全一致**；`hrs-metrics` 採明確浮點容差比對。
3. **純文字序列化格式（`NFR-05`）**：規則、快照、實驗報告與 Rule Atlas 統一採結構化 **JSON**；排行榜另輸出 **CSV**。
4. **授權條款**：**`MIT OR Apache-2.0`** 雙授權（授權全文檔案將於初始化倉庫時建立）。

### 6-Crate 單向相依拓撲

| Crate | 職責 | 允許之內部相依 |
| --- | --- | --- |
| `hrs-rules` | 規則／籽圖定義、序列化與驗證（LHS 弱連通、變數邊界、`arity == 2`、`injective` 宣告欄位檢查） | **零內部相依** |
| `hrs-core` | 無頭模擬核心、多重邊狀態、增量匹配、因果紀錄與安全煞車 | `hrs-rules` |
| `hrs-metrics` | 唯讀指標計算與四大壓力實驗探針（$d_{\text{eff}}$、光錐、缺陷、TVD、1-WL） | `hrs-rules`, `hrs-core` |
| `hrs-search` | 離散規則枚舉、同步標準化／對偶去重與三層過濾漏斗 | `hrs-rules`, `hrs-core`, `hrs-metrics` |
| `hrs-observer` | `eframe/egui` 2D 增量投影、因果 DAG 視圖與分岔沙盒（原生桌面 ＋ `wasm32-unknown-unknown` 瀏覽器雙目標；僅透過 JSON 讀取 Rule Atlas） | `hrs-rules`, `hrs-core`, `hrs-metrics`（**禁依賴 `hrs-search`**） |
| `hrs-cli` | 應用程式組裝入口，集中承接無頭 CLI 之檔案、組態、時鐘與環境變數 I/O（GUI 互動讀寫與幀計時歸 `hrs-observer`） | 全部上述 crate（按需） |

## 強制邊界與契約（Invariants & Contracts）

1. **超越 Cargo DAG 的靜態隔離檢查**：Cargo 相依圖僅防止反向依賴，無法阻止直接呼叫非確定性標準庫。必須搭配 Clippy `disallowed-types` / `disallowed-methods` 與 CI 掃描，**嚴禁 `hrs-rules` 與 `hrs-core` 觸及** `std::time`、`std::fs`、`std::env` 與 `std::collections::{HashMap, HashSet}`，使 `hrs-rules`、`hrs-core` 與 `hrs-metrics` 保持純淨可編譯至 `wasm32-unknown-unknown`。I/O 一律外置（無頭 CLI 之檔案、組態、時鐘與環境變數 I/O 歸 `hrs-cli`；`hrs-observer` 透過薄平台抽象隔離原生檔案對話框／`std::time` 與 Web File API／下載匯出／瀏覽器幀計時，嚴守 `INV-05`）。
2. **核心讀寫介面顯式分離**：`hrs-core` 的演進修改介面與唯讀查詢／快照介面必須在型別與 API 邊界上明確分離；`hrs-observer` 之布局與渲染層僅准持有唯讀參照或快照（嚴守 `INV-05`）。
3. **位元級核心確定性細則（`INV-04`、`NFR-01`）**：
   - 確定性 PRNG 明確鎖定零依賴之 **`SplitMix64`**（寫死常數與明確位元位移，不留替代選項）。
   - 嚴禁 `usize` 進入任何雜湊、PRNG 或序列化鍵；統一採用定寬 `u32`／`u64` 與顯式 little-endian 位元組序。
   - 核心計數器與 ID 遞增一律採 `checked`／`saturating` 算術語意，防止 debug／release 溢位行為差異。
   - 將 `Cargo.lock` 納入版控，並固定 Rust toolchain 與 Edition 基準。
4. **`hrs-metrics` 雙軌 CI 驗證口徑**：
   - **軌 1（核心）**：狀態雜湊、存活邊／ID 序列與 `CausalDagStats` 必須跨平台 **100% 位元級一致**。
   - **軌 2（指標）**：`hrs-metrics` 採固定加總順序之 IEEE-754 `f64`，跨平台 CI 以明確容差 **`10^-12`** 比對，並於規格明記：剛好壓在門檻邊界（如 `R² = 0.85`、`TVD = 0.10`）時仍存在極低翻轉可能。BFS 抽樣亦須採用確定性 `SplitMix64`。
5. **JSON／CSV 序列化契約（`NFR-05`）**：
   - 所有 JSON 檔案必須包含 SemVer `schema_version`；遇到不相容主版本必須明確報錯拒絕（嚴守 `INV-06`，禁止靜默轉換）。
   - 全範圍 64-bit 整數欄位（`u64` PRNG 種子、1-WL 雜湊簽名等）一律以**字串**序列化（如固定寬十六進位字串 `"0x..."`），避免未來 Web／JS 工具超過 $2^{53}-1$ 損失精度。
   - 固定鍵序輸出、UTF-8 編碼、LF 換行，以及語系無關的小數點 `.` 格式。
6. **UI 字型備註**：`eframe/egui` 預設字型不含繁體中文字形；v0.1 `hrs-observer` 介面初期採精簡英文技術術語，或預留載入／內建 CJK 字型方案，避免出現缺字方塊。

## 取捨與後果（Consequences & Trade-offs）

- **優點**：單一工具鏈與型別系統、編譯期加 Clippy 雙重守住憲法邊界、兼顧原生 2D 渲染效能與零本機資源之雲端瀏覽器（WASM）預覽能力。
- **代價**：`egui` 視覺樣式客製化彈性略低於現代 Web 前端；繁中介面需額外配置 CJK 字型資源。

## 關聯決策（Related Decisions）

- [batch-oldest-first-policy](batch-oldest-first-policy.md)
- [causal-history-retention](causal-history-retention.md)
- [verification-thresholds-scoring](verification-thresholds-scoring.md)
- [observer-projection-sandbox](observer-projection-sandbox.md)
