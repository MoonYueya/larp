# 夜间自动化结果（2026-12-10 深夜）

## 测试

| crate | result |
|---|---|
| larp-gpu | 436 passed / 0 failed |
| larp-hle | 360 passed / 0 failed |
| larp-shader | 62 passed / 0 failed |
| **合计** | **858 passed / 0 failed** |

## 自动化 A/B（`run-measure.ps1`，同一流程各 60 秒采样）

| | a2off（开关关） | a2on（开关开） |
|---|---|---|
| fps | 28 | 27 |
| median | **36.6 ms** | 37.6 ms |
| worst | 52.7 ms | 49.1 ms |
| draws | 1,449 | 1,413 |
| errors | 0 | 0 |
| **最慢放置** | **67.6 ms** | **670.6 ms** |

结果文件：`a2off.json` / `a2on.json`（Larp 目录）。

## 判读

**开关无效，不是有效但收益小。** 窗口计数证明：

```
prebuilt   = 0      （14 个窗口全为 0）
not served = 198    （全部请求被拒）
```

原因：预建沿用放置路径的银弹 `may_grow`，而 `target = budget − max(budget/16, 256MB)`。
实测 `used`（7,459–7,860 MB）长期高于 `target`（约 7,100–7,450 MB），所以 `may_grow` 恒 false。
**恰好在我们需要预建的场景里，闸门必然拒绝。**

已要求子会话把闸门改成：预建用 `used + grown + bytes <= budget − 64MiB`，
放置路径仍守 `target`（那条线关系到标题流式池与低模）。

## 夜间计划

子会话交回新构建后，用同样的自动化流程再跑一次 A/B（不需要用户操作）：
`run-measure.ps1 -Name a2off2` 与 `run-measure-a2.ps1 -Name a2on2`。

## 第二轮 A/B（A2b `7FEF56A4`，闸门改为 `budget − 64 MiB`）

| | a2off2（关） | a2on2（开） |
|---|---|---|
| fps | 28.2 | 27.6 |
| median | 36.3 ms | 36.4 ms |
| worst | 51.6 ms | 47.0 ms |
| draws | 1,501 | 1,410 |
| **最慢放置** | 117.5 ms | **417.7 ms** |

**仍然无效，但原因变了：**

```
enable 行存在（开关生效）
prebuilt: 10 个窗口全部 0
not served: 130
显存每点采样均满足 used + 16 + 64 <= budget（全部 True）
```

所以不是预算拒绝，而是 **worker 永远是迟到者**：放置先同步建块（`how` 低位置 8），
之后才发请求；worker 拿到请求时池里已经有刚落进去的块，seed 直接落进去，
`made=false` → 记为 `not served`。这个设计只可能帮到同一突发的第 2、3、4 次建堆，
帮不到最慢的第 1 次。

建议改法（已发给子会话）：把触发放到「池空闲不足一块」时（放置之前），
或让 worker 常驻维持每池一块空闲（代价 48 MiB）。

## 第三轮 A/B（A2c `DA68BBB7`，低水位触发）

| | a2off3（关） | a2on3（开） |
|---|---|---|
| fps | 27.6 | 27.1 |
| median | 36.3 ms | 38.7 ms |
| worst | 49.4 ms | 46.0 ms |
| draws | 1,456 | 1,448 |
| **最慢放置** | 561.4 ms | **617.3 ms** |

**机制成功，但尖峰未消：**

```
prebuilt   = 46    （上一轮 0）
not served =  7    （上一轮 130）
逐窗口：3/1/4/3/27/3/2/2/1
```

唯一一条 ≥100 ms：

```
ms=617.3  size=196,608 (192 KB)  how=65544  frame=1278  tid=32572  in_frame_ms=697.5
```

`how=65544` = `0x10008`：**建了堆、没走重试**（grow=1，预算允许）。worker 预建了 46 块，
这次仍没赶上：w5 一个窗口就预建了 27 块，说明突发节奏远快于 2 MiB 的低水位余量。

已建议把低水位抬到 8 MiB（BLOCK 的一半），并请它加「worker 建块持锁时长」计数，
确认预建不与标题线程抢同一把锁。

## 第四轮 + 定位到真正的根因

A2d（`d0fc598`，8 MiB 水位 + 自适应 seed + worker 计时）两轮自动化：

| | a2off4 | a2on4 | a2off5 | a2on5 |
|---|---|---|---|---|
| median | 33.3 | 34.2 | 36.1 | 37.7 |
| 最慢放置 | 14.1 | 175.2 | 11.7 | **70.5** |
| worker 建块 | — | 1569 | — | **5.07** |

预建从 0 → 46 → 87 次；标题线程最慢放置 617 → 175 → 70.5 ms。**这条线可以收尾。**

### 真正的根因：`GetStatistics` 每次放置走两遍全池

`shim.cpp:166` 与 `:173` 每次放置调用两次 `pool->GetStatistics`，而它（`D3D12MemAlloc.cpp:9831`）
会遍历该池**所有块**及每块的分配树（`BlockVector::AddStatistics`，`:8845`），并取**池读锁**。

四段计时实测（a2f，同一帧）：

```
ms=291.16  wall=291.16  gate=0.0023  gap=291.10  size=24576  how=196612（未建堆）
ms=362.78  wall=362.78  gate=0.0002  gap=362.74  size=24576  how=196612（未建堆）
ms= 45.73  wall= 45.73  gate=0.0001  gap=  0.016  size=1441792 how=65545
```

`gate≈0`（不是预算查询）、`wall≈ms`（不是 Rust 侧）、**`gap≈ms`**（在 shim 内但不在三段里）。
且 `how` 无 bit 8——**这两次根本没建堆**，纯 24 KB 小纹理花 291/362 ms。

这同时解释了锁竞争：`AddStatistics` 取读锁、建块要写锁，块越多读锁越久，预建越难插入。

建议修法：每池最多每 50 ms 统计一次并缓存（预建是帧级反应，足够），或只在重试路径上统计。

## 第五轮：统计缓存（`06BA505A`）—— 根因确认并修复

```
the pool's statistics: 0.0031 / 0 / 0 ms      ← 之前 291 / 362 ms
gap_ms: 0.001 ms（全部 13 条）                ← 之前 gap ≈ ms
```

**291 ms 的全池遍历消失了**，这一项可以定案。单臂测量：median 35.1 ms、worst 45.6 ms、1,415 draws、errors 0。

### 但 bit 8 的语义把预建请求放大 1000 倍

```
TOTAL prebuilt=43   notServed=9,983   （w3 一个窗口 7,122）
```

原因：`how & 8` 从「这次建了块」改成「本次刷新发现块数增加」，50 ms 缓存让一次刷新覆盖随后
50 ms 内的所有放置，每个都发预建请求。不影响正确性，但 `not served` 这个诊断指标失去意义。

已建议：只有「刚刷新的那一次」才允许置 bit 8。

### 剩下的 256 ms 在 `AllocateMemory` 里

```
ms=256.39  wall=256.39  gate=0.0012  gap=0.001  size=1,441,792  how=65545  grow=false
```

`how=65545` = `8|1`，走了 NEVER_ALLOCATE 失败再重试建堆那条路。其余 12 条在 12–48 ms，形态一致。

### retire 的 1.8 s 已定位类型

```
1,792.4 ms  ID3D12Resource   （该窗口 95,905 次 drop，平均 0.039 ms）
  366.2 ms  ID3D12Resource   （230,037 次）
   77.3 ms  Arc<rt::Holds>   （189,968 次）
```

释放 GPU 资源时单次 1.8 s，量级接近 `CreateHeap` 最坏值（1,569 ms）——**删块与建块同样慢**的可能性最大。

快照缓冲 保留 0 MB 等），1,792 ms 单次 `ID3D12Resource` 析构。

## 第六轮：bit8 信号修复（`2F0970A` / `9D7FFE85`）

```
w1 prebuilt= 0 notServed=1     w4 prebuilt=19 notServed=1
w2 prebuilt= 2 notServed=1     w5 prebuilt= 9 notServed=0
w3 prebuilt= 2 notServed=1     w6 prebuilt= 2 notServed=121（收尾窗口）
TOTAL prebuilt=34  notServed=125（除 w6 外每窗口 ≤1）
```

`not served` 从 9,983 回到 1/窗口。慢放置只剩三条，全部 `gap≈0.001`：

```
ms=112.40  gap=0.002   size=720896   how=65545 grow=false
ms= 79.94  gap=0.0015  size=1441792  how=65544 grow=true
ms= 36.57  gap=0.0023  size=720896   how=65545 grow=false
```

测量：median 35.3 ms、worst 45.3 ms、1,414 draws、errors 0、retire 18.8 ms。

**今晚净效果：标题线程最慢放置 617 → 112 ms；`GetStatistics` 全池遍历归零。**

## 剩余两件（按价值排序）

1. **retire 的 1.8 s `ID3D12Resource` 析构** —— 单次就是所有 placement 优化总和的十几倍。
   子会话提的「看 heaps 计数」判据行不通：那行整局只打 2 次（`shadow.rs:1715` 的周期报告），采样太稀。
   需要改成：在 retire 线程里直接给 `Piece::release` 计时，或把 heap 计数打进每 5 秒窗口行。
2. **`AllocateMemory` 里剩下的 112 ms** —— `not served≈0` 说明请求送达且建了块，
   但仍有放置走 `grow=false` 重试；可能是 8 MiB 水位对 1.4 MB 纹理仍太晚。

## 第七轮：heaptime 探针（`151df13` / `3C7015F4`）——建堆确认，删堆排除

单臂一局（60 秒采样）：fps 27.5、median 36 ms、worst 49.2 ms、1,404 draws、errors 0。
15 个 5 秒窗口：

```
released  at most 最大 0.001 ms        （relAll 全部≈0）
made      at most 最大 62.26 ms        （两个重窗口 madeAll 195.1 / 158.0 ms，0.45 / 0.20 块每帧；
                                         其余窗口 at most ≤8.8 ms）
```

- **retire 的 1.8 s 不是 `DestroyHeap`**：`~MemoryBlock` 计时全窗口为 0。这条判据被否掉，
  那 1.8 s 的 `ID3D12Resource` 析构要么是预算/显存查询，要么是驱动侧延迟销毁，需要换探针
  （在 retire 线程里给单次 drop 的各子步骤分别计时）。
- **残留放置尖峰确认是 `CreateHeap`**：本局最慢放置 `host textures placed 62.315 ms`，
  与 madeMax **62.2604 ms** 对得上。预建在突发窗口仍漏掉第一次建堆。
- 下一步：预建改常驻每池一块空闲（48 MiB）或水位抬到一整块 16 MiB。

## 第八轮：预建水位两版（`036932A4` 12 MiB、`6BCEC590` 8 MiB）

`036932A4`（水位 12 MiB）：机制反了。seed = 池空闲 + 1 字节，新块空闲 = `BLOCK − free`，
水位抬到 12 MiB 后补出的块只剩 4–12 MiB，低于水位、触发条件持续成立 → 某窗口 prebuilt=39、
另一窗口 notServed=160，标题线程建堆 131 次（对照 133），最慢放置 471.1 ms。

`6BCEC590`（改回 8 MiB）两对 A/B：

| | ON | OFF |
|---|---|---|
| 第1对 fps / median / worst | 25.9 / 37.1 / 53.6 | 27.5 / 35.6 / 50.1 |
| 第1对 最慢放置 / 建堆总数 | 54.3 ms / 136 | 118.1 ms / 135 |
| 第2对 fps / median / worst | 27.7 / 36.2 / 45.7 | 26.8 / 37.2 / 47.4 |
| 第2对 最慢放置 / 建堆总数 | 609.5 ms / 131 | 486.7 ms / 130 |
| used 峰值 / budget 最低 | 8094–8125 / 7440–7466 | 8058–8177 / 7465–7493 |

**结论：预建与标题线程建堆次数无关（四臂全部 130–136 次），默认应保持关闭。**
逐窗口显示是持续增长而非抖动：一个 5 秒窗口建 41–42 个 16 MiB 块（≈670 MB），`released`≈0；
486.7 / 609.5 ms 的两次都落在 used≈8.0–8.1 GB、budget≈7.44 GB（超预算约 600 MB）时，
是「预算耗尽时的 CreateHeap」，不是「池里没有空闲」。

下一步该动的：块大小（BLOCK 32/64 MiB，块数降 2–4 倍）或块空闲后保留，而不是水位。

## 第九轮：统计缓存合入发布分支

用户确认「合入并测」后，从探针分支 cherry-pick 13 个提交（`a4c4da4..2f0970a`：预建栈默认关、诊断、
统计缓存 `c1d6b0a`、bit8 修正 `2f0970a`）到 `agent/statcache-20261210`，再快进合入发布分支
`agent/cardslab-1mib-20261209` → `4ab1295`。`larp-gpu` **440 passed**。
release 构建 SHA `FE56DC18DB57643CB6CE6FE5C35840EBD279FBFC8C5F804E7323F4D9A1BE7F79`（19,287,552 字节），
已部署到 `Larp\bin\larp.exe`。

同一流程各 60 秒（生产启动，预建关）：

| | 新构建（含统计缓存） | 旧发布 `9B768D72` |
|---|---|---|
| 第1局 fps / median / worst | 26.0 / 35.9 / 49.8 | 27.2 / 36.8 / 48.4 |
| 第1局 最慢放置 | 52.3 ms | 73.2 ms |
| 第2局 fps / median / worst | 28.1 / 35.8 / 47.7 | — |
| 第2局 最慢放置 | 569.9 ms | — |

**统计缓存确认生效**：慢放置行里 `0.0021 the pool's statistics`（改前同字段 291–362 ms）。

同局还复现了两个已知大项（都在采样窗口之外，故 worst 帧仍只有 47.7 ms）：

```
placed textures: ms=569.8783 gate=0.0002 gap=0.0017 size=196608 how=65544 grow=true frame=1435 in_frame_ms=570.028
slowest: retire 1292.642 ms
```

569.9 ms 是 `how` 带 bit 8 的建堆（超预算时的 CreateHeap），已把数据转给 retire 会话。

## 第十轮：retire 1.29 s 归因（探针 `6BCEC590`）

用户与 retire 会话要求复跑探针。结论：**是单个 `ID3D12Resource` 的释放，且时间不在分配器里。**

```
发布构建  456 objects，batch 1292.642 ms，single 1292.571 ms（ID3D12Resource）
探针局    210,862 objects（0.004 ms each），batch 603.242，single 603.007
同一窗口  heaps made max 0；released max 0.0007 ms；a free max 5.96 ms（预算查询 5.95）
```

即 603 ms 里 D3D12MA 最多贡献 24 ms（相邻窗口 free max 23.75），其余在
`ID3D12Resource::Release` 自身/驱动侧。相邻窗口还出现 `arena pages decommitted` 单次 532.903 ms，
与 599.655 ms 释放同窗，像同一轮内存压力。

帧侧 569.878 ms 那次：`size=196608 (192 KB) how=65544 grow=true frame=1435`，带 heap-made 位、
无重试位；同窗口 154 帧共 5 个堆。探针局另见 `219.2625 ms size=1441792 how=65545 grow=false`。
仍是预算吃紧时的 `CreateHeap`。

## 第十一轮：削峰 A/B 与稳态 0.1% low

**削峰（`agent/makeroom-20261210` @ `9389c7c`）A/B：无收益，已回退。**
两对交替测量（同场景、生产启动）：

| | A（发布版 FE56DC18） | B（makeroom 340C06CC） |
|---|---|---|
| 标题线程建堆次数 | 135 / 129 | 133 / 134 |
| 最慢放置 | 111 / 378 ms | 133 / 60 ms |
| used 峰值 | 8040 / 8026 | 7935 / 8069 |
| 超预算窗口 | 5 / 5 | 6 / 5 |
| kept dropped 合计 | 6359 / 6033 MB | 5769 / 5918 MB |

建堆次数没有下降（132 vs 133.5）——机制前提不成立：丢掉的 keep 纹理要等在飞的提交结束才真正释放，
腾出的空间服务不了当前这次放置。分支保留，运行目录已回退到 `FE56DC18`。

**测量脚本改进**：`run-measure.ps1` 增加 `-Warmup <秒>`；`sample.ps1` 增加 `-Since <UTC>`，
只统计采样起点之后的行，并输出 `p95 / p99 / p99max / longest / stall windows`。

**稳态基线（`steady-1`，world 起来后等 45 s 再采 60 s）**：

```
fps 29.3   median 33.3 ms   p95 36.7   p99 39.7 (max 71.5)   longest 150.3 ms   stall windows 2/12
draws 2362   errors 0   slowest: host textures placed 10.764 ms, retire 6.292 ms
```

**结论：之前看到的 900–1100 ms「0.1% low」全部来自开局加载段**（显存从 ~2 GB 爬到 8 GB，
逐窗最长帧 427 / 998 / 386 / 709 / 495 ms）。去掉预热后稳态 p99 约 40 ms、最长 150 ms。

稳态 150 ms 那一窗的站点计时：放置最长 10.8 ms（9 次建堆，全部 `how=65545`），
`kept textures dropped` 42 次/帧共 **1102 MB/5 s**，帧均 43.6 ms、2,314 draws——是 GPU 重负载 +
流式 churn，不是某个层内单点。

## 第十二轮：Atlas 全量归因与 compute 翻译效率

**全量归因（探针构建 `BE06C205`，分支 `agent/atlas-full-20261210`，程序列表全量 731 项）**

重场景 span **40.62 ms**：标题 compute **13.84**（34%）、标题 draws 10.27（25%）、层 9.30（23%：
RT builds 3.83 / DLSS 2.82 / position copies 1.26 / 其余 1.1）、队列空档 5.45（13%）、残差 1.58（3.9%）。
`marks not taken = 0`；残差只是 pass 列表 400 上限外的长尾。没有单程序 >3 ms（top draw 2.05，top compute 0.46）。

**compute 翻译效率（`census2.txt`：19,063 个程序、2,677 个 Cs，全覆盖）**

| 项 | 指令 | 占比 |
|---|---|---|
| 向量 ALU | 9.98M | 70.3% |
| 其中地址算术 | 1.13M | 8.0% |
| 标量 load | 988k | 7.0% |
| wave/跨 lane | 27k | 0.19% |
| 重复地址 load | 1.2k | 0.008% |

DXIL 侧抽样 60 个 compute：展开比均值 **2.9×**、中位 **3.5×**（最大程序 1.9×）；
翻译新增的机制性指令（描述符解析 1.6% + 钳制 ≤4.7% + wave/共享 0.3%）**合计 ≤6.7%**，
其中钳制含标题自身的 min/max，现实可回收 **<5%**。

**结论**：按「可优化部分 <5% 即停止」的判据，**compute 翻译路线关闭**——13.84 ms 里可动的部分
无法支撑任何帧率档位。逐 shader、翻译器、wave64 模拟三条线至此全部用数据关闭。

**剩余可动项只有**：队列 copy-queue 等待 ~1.5 ms（`546E6622` 构建已针对）、
RT builds 的跑间波动（1.3–3.8 ms，需更长采样）、显存预算余量（系统侧）。

## 环境备注

- F 盘空闲约 62 GB
- 游戏目录已切换到 `F:\Downloads\GTA6.Xbox.v1.0.2.1-CYBERLEEK`（`larp\game` 已删，其中的 data/pack 是 junction）
- `bin\launch-a2.ps1` 是带 `LARP_TEXHEAP_PREBUILD=1` 的启动脚本（开关在 `LARP_*` 清空之后设置）
- `run-measure-a2.ps1` 是调用它的测量脚本
