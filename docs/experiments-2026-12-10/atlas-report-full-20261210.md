# Atlas 全量归因 — atlas-full（2026-12-10）

采集：探针构建 `BE06C205`（`agent/atlas-full-20261210`：cardzones 列表上限 pipeline 400、程序**全量**），
`LARP_CARD_TIMES=1`，预热 45 s 采 90 s；draws 峰值 5,715；26.3 fps、median 34.6、p95 50.5、p99 65.6、最长 180.3 ms。
日志：`_analysis\atlas-logs\atlas-full.log`。
解析：`atlas_full_analyze.ps1 -MinGpuMs 25` → **24 个重窗口**，均值 graphics queue 35.16、between lists 5.45、
**span 40.62 ms**；`marks not taken 0.00`；kinds/窗口 1,301。

> card times 自身约 +1.5 ms/帧读数开销；占比按实测 span 40.62 ms。
> **pass 列表仍截断**：构建把 `the heaviest` 从 40 提到 400 项，但 1301 种里只列 400（未列的 901 种是残差来源）。
> **程序列表全量**（`all N of them`，每窗口 508 个、峰值 731；24 窗口并集 970 个）。

## 1. 全量归因（ms/帧，占 span）
| 类别 | ms | % | 说明 |
|---|---|---|---|
| LAYER（层 pass） | 9.30 | 22.9% | 见 §2 |
| TITLE draws（全部程序） | 10.27 | 25.3% | 10.27 = 970 个 draw 程序之和（全量，无截断） |
| TITLE compute（pass 列表） | 13.84 | 34.1% | **最大单块**；下界（可能还含残差中的 compute 尾巴） |
| OTHER pass | 0.19 | 0.5% | list start 等 |
| QUEUE gaps（between lists） | 5.45 | 13.4% | GPU 空闲/节拍 |
| **残差** | **1.58** | **3.9%** | 见下 |

**残差 1.58 ms 是什么**：不是 `marks not taken`（=0，排除时间戳溢出）；不是 attach/upload（layer 的 uploads 已计 0.335）；
也不是位图未归因的 draw（程序列表全量，draws 已 10.27）。它就是 **pass 列表 400 项上限之外的那 901 种小项之和**
（每个 < 约 0.05 ms 的长尾命令）。对比 atlas-1（上限 40）时同一残差是 **16.22 ms**——二者之差正是上限隐藏的 compute/draw 项。

## 2. 层 pass 明细（ms/帧）
| 项 | ms |
|---|---|
| layer: ray-tracing structure builds | 3.825 |
| layer: DLSS upscaling | 2.821 |
| layer: position copies for the builds | 1.258 |
| layer: mip handles' copies | 0.478 |
| layer: uploads into texture objects | 0.335 |
| layer: depth textures and their twins | 0.296 |
| layer: index decodes for the builds | 0.120 |
| layer: the present's copy | 0.082 |
| layer: copies back behind the lists | 0.081 |
| layer: quantised positions for the builds | 0.001 |

> RT builds 在两次跑之间从 1.331（FE56DC18）跳到 3.825（本跑），position copies 反向 2.448→1.258：
> RT 动态工作**跑间方差大**，单跑数字要用中位/更长采样稳定。

## 3. Top 50 draw 程序（ms/帧，%span）
（`pixel`/`mesh` 为 pipeline 最后一阶段的程序；全量 970 个的和 = 10.27 ms / 25.3%）

| # | ms | % | 程序 |
|---|---|---|---|
| 1 | 2.049 | 5.0% | pixel 6318f669e4f17d65 |
| 2 | 0.320 | 0.8% | pixel 6695d7f5e3f6d351 |
| 3 | 0.251 | 0.6% | pixel 398971d1222d8f95 |
| 4 | 0.239 | 0.6% | pixel d9fcb8a4425fc59b |
| 5 | 0.223 | 0.5% | pixel 64ea0f3428db6a24 |
| 6 | 0.208 | 0.5% | pixel 2d0cace65bc05bb2 |
| 7 | 0.182 | 0.4% | pixel 43fc2af1f70920f1 |
| 8 | 0.179 | 0.4% | pixel 62306a1922b106e8 |
| 9 | 0.177 | 0.4% | pixel 11f05e25425baf60 |
| 10 | 0.174 | 0.4% | pixel 59b1ba494f18c894 |
| 11 | 0.167 | 0.4% | pixel 2af15279e972b948 |
| 12 | 0.164 | 0.4% | pixel 48e74d16cbfa45e3 |
| 13 | 0.156 | 0.4% | pixel 3084ebdc38f9b9ec |
| 14 | 0.143 | 0.4% | pixel 818a9a0ec6a53abb |
| 15 | 0.140 | 0.3% | pixel 659fe9cae59dbd88 |
| 16 | 0.137 | 0.3% | pixel 43e24028d4a1faef |
| 17 | 0.127 | 0.3% | pixel 6539386abadf88c7 |
| 18 | 0.117 | 0.3% | mesh db875f50a166bd91 |
| 19 | 0.102 | 0.3% | pixel 5510a9fd27ceb4b1 |
| 20 | 0.096 | 0.2% | pixel 47ec43235084505f |
| 21 | 0.088 | 0.2% | pixel 1cd9bc634417a981 |
| 22 | 0.085 | 0.2% | pixel b30b0ce52e51bc0c |
| 23 | 0.085 | 0.2% | pixel 6a3a8d3fe52b4eab |
| 24 | 0.084 | 0.2% | pixel 5460ce5f3b925eee |
| 25 | 0.082 | 0.2% | pixel 7d85c9cab3c80721 |
| 26 | 0.082 | 0.2% | pixel 21e71a8255a23fba |
| 27 | 0.079 | 0.2% | mesh 9b330a4c15bc3e97 |
| 28 | 0.078 | 0.2% | pixel a944b2f732760372 |
| 29 | 0.074 | 0.2% | pixel f23ac5187c49056a |
| 30 | 0.074 | 0.2% | pixel f727a54090bff05e |
| 31 | 0.074 | 0.2% | pixel b0e293b1b8fa5a77 |
| 32 | 0.074 | 0.2% | pixel 01999631eaafe981 |
| 33 | 0.070 | 0.2% | pixel d4f7cbbbf181e452 |
| 34 | 0.066 | 0.2% | pixel 94d281151ca58b4f |
| 35 | 0.065 | 0.2% | pixel 3711fdad456538a1 |
| 36 | 0.064 | 0.2% | pixel 73644c6a0b7b5b35 |
| 37 | 0.064 | 0.2% | pixel b37565055f2f7d3b |
| 38 | 0.059 | 0.1% | pixel e3bcc5316b65b7b0 |
| 39 | 0.057 | 0.1% | pixel 19acd330dacc8f32 |
| 40 | 0.055 | 0.1% | pixel a78d088fa55aa495 |
| 41 | 0.054 | 0.1% | pixel 7115e46a79c78f98 |
| 42 | 0.050 | 0.1% | pixel f710ed8f1038035e |
| 43 | 0.050 | 0.1% | pixel 5ad3a82b1c3cc63a |
| 44 | 0.050 | 0.1% | pixel 6b243b1af419b934 |
| 45 | 0.048 | 0.1% | pixel e070816c3b889df0 |
| 46 | 0.047 | 0.1% | pixel f758c2f8e6b9b517 |
| 47 | 0.047 | 0.1% | pixel 43b4c00d725ac9c7 |
| 48 | 0.046 | 0.1% | pixel a9a0b814cd938ec0 |
| 49 | 0.044 | 0.1% | pixel c5d4ff74b695d1f2 |
| 50 | 0.044 | 0.1% | pixel 55cf1a9737f7672f |

## 4. Top compute 程序（ms/帧，%span；下界）
| # | ms | % | 程序 |
|---|---|---|---|
| 1 | 0.464 | 1.1% | compute f8425d3c03df62a0 |
| 2 | 0.462 | 1.1% | compute 6d7fe7745ab9c6d8 |
| 3 | 0.372 | 0.9% | compute 48426bae580a080c |
| 4 | 0.281 | 0.7% | compute 2dc364df5d3278b8 |
| 5 | 0.240 | 0.6% | compute fd46520032208bed |
| 6 | 0.224 | 0.6% | compute a53a7977fe762268 |
| 7 | 0.219 | 0.5% | compute eae3498e6553afa8 |
| 8 | 0.217 | 0.5% | compute 87bf9e3f2bf2f052 |
| 9 | 0.214 | 0.5% | compute 5a51983c7d66607b |
| 10 | 0.189 | 0.5% | compute 34fb51b8a0312e82 |
| 11 | 0.179 | 0.4% | compute 940c2635dc1312f4 |
| 12 | 0.175 | 0.4% | compute 0a5ecfee6b79e13b |
| 13 | 0.167 | 0.4% | compute 5cf00dc39042edaf |
| 14 | 0.163 | 0.4% | compute 4a05640ec16718ad |
| 15 | 0.158 | 0.4% | compute bc6ca78d5425c179 |
| 16 | 0.152 | 0.4% | compute a25ed0e3d4d521ba |
| 17 | 0.151 | 0.4% | compute 191ecaed66eea3b1 |
| 18 | 0.143 | 0.4% | compute 93cbd0fbe56c13e3 |
| 19 | 0.137 | 0.3% | compute cf7a9d328289d2a8 |
| 20 | 0.133 | 0.3% | compute 9146291b38ea9ce1 |

top 20 compute 合计 ≈ 4.4 ms；compute 总 13.84 ms → 其余 ~9.4 ms 是更多小 compute 程序的尾巴。

## 5. 结构分组（数据可证；语义族需名字表）

**按阶段（精确）**
- draw 程序：pixel 9.79 ms（24.1%）、mesh 0.45（1.1%）、vertex 0.03（0.1%）。
- compute：13.84 ms（34.1%）。
- 说明：`last stage` 取 pipeline 的最后一阶段，mesh+pixel 的 pipeline 记在 pixel，所以 mesh 很小不代表几何不用 mesh。

**Pareto（draw）**
- ≥1.00 ms：1 个，2.05 ms（5.0%）
- ≥0.20 ms：6 个，3.29（8.1%）
- ≥0.10 ms：19 个，5.25（12.9%）
- ≥0.05 ms：42 个，6.92（17.0%）
- 全部 970 个：10.27（25.3%）

**draw 配对**：283 个 `mesh + pixel` 配对、121 个 `vertex + pixel` 配对（配对数量，非时间）。
top 配对：`vertex 7affbd5b + pixel 6318f669` = 2.049 ms（即 top1 的全部）。

**语义族（光照/阴影/反射/G-Buffer/后处理/体积/UI）——做不到，原因明确**
- 报告里的程序名是 16 位十六进制（64-bit 程序哈希），**没有名字**；`cardzones` 支持 `LARP_SHADER_NAMES`（`hash<TAB>name`），但仓库、游戏目录、`_analysis` 都没有这样一份名字表。
- 缓存里 `cache-shared\shaders\*` 的文件名是 **64 位十六进制（256-bit）**，与 64-bit 程序哈希不是同一 key，无法据此反查 DXIL/名字。
- 因此只能给上面的**结构分组**（阶段/Pareto/配对）；要语义族，需要：
  1) 用 `LARP_SHADER_NAMES` 喂一份 `hash<TAB>name` 表（层会自动把报告名变成 `name [stage hash]`），或
  2) 装 PIX/RenderDoc 抓一帧，看 per-draw shader 名与绑定。

## 6. 有没有单程序 >3 ms？
**没有。** top draw = 2.049 ms（5.0%），top compute = 0.464 ms（1.1%）。
- draw 侧：top 6 合计 8.1%，其余 964 个 17.2% → **典型长尾**。
- compute 侧：top 20 合计 4.4/13.84，其余 ~9.4 → 也是长尾。
- 结论：**不存在“一个 shader 吃掉 3 ms”的单点**；逐程序优化最多每项 ~0.3–0.4 ms。

## 7. 与 atlas-1（FE56DC18，cap 40/30）对比

| 项 | atlas-1（cap40/程序30） | atlas-full（cap400/全量） | 差 | 说明 |
|---|---|---|---|---|
| span | 42.41 | 40.62 | −1.79 | 跑间方差 |
| LAYER | 7.72 | 9.30 | +1.58 | RT builds 1.33→3.83；position copies 2.45→1.26 |
| QUEUE gaps | 4.67 | 5.45 | +0.78 | 以行首 `between lists` 为准（早前 7.40 是子项重复计数，已修正） |
| TITLE draws | 8.38（top30） | 10.27（全量） | +1.89 | top30 已覆盖 draws 的 ~82% |
| TITLE compute | 5.32（cap40） | 13.84（cap400） | **+8.52** | **上限隐藏了 compute，不是场景差异** |
| 残差 | 16.22 | 1.58 | −14.64 | 同一个上限效应 |

**一致的部分**：DLSS ~2.82–2.85、layer 结构、queue gaps ~4.7–5.5。
**不一致的部分**：RT builds/position copies 的跑间波动；以及 compute 的巨大差异（纯上限造成）。

## 8. 结论与优先级

1. **标题 compute 13.84 ms（34%）是最大单块**，超过 draws（10.27/25%）和层（9.30/23%）。这些是标题记录的
   dispatch；若它们是 larp 翻译的 console compute 程序，**翻译效率是最高价值的标题侧杠杆**（池子大、长尾）。
2. **标题 draws 10.27 ms 长尾**：top1 2.05（5%），top6 8%，逐 shader 收益 ≤~0.4 ms。
3. **层 9.30 ms**：RT builds 3.83（跑间 1.3–3.8，需查动态结构）、DLSS 2.82（必要）、position copies 1.26
   （memo 判死）、mip/upload/depth 合计 ~1.1（无已证安全闸）。
4. **队列 gaps 5.45 ms**：含 copy-queue 等待 ~1.5（目标 2 构建 546E6622 已针对）、`a submission not yet sent`
   ~1.9（CPU 节拍，归提交侧）。
5. **残差 1.58 ms** 只是 pass 列表 400 上限外的长尾；`marks not taken=0`，不是时间戳问题。

## 9. 下一步
- 想要**语义族合计**：给一份 `LARP_SHADER_NAMES`（`hash<TAB>name`）或装 PIX 抓一帧；我把分组补上。
- 建议**加长采样到 3 分钟**并跑 **驾驶/战斗/室内** 各一局，稳定 RT 方差并确认 compute 结构。
- compute 13.8 ms 值得单开一条**翻译器 compute 效率**分析（离线：逐程序 DXIL 指令/取样/边界检查对比）。
