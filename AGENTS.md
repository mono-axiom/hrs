# mono-axiom/hrs — Agent 工作規範（AGENTS.md）

本文件為 `mono-axiom/hrs` 之精簡最高執行守則。動手修改任何檔案前，先以 [docs/WHITEPAPER.md](docs/WHITEPAPER.md)（`v1.0-frozen`）與 [docs/adr/README.md](docs/adr/README.md) 為唯一規格準繩。

## 1. 憲法不變量（INV-01 ~ INV-06）

任何功能、最佳化或除錯工具皆不得違反：

- **INV-01 無內建幾何座標：** 核心狀態不得含座標、角度、距離、速度等欄位。
- **INV-02 無硬編碼語意標籤：** 狀態不得含材質／類型／權重等語意欄位；`birth_depth` 與邊來源標記純屬唯讀觀測中繼資料。
- **INV-03 嚴格局部性：** 重寫僅能匹配並改動與弱連通 LHS 直接相連的有界局部子圖。
- **INV-04 確定性重播：** 相同輸入下，核心跨 OS／CPU 必須 100% 位元級一致（`SplitMix64`、定寬 little-endian 整數、`checked`/`saturating` 算術）。
- **INV-05 觀察者唯讀隔離：** 指標、布局、渲染與視覺節流僅具唯讀權限，嚴禁寫回核心或消耗核心 PRNG。
- **INV-06 無特例補丁與資源邊界：** 禁止偷清孤點、偷刪邊、靜默丟日誌或靜默轉型不相容 JSON 主版本；資源超限必回報明確 `StepStatus`。

*唯一受控例外：* 僅實驗 B 與分岔沙盒可對**獨立副本**施加單邊 `ExternalPerturbation`（繼承原邊 `birth_depth`，不計入常態 `total_events`）。

## 2. 只做當前 Milestone 禁令

- **嚴格執行使用者當下指定的 Milestone**，禁止提前實作未要求的階段或未來擴充。
- **v0.1 明確禁止事項：**
  - 禁止於 M0（憲法凍結）階段產生 `Cargo.toml`、`src/` 或任何 `.rs` 程式碼。
  - 禁止在 `hrs-core` 提前實作通用任意 $k$ 元匹配引擎（v0.1 強制 `arity == 2`）。
  - 禁止實作多規則組合、`Earliest-Ready (FIFO)`、3D 投影視角、動態粗粒化壓縮或靜態啟發式終止／爆炸預剪枝。
  - 禁止私下放寬過濾門檻或將軟加分指標（$d_{\text{eff}}$、`R²`、TVD）暗中提升為硬淘汰。

## 3. Crate 相依拓撲與寫入權限分區

依 [rust-determinism-stack](docs/adr/rust-determinism-stack.md)，維持嚴格單向相依與靜態純淨度：

| Crate | 允許內部相依 | 靜態禁令與寫入邊界 |
| --- | --- | --- |
| `hrs-rules` | 無 | 禁 `std::time`／`std::fs`／`std::env`／`HashMap`／`HashSet`；僅驗 `arity == 2`、LHS 弱連通、變數邊界與 `injective`（禁塞入 `hrs-search` 首輪濾網）。 |
| `hrs-core` | `hrs-rules` | 同上靜態禁令＋禁浮點與 `usize` 雜湊／序列化；區分修改 API 與唯讀 API；`EdgeLimitReached` 保持中性；單事件依宣告序分配新 ID。 |
| `hrs-metrics` | `hrs-rules`, `hrs-core` | 唯讀存取；`f64` 固定加總序、BFS 抽樣用獨立 `SplitMix64`；膨脹軌光錐僅於分岔前共用節點空間量測；相容 `MetricsOnly`／自迴圈／重邊／多分量。 |
| `hrs-search` | `hrs-rules`, `hrs-core`, `hrs-metrics` | 雙軌獨立評分與排行；同步標準型＋反向對偶去重；區分 `NoInitialMatch` 與 `FrozenEarly`；結果按 `(total_score desc, canonical_rule_key asc)` 確定排序。 |
| `hrs-observer` | `hrs-rules`, `hrs-core`, `hrs-metrics` | **禁依賴 `hrs-search`**（Rule Atlas 僅經 JSON 載入）；維持原生桌面 ＋ `wasm32-unknown-unknown` 雙目標（以薄平台抽象隔離原生 `std::fs` 與 Web File API）；微擾用私有 `NodeId` 雜湊；膨脹軌分岔禁盲目以原始 `NodeId` 疊圖；僅於暫停時透過複製雙副本分岔擾動。 |
| `hrs-cli` | 全部（按需） | 集中承接無頭 CLI 之檔案、組態、時鐘與環境變數 I/O（GUI 互動讀寫與幀計時歸 `hrs-observer`）。 |

## 4. ADR 命名與引用規則

- 檔名置於 `docs/adr/<slug>.md`，採全小寫英文連字號 `kebab-case`（建議 2–5 字）。
- **嚴禁流水號：** 檔名、frontmatter、正文、清單與白皮書引用中，禁止使用四位數字流水號前綴或 `ADR-` 加數字格式之編號。
- 每份 ADR 必填 YAML frontmatter：`id`（等同檔名主體）、`date`、`status`、`related_oq`、`supersedes`。
- 新增、修改或取代 ADR 時，須同步更新 `docs/adr/README.md` 與 `docs/WHITEPAPER.md` 對應引用（使用相對連結）。

## 5. 確定性與格式檢查清單

- PRNG 唯一鎖定零依賴 **`SplitMix64`**（固定常數與位移）；核心禁用 `usize` 進入雜湊／PRNG／序列化鍵。
- 核心計數與 ID 遞增一律採 `checked`／`saturating` 語意。
- JSON／CSV 一律使用 UTF-8、LF 換行、固定鍵序、`.` 小數點、SemVer `schema_version`（不相容主版本直接報錯），`u64` 種子與雜湊一律以字串序列化。
- 涉及跨平台 CI 時，核心雜湊／邊 ID 序列／`CausalDagStats` 須位元一致，`hrs-metrics` 浮點採 `10^-12` 容差。
