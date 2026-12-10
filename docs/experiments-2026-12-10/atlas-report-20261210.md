# Atlas 重场景 GPU 排序 — atlas-1（2026-12-10）

采集：`FE56DC18`（发布版，无探针），`LARP_CARD_TIMES=1`，world 预热 45 s 后采样 90 s。
日志：`_analysis\atlas-logs\atlas-1.log`（37 条 card-time 行；draws 峰值 5,734；27.3 fps，median 33.8 ms）。
解析：`atlas_pass_rank.ps1 -MinGpuMs 25`（17 个渲染重窗口，均值 GPU span **42.41 ms**）。

> 读数开销：card times 自身约 **+1.5 ms/帧**（含 `the lists' read-backs of their timestamps` 0.88 ms 等），
> 下列为**测量值**；生产值约低 1.5 ms。占比按 **40 ms** 名义帧给出，括号内为占实测 span 42.41 ms。
> `draws:`/compute/程序列表只列最重项，**其和是下界**；未列出的标题工作是剩余部分。

## 1. Top 10 pass / 程序（ms/帧，占 40 ms）

### Pass
| # | 项 | ms | %40 | 归属 | 备注 |
|---|---|---|---|---|---|
| 1 | `layer: DLSS upscaling` | 2.850 | 7.1% | 层 | 4K 输出端必要 compute |
| 2 | `layer: position copies for the builds` | 2.448 | 6.1% | 层 | memo 已判死（不可安全校验） |
| 3 | `between lists: a submission not yet sent` | 1.900 | 4.8% | 队列/CPU | 提交节拍，非 GPU 工作 |
| 4 | `draws: vertex 7affbd5b… + pixel 6318f669…` | 1.843 | 4.6% | 标题 | 单 draw，几乎全是 pixel 6318 |
| 5 | `between lists: … behind a wait for the copy queue` | 1.547 | 3.9% | 队列 | **目标 2 的靶子**（546E6622 已改图形队列） |
| 6 | `layer: ray-tracing structure builds` | 1.331 | 3.3% | 层 | D3D12 语义必要，跳不得 |
| 7 | `between lists: a list … after layer: mip handles' copies` | 0.939 | 2.3% | 队列 | mip 拷贝后的队列空档 |
| 8 | `between lists: lists of one submission` | 0.921 | 2.3% | 队列 | 同一次提交内 list 间隙 |
| 9 | `between lists: the lists' read-backs of their timestamps` | 0.882 | 2.2% | 诊断 | **LARP_CARD_TIMES 自身开销**，生产没有 |
| 10 | `compute f8425d3c03df62a0` | 0.697 | 1.7% | 标题 compute | 下界 |

### Shader 程序（下界：报告只列最重 30 个）
| # | 程序 | ms | %40 | 说明 |
|---|---|---|---|---|
| 1 | `pixel 6318f669e4f17d65` | 1.843 | 4.6% | 唯一 >0.5 ms 的程序 |
| 2 | `pixel d9fcb8a4425fc59b` | 0.346 | 0.9% | |
| 3 | `pixel 398971d1222d8f95` | 0.295 | 0.7% | |
| 4 | `pixel 64ea0f3428db6a24` | 0.285 | 0.7% | |
| 5 | `pixel 6695d7f5e3f6d351` | 0.276 | 0.7% | |
| 6 | `pixel 43fc2af1f70920f1` | 0.244 | 0.6% | |
| 7 | `pixel 59b1ba494f18c894` | 0.229 | 0.6% | |
| 8 | `pixel 3084ebdc38f9b9ec` | 0.222 | 0.6% | |
| 9 | `pixel 2af15279e972b948` | 0.221 | 0.6% | |
| 10 | `pixel 11f05e25425baf60` | 0.209 | 0.5% | |
| — | **列出的程序合计** | **8.38** | **21.0%** | 其余 600+ 程序更小 |

## 2. 按类别（占实测 span 42.41 ms）
| 类别 | ms | 占比 |
|---|---|---|
| LAYER（层） | 7.72 | 18.2% |
| QUEUE（队列空档/节拍） | 7.40 | 17.5% |
| DRAW（标题 draw，下界） | 6.09 | 14.4% |
| COMPUTE（标题 compute，下界） | 5.32 | 12.6% |
| OTHER | 0.11 | 0.3% |
| 未列出的标题工作（列表截断+其余） | ~15.8 | ~37% |

标题侧总计 ≈ span − 层 − 队列 ≈ **27.3 ms**（与既有 29–31 ms 口径一致）。

## 3. 层侧可砍项（DLSS 之外）与上限
| 层项 | ms | 可砍性 | 上限 |
|---|---|---|---|
| position copies | 2.448 | 不可安全 memo（write-watch 无法判定源世代） | 0 |
| RT structure builds | 1.331 | 标题语义/逐条转发，跳不得 | 0 |
| mip handles' copies | 0.572 | 需证明可少生成/少拷贝；未证实 | ≤0.57（未验证） |
| uploads into texture objects | 0.278 | 流式上传，必要 | ~0 |
| depth textures & twins | 0.214 | 属 vram/twin 方案，不在本任务 | ≤0.21 |
| copies back behind lists | 0.024 | — | ~0 |
| **层内合计** | **7.72** | | **实际可砍 ≈ 0；名义上界 ≈ 1.06（2.7%）** |

**真正可动的不是层 pass，而是队列空档：**
- `behind a wait for the copy queue` **1.547 ms** → 目标 2 已实现（拷贝改图形队列），预期抹掉 ~1.2–1.5 ms。
- `a submission not yet sent` **1.900 ms** 属 CPU 提交节拍，非 GPU 工作，归 0.1% low/提交侧任务。
- `timestamp read-backs 0.882` 是**诊断自带**，生产无。

## 4. 值得进 IR 优化的程序？
- 只有 **pixel 6318f669e4f17d65 = 1.84 ms** 够大（4.6%）。其余全部 ≤0.35 ms，呈长尾。
- 若该程序能砍 20% DXIL/指令，收益 ≈ **0.37 ms/帧（~0.9%）**，且需先确认它是 ALU 受限还是
  带宽/覆盖受限（历史：该程序曾只有 934 条控制台指令却 29 次取样 → 偏带宽/覆盖，非 ALU）。
- 结论：**可作为唯一单程序 IR 候选，但上限 <1%**；长尾决定逐 shader 优化整体收益小。
- 标题 compute 有 3 个 0.4–0.7 ms 项（f8425d3c / 6d7fe774 / 55679a05），同为下界，可作为第二批候选。

## 5. 判读与建议
1. 层侧 7.72 ms 中真正可砍 ≈ 0；DLSS 与 position copies/RT 都是必要。
2. **最大的单项可动是队列的 copy-queue 等待 1.547 ms**（目标 2 构建 546E6622 直接针对它）。
3. 标题侧 27.3 ms 是主体；但 shader 长尾（top1 4.6%、top30 21%）说明单点优化收益小，
   真正的杠杆在分辨率/覆盖/算法（画质取舍，需用户决定），不在逐 shader 微调。
4. 建议再跑 **驾驶/战斗/室内** 各一局（同条件），确认 top 程序是否稳定；若某场景出现 >3 ms 的
   单程序，再进 IR/汇编级分析。加长到 3 分钟可降窗口噪声。
