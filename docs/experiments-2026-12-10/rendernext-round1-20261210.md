# RenderNext 第一轮：性能归因与技术限制（2026-12-10）

目标：RTX 3080 10GB、4K 输出、无插帧、不降画质。本轮只做归因、系统性候选筛选与外部方案调查。

## 1. 全量归因（重场景，span 40.62 ms）

| 类别 | ms | % | 来源 |
|---|---|---|---|
| 标题 compute | 13.84 | 34.1 | cardzones 全量程序列表（731 项/窗口） |
| 标题 draws | 10.27 | 25.3 | 970 个 draw 程序全量 |
| 层 pass | 9.30 | 22.9 | RT 3.83、DLSS 2.82、position copies 1.26、其余 1.4 |
| 队列空档 | 5.45 | 13.4 | between lists |
| 残差 | 1.58 | 3.9 | pass 列表 400 上限外的长尾 |

`marks not taken = 0`；残差是列表上限，不是未归因。没有单程序 >3 ms（top draw 2.05、top compute 0.46）。

## 2. 系统性候选筛选

### 2.1 全阶段普查（翻译器路线已关闭）
语料四种阶段（无 Gs/Hs）：

| 阶段 | 程序 | 指令 | ALU | 地址算术 | 标量 load | sample | wave | barrier |
|---|---|---|---|---|---|---|---|---|
| Ps | 8,529 | 14.01M | 73.8% | 6.4% | 6.5% | 1.2% | 0.18% | 0 |
| Ms | 6,688 | 6.09M | 66.6% | 8.6% | 5.7% | 0.26% | 0.22% | 0.22% |
| Cs | 2,677 | 14.19M | 70.3% | 8.0% | 7.0% | 0.81% | 0.19% | 0.00% |
| Vs | 1,169 | 0.54M | 74.3% | 10.7% | 5.5% | 0.28% | 0 | 0 |

- Ps 的 sample 密度 15.7/千指令，5,353 个 ≥4 次 → 正常 PBR/地形，不是冗余。
- Ms 的 barrier 约 2 条/程序，是 mesh 输出语义要求。
- DXIL 抽样（compute 60 个 + 重场景 Ps 23 个）：展开比 2.9×（均值）/3.5×（中位）；
  翻译器机制开销 = 描述符解析 1.6% + 边界钳制 3–4.7%（含标题自身 min/max）+ wave/共享 0.4%。
- **合计 ≤5–6% 的 DXIL 指令 → 按对应块换算，理论上限约 1.2 ms，现实 <0.5 ms。**
- 结论：逐 shader、wave64 模拟、翻译器指令优化三条线用数据关闭。

### 2.2 语义族分组（已完成：`LARP_SHADER_NAMES` 实跑）
容器名字表 `hash<TAB>name`（19,065 条，99.98%），程序哈希 = `blake3(容器).to_hex()[..16]`。
全量探针 + 名字表跑 90 s（36 个窗口，17.9 ms/帧已命名程序）：

| 族 | ms/帧 | 占比 | | 阶段 | ms/帧 | 占比 |
|---|---|---|---|---|---|---|
| other（无关键字） | 7.07 | 39.5% | | compute | 10.25 | 57.3% |
| skinning | 2.76 | 15.4% | | pixel | 7.37 | 41.2% |
| post | 2.52 | 14.1% | | mesh | 0.26 | 1.5% |
| gbuffer | 1.74 | 9.7% | | vertex | 0.02 | 0.1% |
| shadow | 1.17 | 6.6% | | | | |
| reflection | 0.96 | 5.4% | | | | |
| material | 0.65 | 3.6% | | | | |
| light / ui | 0.29 / 0.29 | 1.6% / 1.6% | | | | |
| volumetric / particle | 0.17 / 0.15 | 1.0% / 0.8% | | | | |

- 已命名的 17.9 ms 占标题侧约 24 ms 的四分之三；其余是 400 项上限外的小程序与未命名容器。
- **compute 占 57%**，与全量归因一致；skinning（2.76）与 post（2.52）是 compute 侧最大的两个语义块。
- `other` 39.5% 说明关键字规则只覆盖六成；要细化需人工看名字（`VTexTGTexTG`、`FSolidMul` 这类）。


### 2.2b compute 子系统分组（按名字，重场景 36 窗口）
| 子系统 | ms/帧 | kernel 数 |
|---|---|---|
| **软件光追**（Ray/RayBinning/Raytracing/IrradianceCache/ScreenProbes/FinalGather/BVH） | **2.30** | 54 |
| 后处理/亮度（Luminance/Bilateral/Resolve/Tonemap/Bloom） | 1.14 | 22 |
| 蒙皮/毛发（Skin/Strand/PerVert/Cloth） | 0.89 | 31 |
| 物理（Constraint/Simulate/Solve） | 0.89 | 15 |
| 剔除/Meshlet（Cull/Meshlet/Cluster） | 0.68 | 24 |
| 水/粒子 | 0.10 | 11 |

最贵的单个 kernel 只有 0.34 ms（`CS_MatMulAlignedOperation`），但**软件光追作为一个整体是 compute 侧最大的一块：2.30 ms / 54 个 kernel**。

**但可替换的只有「遍历类」**：仓库里已有 RayQuery 站点机制（`emit/sites/table.rs`，7 个程序、31 个站点），
当前重场景里只覆盖 **0.16 ms**。名字核对后，真遍历且未覆盖的候选是：

| kernel | ms | 说明 |
|---|---|---|
| `6d7fe774` CS_RaytraceVBuffer_RayBinning_ShaderBinning_Mixed_WithFar | 0.32–0.41 | 86 回边、397 load、35 LDS，真遍历 |
| `2dc364df` CS_FinalGather_0_1_1_0 | 0.23–0.29 | 疑似遍历（6 回边，待反汇编） |
| `940c2635` CS_FinalGather_1_1_1_0 | 0.14–0.17 | 同上，同族可复用 |

其余 1.4 ms 是 Shade/Resolve/Filter/raymarch，不适用 RayQuery。
**所以这条线的真实上限约 0.9 ms，不是 2.3 ms。**

**机理（本轮最重要的发现）**：站点在 ISA 里就是控制台的硬件求交指令
`image_bvh64_intersect_ray`。反汇编核对：已列的 `3592426e` 恰有 8 条、与表里 8 个 test 偏移逐一相等；
`6d7fe774` 有 7 条（测试偏移 0x0df4/0x278c/0x3a84/0x5324/0x6504/0x7c34/0xa5a4），
且两者的工作循环模板逐条相同（`ds_wrxchg_rtn_b32` 取 ray、`v_cmpx` 判有效），
说明它们出自同一代码模板，表里的 Site 模型可以直接套。
**未列入表的程序是在用软件仿真一条硬件指令**——这才是收益来源，也意味着真实总量可能
大于「RT 名字族」，需按 `image_bvh64_intersect_ray` 的出现程序求全量（已求，见下）。

### 2.2c 硬件求交指令的全语料普查（决定性数字）
全语料 19,068 个容器里，含 `image_bvh64_intersect_ray` 的程序只有 **24 个、78 条指令、全为 Cs**。
表里已覆盖 30 条（38%），未覆盖 48 条 / 18 个程序。

**但与 Atlas 求交集后：这 18 个程序里只有 1 个出现在测得的重场景中。**

| 程序 | 站点 | 重场景 ms |
|---|---|---|
| `6d7fe774` CS_RaytraceVBuffer_RayBinning_ShaderBinning_Mixed_WithFar | 7 | **0.319** |
| 其余 17 个（ScreenProbes 变体、TraceShadowRays、PPR、Collision、DeferredGather…） | 41 | **本场景 0** |

结论：这条线的**实测上限是 0.32 ms（约 0.8%）**，而且这是「仿真替换成硬件」的总成本上限，
净收益还要减去 RayQuery 自身开销。其余 17 个 kernel 属于其他场景（阴影/碰撞/延迟 gather），
要用它们得先找到对应场景并测出时间——但即便全部加总，78 条指令也不可能撑起 43% 的削减。
**「动标题」的真正大头不在 BVH 指令，而在几百个 kernel 的普通 ALU 工作。**

三个独立场景的交叉验证（未覆盖的 18 个 kernel 在日志里的出现次数与时间）：

| 日志 | 窗口 | 命中的未覆盖 kernel | 合计 |
|---|---|---|---|
| `atlas-1.log` | 37 | 0 个 | 0 ms |
| `atlas-full.log` | 37 | 0 个 | 0 ms |
| `atlas-names.log` | 36 | 1 个（`6d7fe774`） | 0.355 ms |

据此**暂停 BVH 站点实现**：0.8% 不影响任何帧率档位，却要承担站点标错的画面风险。
证据保留：`.tmp\bvh-programs.csv`（24 程序 / 78 指令）、`apps/larp/examples/bvh_scan.rs`（只读扫描器）。

**为什么不是「再花点时间就能做完」**：表里每个 `Site` 不是薄记录，而是约 90 行的逆向结论——
body 区间、decision 寄存器、commit 条件、candidates（t / hit kind / triangle / instance）、
7 个输出寄存器及其 `Meaning`、8+7 个 load 的 `Field`（Base/Geometry/InstanceIndex/…）、
view/roots/mask/tmin/flags。偏移能从反汇编抄，但**语义标签必须逐条读 walk 之后的代码**，
`plan` 只能抓结构不一致、抓不住语义标错（错了就是像素错误）。
78 条站点 × ~90 行人工判定，换来实测 0.35 ms —— 投入产出不成立，**不立项**。






### 2.3 GPU 侧微优化（已关闭）
- copy-queue 等待 1.3 ms：`0c77e59` 把它降到 0（诊断实测），但两对 A/B 中位
  **反而 +2.2 / +3.4 ms** —— 等待是 GPU 空闲，把拷贝挪进图形队列等于取消重叠。
- 其余层内小项（mip 0.48、上传 0.34、depth twin 0.30、present 0.08）是真实工作不是空档，
  削它们需要改数据通路，风险/收益不成立。

### 2.4 RT 资源更新（已完成测量）
探针实测稳态每帧：`builds 1.1–9.0，updates 4.5–10.7，top-level builds 4.1–4.65，
rehydrates 0.05–5.4，copies 0.05–1.4，updates without a structure 0.00`。
**标题每帧重建顶层（TLAS）约 4.5 次**，且没有把 update 当 build 做的浪费。
层内无法把 BUILD 改 UPDATE（D3D12 语义/内存需求不同），也无法廉价判定实例集是否变化。

## 3. 分辨率诊断（已完成）

`data\7952987A\settings.ini` 的 `upscaler_mode` 就是内部渲染分辨率。**默认已是 ultra performance
（0.333 比例，4K 输出实际内部约 1280×720）**。

| DLSS 档位 | 帧率 | 中位 | graphics queue 均值 | draws |
|---|---|---|---|---|
| ultra performance（0.333） | 29.6 | 33.3 ms | 22.01 ms | 4,188 |
| quality（0.667，像素 ×4） | 20.8 | 46.9 ms | 39.16 ms | 1,910 |

拟合 `22.01 = F + P`、`39.16 = F + 4P` → **像素 P ≈ 5.7 ms，固定成本 F ≈ 16.3 ms**。
像素只占约 1/4；分辨率和像素着色都不是杠杆，算法级目标必须落在 compute/几何/调度上。

## 4. 帧率上限（30 / 40 / 60）

| frame_rate | fps | 中位 | p95 | p99 | 最长 | 停顿窗口 |
|---|---|---|---|---|---|---|
| 30（默认） | 29.6 | 33.3 ms | 35.5 | 35.9 | 46.8 | 0/12 |
| **40（第一次）** | **40.6** | **24.2 ms** | 29.1 | 32.0 | 47.2 | **0/12** |
| **40（复测）** | **41.1** | **24.0 ms** | 27.4 | 31.2 | 57.0 | **0/12** |
| 60 | — | 36.2 ms | — | — | — | — |

游戏只有 30/40/60 三档，没有「无上限」；60 就是「不限 30」的上界，实测更慢。
**中轻场景 40 fps 已稳定成立**（两次采样），重场景回落 25–28 fps。

### 4b. 0.1% low：10 分钟浸泡与两次 1 秒长帧
```
时长 11.3 min，136 个 5 秒窗口
fps 29.4   中位 33.3 ms   p95 39.9   p99 46.4（max 202.6）   最长 1,020 ms
≥100 ms 的窗口 17 个（12.5%）   ≥50 ms 的窗口 45 个（33%）   停顿窗口 0 值帧
ERROR 0   device removed 0
显存：峰值 8,593 MB，最低预算 7,697 MB，超预算窗口 8 个
```
两个结论：
1. **40 fps 档只在轻中场景生效**：这一局始终 3,000+ draws，实际锁在 30（中位 33.3）。
2. **超预算不等于卡顿**：8 个超预算窗口里只有 1 个同时出现 ≥100 ms 帧；15 个 ≥100 ms 窗口
   是在预算内发生的。此前「超预算 68→38 ms」影响的是**平均帧时间**，不是 0.1% low 的长帧。
   所以「不卡顿」不能用腾显存换，它和低帧率是两件事。

**两次 1 秒长帧的归因：**

- `12:37:25`：5 draws/帧、显存 1,988 MB → **世界加载/切换**，游戏自身流程，层没有参与。
- `12:39:49`：1,796 draws/帧、显存 7,859/8,125（在预算内），标题线程最大站点仅 0.43 ms（放置）、
  trim 0.22 ms、无建堆 → **不在层的工作里**，属单帧的驱动/流式事件，无可归因的层内热点。

结论：稳态重场景里偶发的 1 秒帧，一类是加载（不可消除），另一类无层内归因；
「不卡顿」在层这一侧已经没有可改的项，剩下的只是这两类低频事件。

## 5. 阶段目标距离
| 目标 | 需要 | 现状 | 结论 |
|---|---|---|---|
| 稳定 30 fps | 33.3 ms | 轻/中场景锁 30，重场景 27–29 | ✅ |
| 40 fps | 25 ms | 中轻场景 40.6/41.1 fps、24 ms、零停顿 | 🟡 多数场景达成 |
| 45 fps | 22.2 ms | — | 需标题侧约 20% 削减 |
| 60 fps | 16.7 ms | — | 需 43% 削减，必须算法替换 |

## 6. 高收益候选（需数据支撑后立项）

| 候选 | 上限 | 前置证据 | 风险 |
|---|---|---|---|
| TLAS 实例集去重/增量 | RT 3.8 ms | 同一帧内 4.5 次顶层构建有多少实例集相同（新探针） | 中 |
| 标题 compute 算法替换 | 13.84 ms | 语义族分账 + 逐算法理解 | 高 |
| 遮挡/网格剔除 | draws 10.27 中被剔除部分 | 需证明当前剔除不足 | 高 |
| VRS Tier 2 | ≤5.7 ms | 感知画质，独立轨道 | 中（画质） |
| 异步 compute 重叠 | ≤ 队列空档 | 实测拷贝挪队列为负，需 profiler | 中 |

## 7. 外部算法调查

只列与实测块直接对应、有官方可复用实现的候选：
- **VRS Tier 2**：对应像素 5.7 ms，上限 5.7 ms，属感知画质（独立轨道，不计入严格无损）。
- **FidelityFX SPD**：对应多级降采样，属 pass 融合；我们没测到独立的降采样 pass 耗时，暂无收益证据。
- **遮挡剔除 / Mesh Shader 剔除**：对应 draws 10.27 ms，需先证明当前剔除不足。
- **DXR BUILD/UPDATE 策略**：对应 RT 3.8 ms，需引擎层改。
- compute 13.84 ms **没有现成等价实现**，只能逐算法理解后替换。

## 8. 资源版本追踪（TLAS 路径已实测并关闭）

现状：位置拷贝 1.26–4.3 ms/帧（每帧重传顶点位置）；RT 顶层每帧重建 4.5 次；
层内已有 write-watch 与 `ask_once`，但只能看到写入，不能判定数据属于哪个物体的哪一版。

可信追踪四要素（必须来自引擎语义，不能靠地址猜测）：
1. **资源身份**：从标题的创建调用取得语义句柄（skinned vertices、instance buffer、light buffer…）；
2. **版本号**：在写入该资源的 draw/dispatch 上递增（层能看到写入命令，可作版本边界）；
3. **消费者集合**：记录哪些 pass 读它，读写关系即依赖边；
4. **失效规则**：写后读必须重算，读后写可复用。

落地顺序：先做 instance buffer / light buffer 两类，用版本号跳过重复的 TLAS 重建。
前提是先证明同帧内重复构建的实例集是否相同（新探针：记录每次顶层构建的实例缓冲地址与代号）。

### 8b. 第一个要素已落地并实测（`agent/tlasdup-20261210` @ `0bef1c5`）
在顶层构建路径记录每次 `inputs.Anonymous.InstanceDescs`（实例表地址），每 5 秒输出：
`tlas duplicates per frame: X top-level builds, Y distinct instance tables, the most repeated N times`。
统计逻辑抽出为纯函数 `repeats()`，配 4 个单元测试（`cargo test -p larp-gpu` 444 通过）。

**重场景实测（两版探针）：**

| 指标 | 每帧 | 一个 5 s 窗口内 | 含义 |
|---|---|---|---|
| 顶层构建 | 4.00 – 4.71 | ~680 次 | 每帧建 4–5 个顶层 |
| 不同实例表 | 0.20 – 1.39 | ~30 张 | 同一张表被多个结构共用 |
| 不同（表, 结构）对 | 0.45 – 1.58 | 68–237 对 | — |
| 不同结构 | 0.03 – 0.04 | ~5 个 | 全场只有约 5 个 TLAS |
| 单结构最多被建 | — | **131–154 次** | ≈ 每帧一次 |

**结论：不存在帧内冗余。** 全场约 5 个顶层结构，每个每帧重建一次，共 4–5 次/帧——
这正是动态场景的正常行为，不是重复劳动。「同一张实例表一帧用 3–4 次」是**多个结构共用一张表**，
不是同一结构被重复建。因此：

- 按（实例表, 结构）去重**没有收益**；
- 要跳过重建，只能判定「实例数据这一帧没变」，那需要读 GPU 上的实例缓冲做比较，
  成本与 RIS 相当，不划算；
- **RT 的 1.3–3.8 ms 是合法工作，兼容层内不可削减**，这条线到此关闭。

资源版本追踪的四要素中，「资源身份」与「构建粒度」已实测清楚；「版本号 / 消费者集合 /
失效规则」在 TLAS 这条路上不需要再建——它作为结论的证据比作为实现更有价值。




## 9. 硬件计数器（PIX 已装，抓取受阻）

```
nv-nsight-cu-cli absent, nsys absent, nvsp absent, GPUView absent
Microsoft PIX 2612.02 已通过 winget 安装成功（C:\Program Files\Microsoft PIX\2612.02）
```

实测尝试与结论：
- `pixtool attach <pid> … take-capture` → **PIXTOOL17：GPU Capture is not supported for processes
  not launched for GPU Capture**（attach 只能做时序，不能做 GPU 抓取）。
- `pixtool launch larp.exe --command-line=…`：参数的引号/空格解析反复失败——
  `--command-line="…"` 形式能启动但参数未送达（进程立即退出、无日志），
  `--command-line=…`（无引号）报 `Unknown option`，空格分隔形式报 `Unknown option 'command-line'`。
- 因此**硬件单元级数据仍未取得**。可行路径剩两条：
  1. 用 PIX 图形界面「Launch Win32 Application」手动填参数启动一次（需要人在场点几下）；
  2. 在层里加一段**可编程抓取**（`WinPixEventRuntime` 的 `PIXBeginCapture`，env 触发一次），
     由层自己发起抓取——改动小、可复用，但属于新代码。

### 9b. 可编程抓取的实测进展
- 层里**本来就有** PIX 集成：`crates/larp-gpu/src/pix/mod.rs` 的 `LARP_PIX=1` 会从
  `%ProgramFiles%\Microsoft PIX` 加载 `WinPixGpuCapturer.dll`。
- 实测把 `LARP_PIX=1` 打开后：日志里没有任何 PIX 行（既没有「已加载」也没有「没找到」），
  而且标题停在 **10 draws/帧** 长达 4 分钟、帧计数仍在涨（帧在跑、世界没出来）。
  说明这条既有集成在 2612.02 版 PIX 下**没有真正生效或造成停滞**。
- 已取到 `WinPixEventRuntime` 官方包（NuGet，173 KB）：`bin\x64\WinPixEventRuntime.dll` +
  `pix3.h`，其中可编程抓取入口是 `PIXBeginCapture2(flags, params)` / `PIXEndCapture(discard)`，
  以及按帧抓取的 `PIXGpuCaptureNextFrames(path, n)`。
- 下一步（未做）：在层里加一个只在 `LARP_PIX_CAPTURE=<path>` 时生效的模块，
  动态加载该 DLL 并调 `PIXGpuCaptureNextFrames(path, 1)`，由层自己发起一次 GPU 抓取；
  之后用 `pixtool open-capture … save-event-list --counters=*` 导出计数器 CSV。

### 9c. 可编程抓取实做结果（分支 `agent/pixcap-20261210`）
按第 9b 的第 2 条实现了 `crates/larp-gpu/src/pix/capture.rs`（`LARP_PIX_CAPTURE` 触发，
`LARP_PIX_CAPTURE_AT` 延时，Begin → 下一次 present End），实测四种组合：

| 尝试 | 结果 |
|---|---|
| 只加载 `WinPixEventRuntime.dll`，调 `PIXGpuCaptureNextFrames` | **该入口不在导出表**（runtime 不导出它） |
| 改调 `PIXBeginCapture2(2, null)` / `PIXEndCapture(0)` | `0x8007007E`（ERROR_MOD_NOT_FOUND：缺 capturer） |
| 先加载 `WinPixGpuCapturer.dll` 再调 | `0x80070057`（E_INVALIDARG，Begin 被拒）；End `0x8000000E` |
| 既有 `LARP_PIX=1`（层的 PIX 集成） | 日志无 PIX 行，标题停在 10 draws/帧 4 分钟 |

**结论：PIX 的 GPU capture 需要 PIX 工具本身驱动进程（launch），进程内 `PIXBeginCapture2`
这条路径在 2612.02 上不接受我们的调用。** 硬件计数器仍未取得；剩下要么用 PIX 界面手动
Launch 一次，要么换 Nsight Graphics（同样需要安装与驱动进程）。
探针代码保留在分支上，未合入、未发布，运行目录已恢复发布版。

### 9d. 替代的硬件级信号（已实测：ALU 受限，不是带宽受限）
`nvidia-smi` 可用，能按秒给到硬件聚合计数。干净运行（无 PIX、重场景 3,976 draws、
预热 45 s 后 60 s）实测：

```
SM 利用率    平均 77%   最高 100%   （60/60 个样本都 >50%）
显存利用率   平均 10%   最高 13%
SM 频率      平均 1924 MHz
帧时间       中位 33.3 ms，p95 34.6，最长 46 ms，0 个停顿窗口
```

**结论：重场景是 SM/ALU 受限，显存控制器几乎闲置（10–13%）。**
这一条直接决定优化方向：带宽布局、纹理压缩、内存合并类优化基本无收益；
有收益的是减少指令数、改善占用率、削减分支与 wave 模拟。
（此前 PIX 下采到的 SM 16% / 显存 13% 是抓取层错开渲染节奏的假象，已弃用。）






## 10. 本轮各项的状态（含未达成项与原因）

| 计划项 | 状态 | 证据 / 原因 |
|---|---|---|
| 完整 GPU 归因（全量程序） | ✅ | span 40.62：compute 13.84 / draws 10.27 / 层 9.30 / 队列 5.45 / 残差 1.58 |
| 按算法分类 | ✅ | 语义族：compute 57.3%、蒙皮 15.4%、后处理 14.1%、G-Buffer 9.7%… |
| 按硬件瓶颈分类 | 🟡 聚合级 | **SM 77%（峰值 100%）、显存 10–13% → ALU 受限**；无 per-unit 计数器 |
| 分辨率诊断（像素 vs 固定） | ✅ | 像素 P≈5.7 ms、固定 F≈16.3 ms（0.333→0.667 拟合） |
| 无帧率限制 vs 30 | ⚠ 不可测 | 游戏只有 30/40/60 三档，60 即上界（36.2 ms，更慢） |
| 系统性优化筛选 | ✅ | 翻译器 ≤6%（现实 <0.5 ms）；逐 shader 长尾；拷贝挪队列为负 |
| 资源更新机制 | ✅（结论） | TLAS 每帧 ~5 结构各建一次，**无帧内冗余**，去重零收益 |
| 硬件计数器（Occupancy/Warp Stall/RT Core） | ❌ | PIX 无法驱动本层（三种方式均失败）；Nsight Graphics 未安装 |
| 30 fps 稳定 | ✅ | 轻/中场景锁 30，零停顿窗口 |
| 40 fps | 🟡 | 中轻场景两次实测 40.6 / 41.1 fps、中位 24.0–24.2 ms、零停顿；重场景回落 25–28 |
| 45 fps | ❌ | 需标题侧再削 ~20%，本层无可动项 |
| 60 fps | ❌ | 需削 43%；像素已是最低档、层/队列可动 ≤7 ms，只能算法替换 |

**未达成项的阻塞点**：
1. **per-unit 计数器**：需要 PIX 能挂上本层（PIX 无法 launch 带参进程、也无法捕获本层的 D3D12 代理），
   或安装 Nsight Graphics（同样要驱动进程；本机 winget 只有 Nsight Compute）。
2. **45/60 fps**：不是工具问题，是标题工作量；本层可动项合计 ≤7 ms，数学上到不了 25 ms。


## 11. 技术限制（已用数据确定）

1. 帧时间由标题自己 24.1 ms（compute 13.84 + draws 10.27）主导，层与队列合计 14.75 ms。
2. 层可以清零的部分只有约 7 ms（含 DLSS 2.82 不能动），不足以到 25 ms。
3. 没有单个 shader/pass 超过 3 ms，全部是长尾 → 不存在「优化一处拿 5 ms」的机会。
4. 像素成本只占 5.7 ms 且已在最低分辨率档，降分辨率不是杠杆。
5. 因此 45 fps 以上的唯一路径是「标题侧工作量减少」，不是兼容层继续微调。
