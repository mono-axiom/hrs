# mono-axiom/hrs v0.1.0 規則策展報告（CURATION_V0_1）

本報告忠實記錄 Phase 1.3 全量雙軌規則探索之實跑環境、各池漏斗與淘汰分布、使用者正式拍板收錄之 **6 條主發現池（`primary`）核心宇宙 ＋ 1 條純邊反轉機制對照組（`cons-017-primary`）** 指標與拓撲解析、`hrs-observer` WASM 視覺抽檢實測，以及完整重現指令。

- **版控精選 Rule Atlas：** [examples/v0.1-curated-atlas.json](../examples/v0.1-curated-atlas.json)（7 條，`schema_version: 1.0.0`，`covers_reverse_dual: true`）
- **規格與不變量準繩：** [docs/WHITEPAPER.md](WHITEPAPER.md)（`v1.0-frozen`）、[docs/adr/README.md](adr/README.md)、[AGENTS.md](../AGENTS.md)

---

## 1. 執行摘要與實驗環境

| 項目 | 實測值 |
| --- | --- |
| 基準 Commit / Branch | `49135ac`（`main`） |
| 編譯器工具鏈 | `rustc 1.100.0 (0ef1bc386 2026-11-09)`（`cargo build --release -p hrs-cli`，建置 `40.22s`） |
| 平行執行設定 | `4 vCPU` / `--threads 4`（`hrs-search` 確定性平行歸併，結果與 `--threads 1` 位元一致） |
| 探索指令 | `./target/release/hrs-cli search --track both --out-dir out/v0.1-full-discovery --threads 4` |
| 全量雙軌總耗時 | **`227.911s`（約 3 分 48 秒）**（保守軌 `220.94s`、受限膨脹軌 `6.96s`） |
| Schema / 資源檔位 | `schema_version: 1.0.0`｜標準平衡檔位（預設 `E_warm=2,000`、`E_hard=20,000`、`stage1_batches=200`） |
| `exit_gate` 結論 | **`gate_met = true`**（`min_exit_candidates = 3`）、**`exhausted_all_pools = false`**（未觸發任何 Fallback） |
| Discovery 通過數 | 守恆軌 **`267`** + 受限膨脹軌 **`13`** = 合計 **`280`**（不含 Control） |
| 含 Control 總通過數 | 守恆軌 **`275`**（含 `baseline_control` `8`）+ 受限膨脹軌 **`13`** = 合計 **`288`** |
| `causal-logic-candidate` (CLC) | 守恆軌 **`63`**（`primary` `58` + `baseline_control` `5`）+ 受限膨脹軌 **`3`** = 合計 **`66`** |

**策展紀律：** 依 [product-north-star](adr/product-north-star.md) 與 [verification-thresholds-scoring](adr/verification-thresholds-scoring.md) 規定，v0.1.0 版控精選 Atlas 嚴格收錄 **6 條 `primary` 主發現池核心宇宙 ＋ 1 條純邊反轉機制對照組（`cons-017-primary`）**，**完全排除 `baseline_control`（`2→2`）規則**，避免以已知基準灌水。

---

## 2. 雙軌三層過濾漏斗與完整淘汰分布

| 軌道 | 池別（`pool_stage`） | 籽圖套件 | Fallback | LHS 形狀 | 原始生成 → 濾網剔除 → 去重 → 唯一候選 | Stage 1 進階 / 淘汰分布（規則級） | Stage 2 進入 → 通過 / 失敗分布 | CLC |
| --- | --- | --- | :---: | ---: | --- | --- | --- | ---: |
| **Bounded Expanding** | `expanding_benchmark_2to4`（`benchmark_control`） | `expanding_minimal_2edge` | `F1=false`<br>`F2=false` | 1 | `1` → `{}` → `0` → **`1`** | 進階 **`0`**｜淘汰 `1`：`exponential_blowup: 1` | `0` → **`0`** 通過 / `0` 失敗 | `0` |
| **Bounded Expanding** | `expanding_primary_2to3`（`primary`） | `expanding_minimal_2edge` | 同上 | 3 | `460` → `unused_new_var: 40`, `rhs_disconnected: 24` → `196` → **`200`** | 進階 **`43`**｜淘汰 `157`：`frozen_early: 65`, `hub_blowup: 46`, `warmup_not_reached: 29`, `exponential_blowup: 17` | `43` → **`13`** 通過 / `30` 失敗（`stage2_experiment_b_and_d_failed: 12`, `stage2_experiment_d_failed: 12`, `stage2_experiment_b_failed: 6`） | **`3`** |
| **Conservative** | `conservative_baseline_2to2`（`baseline_control`） | `conservative_standard` | `F1=false`<br>`F2=false` | 3 | `31` → `strict_no_op: 3` → `12` → **`16`** | 進階 **`8`**｜淘汰 `8`：`short_cycle_detected: 7`, `hub_blowup: 1` | `8` → **`8`** 通過 / `0` 失敗 | **`5`** |
| **Conservative** | `conservative_primary_3to3`（`primary`） | `conservative_standard` | 同上 | 8 | `1160` → `rhs_disconnected: 60`, `strict_no_op: 8` → `482` → **`610`** | 進階 **`365`**｜淘汰 `245`：`frozen_early: 112`, `hub_blowup: 82`, `match_budget_backtrack_steps: 29`, `short_cycle_detected: 22` | `365` → **`267`** 通過 / `98` 失敗（`stage2_experiment_b_failed: 41`, `stage2_experiment_d_failed: 17`, `match_budget_backtrack_steps: 12`, `stage2_experiment_b_and_d_failed: 11`, `frozen_early: 6`, `short_cycle_detected: 6`, `hub_blowup: 5`） | **`58`** |

### 漏斗診斷重點

- **`expanding_benchmark_2to4`（Wolfram `2→4` 基準）被 Stage 1 正確攔截：** 唯一 1 條候選在 1 顆可匹配籽圖上觸發 `exponential_blowup`（其餘 4 顆為 `no_initial_match`），證明參數化爆炸判別在標準檔位下有效運作。
- **零 Fallback 升級：** 兩軌主池各自產出 `267` 與 `13` 條通過硬性條件之候選，遠超過出閘門檻 `min_exit_candidates = 3`，因此 `ran_fallback1 = false`、`ran_fallback2 = false`。
- **`NoInitialMatch` 與 `FrozenEarly` 嚴格分離：** 受限膨脹軌 `primary` 池的籽圖級 `no_initial_match` 佔 `704` 筆（保守軌 `primary` 佔 `187` 筆），依 [canonical-rule-dedup](adr/canonical-rule-dedup.md) 不計為淘汰或扣分；受限膨脹軌全部 `13` 條通過規則皆在 `minimal-path-2` 與 `minimal-path-2-rev` 雙雙通過。

---

## 3. v0.1.0 精選 6+1 策展宇宙總覽

> 所有條目皆來自 `primary` 發現池，並標記 `covers_reverse_dual = true`（代表規則覆蓋其全邊反轉對偶 $R^{\text{rev}}$）。`d_eff`／`R²` 為 `—` 代表實驗 A 有效半徑 `< 3`（JSON 嚴格存為 `null`，非 `0`）。

| # | Entry ID | 角色／原型 | 規則式（`LHS -> RHS`） | 總分 | `d_eff` | `R²` | `TVD` | `cov` | `front` | 最長壽命 | 穩定缺陷 | `sat` | `lcc` | `pass/app` | CLC | 推薦籽圖 |
| ---: | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: | --- |
| 1 | `exp-001-primary` | 膨脹軌核心：1D 絲狀流形＋缺陷生態 | `(0,1),(1,2) -> (0,3),(1,3),(2,0)` `[+1v]` | `91.3358` | `1.127` | `0.9975` | `0.0795` | `0.0172` | `0.600` | `49.0` | `389.0` | `0.121` | `1.000` | `2/2` | ✓ | `minimal-path-2` |
| 2 | `exp-002-primary` | 膨脹軌核心：2D 湧現流形 | `(0,1),(1,2) -> (0,1),(2,0),(2,3)` `[+1v]` | `71.0331` | `1.945` | `0.9971` | `0.0781` | `0.0109` | `0.800` | `10.0` | `1.0` | `0.314` | `1.000` | `2/2` | ✓ | `minimal-path-2` |
| 3 | `exp-004-primary` | 膨脹軌核心：3D 湧現流形＋嚴格因果不變 | `(0,1),(1,2) -> (1,3),(2,0),(3,0)` `[+1v]` | `59.3218` | `3.087` | `0.9860` | `0.0000` | `0.0127` | `0.600` | `0.0` | `0.0` | `0.404` | `1.000` | `2/2` | — | `minimal-path-2` |
| 4 | `cons-001-primary` | 守恆軌核心：總分王＋長壽缺陷真重連 | `(0,1),(0,2),(3,0) -> (0,1),(0,3),(3,0)` | `92.8267` | `1.674` | `0.9932` | `0.0689` | `0.0100` | `0.200` | `1000.0` | `11.0` | `0.081` | `1.000` | `1/4` | ✓ | `random-2out-150` |
| 5 | `cons-003-primary` | 守恆軌核心：類 2D 星狀真重連 | `(0,1),(0,2),(0,3) -> (1,2),(1,3),(2,1)` | `86.6000` | `2.123` | `0.9968` | `0.0689` | `0.0533` | `1.400` | `851.0` | `1.0` | `0.136` | `1.000` | `1/1` | ✓ | `random-2in-150` |
| 6 | `cons-068-primary` | 守恆軌核心：度數守恆真拓撲重連 | `(0,1),(1,2),(2,3) -> (0,2),(1,2),(3,1)` | `69.8007` | — | — | `0.0000` | `0.0658` | `0.700` | `700.0` | `62.8` | `0.056` | `1.000` | `4/4` | ✓ (`4/4`) | `torus-12x12` |
| 7 | `cons-017-primary` | **機制對照組**：純邊反轉（非拓撲重連） | `(0,1),(1,2),(2,3) -> (0,1),(2,1),(3,2)` | `78.5408` | `1.613` | `0.9992` | `0.0000` | `0.0584` | `0.650` | `500.5` | `3.0` | `0.132` | `1.000` | `4/4` | ✓ (`2/4`) | `random-2in-150` |

### 3.1 專題一：受限膨脹軌 — 1D / 2D / 3D 湧現維度三部曲

`exp-001-primary`、`exp-002-primary`、`exp-004-primary` 共用**完全相同的最小 2 邊有向路徑籽圖（`minimal-path-2`）與相同的 LHS `[(0,1),(1,2)]`**，且完全符合 `INV-01`（零內建座標／維度欄位）。僅僅改變新增節點 `3` 與原頂點 `{0,1,2}` 的 3 條有向連線方式，便湧現出橫跨 1D → 2D → 3D 的連續維度光譜：

- **`exp-001-primary`（`inj1|v3+1|0>1,1>2=>0>3,1>3,2>0`）— 1D 絲狀流形＋389 穩定缺陷生態：**
  - 有效維度 **`d_eff = 1.127`**（`R² = 0.9975`，雙籽圖分別為 `1.130` / `1.124`），光錐覆蓋率僅 `1.72%`，同時維持 **389 個穩定拓撲缺陷**（最長壽命 `49` 批）與滿分活躍平衡（`active_balance = 1.000`、`sat = 0.121`），標記 `CLC = true`（`minimal-path-2`, `minimal-path-2-rev`）。
- **`exp-002-primary`（`inj1|v3+1|0>1,1>2=>0>1,2>0,2>3`）— 2D 湧現流形：**
  - 全膨脹軌最接近理想二維流形：**`d_eff = 1.945`**（`R² = 0.9971`），光錐極緊緻（`cov = 0.0109`、`front = 0.800`）、`TVD = 0.0781`，並具 `life = 10` / `stable_defect = 1` 與 `CLC = true`。
- **`exp-004-primary`（`inj1|v3+1|0>1,1>2=>1>3,2>0,3>0`）— 3D 湧現流形＋嚴格因果不變：**
  - 湧現三維類體積成長：**`d_eff = 3.087`**（`R² = 0.9860`），`cov = 0.0127`，且達成嚴格因果度數分布不變（**`TVD = 0.0000`**）。需特別註記：此規則未獲得 `CLC` 標籤**僅因實驗 C 穩定缺陷數為 `0`**，並非因果漂移所致。

### 3.2 專題二：守恆軌真拓撲重連精選 vs. 純邊反轉機制對照

#### `cons-001-primary`（`inj1|v4+0|0>1,0>2,3>0=>0>1,0>3,3>0`）
- 守恆軌總分王（`92.8267`），切斷 `(0,2)` 並重連至 `(0,3)`（`dropped_vars = [2]`，屬於**非度數守恆真拓撲重連**）。
- 於 `random-2out-150` 上湧現碎形維度 **`d_eff = 1.674`**（`R² = 0.9932`）、`cov = 0.0100`、`TVD = 0.0689`，並維持 **1000 批長壽缺陷**（`stable_defect_count = 11`）與 `CLC = true`；其餘 3 顆標準籽圖在 Stage 1 進入 `short_cycle_detected`。

#### `cons-003-primary`（`inj1|v4+0|0>1,0>2,0>3=>1>2,1>3,2>1`）
- 3-out 星狀中心 `0` 的三條出邊全部剝離並重連為 `{1,2,3}` 上的有向三角結構（`dropped_vars = [0]`；嚴格維持各頂點入度 `lhs_in == rhs_in`，但改變出度與總度數）。
- 於唯一可匹配籽圖 `random-2in-150` 上湧現類 2D **`d_eff = 2.123`**（`R² = 0.9968`）、`life = 851`、`sat = 0.136`、`cov = 0.0533`、`CLC = true`（其餘 3 顆標準籽圖無 3-out 星狀子圖，屬 `no_initial_match`）。
- **關於 `INV-06` 孤點外圍停靠之忠實說明：** 在 `random-2in-150` 中因每節點初始入度皆為 `2`，規則剝離出邊後仍保留入邊，故該籽圖實測 `final_active_node_ratio = 1.000`；但在含有 `in_deg = 0` 源點之一般籽圖（或對偶規則 $R^{\text{rev}}$ 遇 `out_deg = 0` 匯點）上觸發 `dropped_vars = [0]` 時，會自然產生度數為 `0` 的孤立頂點，依 `INV-06` 核心絕不偷刪並於 `hrs-observer` 外圍孤點環清晰停靠。

#### 深度對照：`cons-068-primary`（真拓撲重連） vs. `cons-017-primary`（純邊反轉對照組）

兩者共享完全相同的 LHS 形狀 `v4|0>1,1>2,2>3`（4 頂點 3 邊有向路徑），皆通過全部 `4/4` 標準籽圖且 `TVD = 0.0000`，但底層拓撲機制截然不同——收錄 `cons-017-primary` 正是為了避免將靜態骨架之平凡 `TVD = 0` 與活體拓撲重組混淆：

| 對照維度 | `cons-068-primary`（真拓撲重連核心） | `cons-017-primary`（純邊反轉對照組） |
| --- | --- | --- |
| 規則式 | `(0,1),(1,2),(2,3) -> (0,2),(1,2),(3,1)` | `(0,1),(1,2),(2,3) -> (0,1),(2,1),(3,2)` |
| 無向骨架是否改變 | **是（真 2-switch 拓撲重連）**：拆毀 `(0,1),(2,3)`，新建跨弦 `(0,2),(3,1)` | **否（純邊方向反轉 / 自旋波）**：無向邊集 `{(0,1),(1,2),(2,3)}` 完全不變 |
| 總度數剖面（`lhs` → `rhs`） | `{0:1, 1:2, 2:2, 3:1}` → `{0:1, 1:2, 2:2, 3:1}`（**代數守恆**） | `{0:1, 1:2, 2:2, 3:1}` → `{0:1, 1:2, 2:2, 3:1}`（無向不變） |
| 出入度剖面 | `out`：`{0:1,1:1,2:1}` → `{0:1,1:1,3:1}`；`in`：`{1:1,2:1,3:1}` → `{1:1,2:2}` | `out`：`{0:1,1:1,2:1}` → `{0:1,2:1,3:1}`；`in`：`{1:1,2:1,3:1}` → `{1:2,2:1}` |
| `TVD = 0.0000` 成因 | **非平凡**：劇烈拓撲重連下因度數剖面代數守恆而嚴格穩定 | **平凡**：無向圖骨架從未改變，僅邊方向翻轉 |
| `d_eff` / `R²` | `—`（`valid_count = 0`；重連產生小世界捷徑使 BFS 有效半徑 `< 3`） | `1.613` / `0.9992`（僅繼承 `torus-12x12` 與 `chorded-ring-120` 原始靜態骨架幾何） |
| `torus-12x12` 缺陷生態 | `life = 979`、`stable_defects = 24`、`CLC = true` | `life = 0`、`stable_defects = 0`、`CLC = false` |
| `chorded-ring-120` 缺陷生態 | `life = 935`、`stable_defects = 1`、`CLC = true` | `life = 0`、`stable_defects = 0`、`CLC = false` |
| `CLC` 通過數 | **`4/4` 全籽圖達標** | `2/4`（僅 `random-2out-150` / `random-2in-150`） |

---

## 4. `hrs-observer` WASM 視覺抽檢實測紀錄

使用 `trunk 0.22.3` 建置 `crates/hrs-observer` 的 `wasm32-unknown-unknown` release 版本，於本機 HTTP 伺服器（`.wasm` MIME `application/wasm`）與遠端沙盒瀏覽器實際載入 `examples/v0.1-curated-atlas.json` 抽檢（全數條目標題含破折號 `—` 皆清晰無缺字，零 HUD `ConsoleErrors:`）：

1. **Atlas 匯入驗證：** 透過左側 **JSON I/O → Import JSON...** 匯入 `v0.1-curated-atlas.json`，側邊欄正確更新為 **`Rule Atlas (7 entries)`**，狀態列提示 `Loaded Rule Atlas 'v0.1-curated-atlas.json' (7 entries). Select an entry to init.`，零錯誤橫幅。
2. **`exp-002-primary`（2D 湧現流形）推進實測：**
   - 自 `minimal-path-2` 點擊 `Init R` 後連按 3 次 `Step +10` 至 **`Step: 30`**（`Status: Active`）：
   - 成長至 **`Alive Edges: 9464`**、**`Nodes: 9465 / 9465`**（`Isolated: 0`、`Active Ratio: 1.000`、`LCC Ratio: 1.000`、`Max Degree: 16 (hub 0.002)`、`Max Depth: 30`、`Total Events: 9462`、`Mean Fan-in: 1.870`、`State Hash: 0x50a9cc7a42806b42`、`1-WL Hash: 0xcbe137413b3c6fb9`）。
   - 畫布如期啟用唯讀效能保護標章 **`Visual Throttle Active (>5,000 edges — read-only)`**，下方因果 DAG 正常聚焦 `d=30`（`shown 250/250 | retained 9462 | floor Some(0)`）。
   - （備註：受限於超過 5,000 邊時瀏覽器單幀算繪負載高，本次即時點擊 `Run Exp A (d_eff)` 未產生新輸出；`d_eff = 1.945` / `R² = 0.9971` 為 `hrs-search` Stage 2 無頭完整量測結果。）
3. **`cons-068-primary`（度數守恆真重連）＋暫停 Fork & Flip 實測：**
   - 自 `torus-12x12` 點擊 `Init R` 後推進至 **`Step: 20`**（`Status: Active`）：`Alive Edges: 288`、`Nodes: 144 / 144`、`Isolated: 0`、`LCC Ratio: 1.000`、`Max Degree: 4 (hub 0.014)`、`Total Events: 992`、`Mean Fan-in: 2.410`、`State Hash: 0x1aba3c4bae3caf21`、`1-WL Hash: 0xcbb5737e19d9c63e`。
   - 於暫停狀態點擊畫布邊 `e2925 (100 -> 8)`（`birth_depth: 17`、`Event(EventId(879))`），順利進入 **Fork & Flip Sandbox**（翻轉為洋紅色 `e3264 (8 -> 100, depth 17, ExternalPerturbation)`，頂部顯示 `Exit Fork (Restore)` 與 `[Locked]`）。
   - 同步單步推進 5 次至 **`FORK step 5 | B:Active P:Active`**，右側 `Light-Cone (V_shared)` 即時顯示：`V_shared nodes: 144`、**`|Delta E_shared|: 46`**、**`R_front (hops): 5`**、**`covered_ratio: 0.0799`**、`disconnected_diff: 0`、`new_nodes (B/P): 0 / 0`、`boundary_deg_diff: 0`；畫布清晰呈現藍色（Baseline-only）與橘色（Perturbed-only）分岔光錐重連弦，底部因果 DAG 在 `d=17` 明確標出洋紅色菱形 **`Pert: e3264`**。

---

## 5. 完整重現與 `hrs-observer` 載入指令

```bash
# 1. 建置 hrs-cli release
cargo build --release -p hrs-cli

# 2. 驗證版控精選 Rule Atlas（應輸出 valid: true, atlas_entries: 7）
./target/release/hrs-cli validate --atlas examples/v0.1-curated-atlas.json

# 3. 重現 Phase 1.3 全量雙軌探索（輸出至 .gitignore 忽略的 out/）
./target/release/hrs-cli search \
  --track both \
  --out-dir out/v0.1-full-discovery \
  --threads 4

# 4. 另匯出 Top-10-per-track 輕量版與純 CLC 版
./target/release/hrs-cli export-atlas \
  --report out/v0.1-full-discovery/search_report.json \
  --out out/v0.1-full-discovery/rule_atlas_top10.json \
  --top-k 10
./target/release/hrs-cli export-atlas \
  --report out/v0.1-full-discovery/search_report.json \
  --out out/v0.1-full-discovery/rule_atlas_clc.json \
  --only-clc \
  --top-k 1000
```

**啟動 `hrs-observer` 互動檢視精選 6+1 宇宙：**

- 原生桌面版：`cargo run --release -p hrs-observer`
- 瀏覽器 WASM 版：`trunk serve --release --config crates/hrs-observer/Trunk.toml`（需已安裝 `wasm32-unknown-unknown` target 與 `trunk 0.22.3`）
- 匯入與操作：將 [examples/v0.1-curated-atlas.json](../examples/v0.1-curated-atlas.json) 直接拖放至視窗，或點擊左側 **JSON I/O → Import JSON... / Paste JSON...**；於 **Rule Atlas (7 entries)** 點選 **`Init R`**、**`R^rev`** 或 **`R^rev+S^rev`** 啟動，暫停時點擊任一邊即可進入 **Fork & Flip Sandbox** 觀察分岔光錐。
