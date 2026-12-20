# IronSandbox（钢铁沙盒）

基于 64 位开源引擎 [VERA20K](https://github.com/YuriPlanet/vera20k) 的 Windows 非官方离线单机分支（GPLv3，修改与发布日期：`2026-12-19`）。  
在保留上游引擎主体能力的基础上，主要提供单机沙盒控制台（丰富玩法体验与提升测试效率），以及面向大规模混战的实验性性能优化。

> [!IMPORTANT]
> **非官方单机分支声明 / Unofficial Single-Player Fork Notice**  
> IronSandbox 并非原版 `gamemd.exe` / `Syringe`，与 **VERA20K 官方团队**、**Electronic Arts Inc. (EA)** 及**任何第三方模组制作组**均无隶属或背书关系。本分支仅作离线单机运行（已断开上游联机与更新服务器），**零内置商业游戏或第三方模组素材**，运行时仅只读加载您本机合法持有的游戏目录。如使用本程序游玩遇到任何问题，请勿向 VERA20K 上游或任何模组制作组反馈，请直接在本仓库 [Issues](https://github.com/Yanami-manba/iron-sandbox/issues) 提交。

---

## 大规模会战实机性能实测（Performance Benchmarks）

> **归属、测试环境与规则负载画像（脱敏实测）**  
> - **底层归属**：64 位多核 Rust 引擎底座、Vulkan 渲染框架、寻路、音频以及 Ares / Phobos / KratosPP 规则支持均归功于 [VERA20K](https://github.com/YuriPlanet/vera20k) 上游团队；下表仅反映**本分支前后版本的同机实测数据**，非跨项目对比。  
> - **实测硬件**：**Intel Core i9-13900HX（24 核 / 32 线程）· NVIDIA GeForce RTX 4070 Laptop GPU** · Windows 11 64 位 · Vulkan · `MassBattleFastRender=yes`。  
> - **规则负载画像**（取自真实引擎日志）：Ares 扩展规则集，共 **`1,722` 对象定义**（151 步兵 / 364 载具 / 51 航空器 / 1,156 建筑）、**`1,073` 武器**、**`734` 弹头**、**`354` 抛射体**、**`135` 超级武器**。

| 测试阶段（本分支同机实测） | 同场单位数 | 实时帧率 (FPS) | 仿真速度 (Sim TPS) | Render Passes（中位 / 峰值） | GPU 耗时（占帧时间） | 帧录制 `P50 / P95 / Max` | 主要 CPU 热点 |
|---|---:|---:|---:|---:|---:|---:|---|
| **优化前（初段 → 峰值混战）** | ~3,500 → ~6,900+ | 8 – 10.5 FPS | < 9 TPS | 254 / 2,642（最多 21 提交） | — | 25.5 / 109.4 / 526.5 ms | Render Pass 拆批阻塞主线程并反压仿真 |
| **阶段一（仅开启快速渲染合批）** | 3,713 | 29 FPS | 12 TPS | < 30（1 提交） | 2.1 ms (6%) | — | 本分支扩展 AI 导致 `Late AI 64%` 单核瓶颈 |
| **v1.1.0（快速渲染 + AI 索引与节流）** | **5,373** | **58 FPS** (17 ms) | **29 TPS** | 常态 14 – 20（1 提交） | **3.1 ms (18%)** | 13.1 – 18.0 ms | `Draw world 29%` · `Unit AI 23%` · `Late AI 15%` |
| **v1.1.0（1.5 万单位高负载实测）** | **15,024** | **35 FPS** (29 ms) | **17 TPS** | 35 / 124（1 提交） | **4.8 ms (17%)** | 22.0 / 53.2 / 53.2 ms | `Draw objects 33%` · `Unit AI 25%` · `Draw world 24%` · `Late AI 15%` |

### 其中不依赖裁减的无损数据与合批优化（`v1.1.0` 已落地）

- **8×8 空间网格索敌索引**（`src/sim/combat/greatest_threat_spatial.rs`）：同帧建均匀网格并按射程扩环查邻格，减少密集混战中的全表距离扫描。
- **帧内共享单位 / 建筑索引**（`src/sim/cheats_general_ai_index.rs`）：单帧扫描一次建按阵营/类别索引表，供多个 AI 子系统 `O(1)` 复用，消除重复全表遍历。
- **空阵营 `O(1)` 败北检测短路**（`src/sim/world/house_defeat.rs`）：跳过无单位阵营的全图 Foot 表遍历。
- **插值帧地形 GPU 缓冲复用**（`src/app/presentation/render/build_instances.rs`）：仅插值渲染帧（镜头、光照与仿真未变时）直接复用上一帧地表实例与缓冲，画面逐像素一致。
- **不透明主体与血条 `PIPS` 的 GPU Instancing 分桶合批**（`src/app/presentation/render/merge_passes.rs`、`object_extras.rs`）：将大量不透明建筑、载具、步兵与血条按图集/管线合并为少量 Instanced Draw Call。

> [!WARNING]
> **诚实说明：激进取舍的代价与已知副作用（请务必知悉）**
>
> 除上述无损优化外，为了在数千至上万单位下压低极端场面的单帧开销，当前 `v1.1.0` 还包含多处**较粗暴的裁剪、合批简化与限流取舍**，**会直接引起部分特效异常、视觉缩水，并可能引入新的 Bug**：
>
> 1. **渲染快速路径导致部分特效异常（`MassBattleFastRender=yes`）**：默认开启的快速渲染跳过了上游逐图元 8×8 严格重叠回放顺序，并将部分半透明动画、光效（`CombatLight`）、激光/电弧线条（`SurfaceLines`）及复合特效强行归并或延后绘制，**会导致部分爆炸、光晕、线条或透明特效混合异常、遮挡错位或破损**。如您优先追求原版准确画质与特效，请在 `VERA.INI` 中将 `MassBattleFastRender=yes` 改为 `no`（退回上游精确渲染，大混战帧率将相应下降）。
> 2. **高负载下粗暴截断装饰粒子**：当场上实体数 `>= 256` 时，对部分无伤害装饰性烟雾与火花施加了硬上限截断（`32` 系统 / `192` 粒子），大混战中会导致大量烟雾、火花等视觉特效消失。
> 3. **多处调度错峰、退避与扩展逻辑耦合风险**：在 AI 调度、静止黑幕重绘及堵死寻路处加入了错峰/冷却/节流逻辑；同时 `Late AI` 占比从 `64%` 降至 `15%` 主要是通过共享索引修复了本分支早期自研扩展 AI 的重复扫描开销。上述取舍加上沙盒与扩展模块耦合偏高，在偏门地图触发器、特殊武器效果或极端战局下**仍可能触发逻辑异常、表现失真或崩溃 Bug**。
> 4. **探索初衷与后续方向**：这些激进尝试主要是为了**探索引擎在大规模混战下的性能极限，并尽可能扩大对低性能设备的支持**。后续版本将逐步清理会破坏特效的粗暴捷径、在未来约一个月内完成大文件模块拆解，并持续探索**逻辑路线不同、但最终视觉与玩法效果平替的低开销方案**。欢迎通过 [Issues](https://github.com/Yanami-manba/iron-sandbox/issues) 附带日志、存档或截图反馈具体异常特效与 Bug。

\* 后期本项目将继续花费数月持续修复副作用、优化性能并测试更多极端情况。欢迎基于您本机合法持有的游戏 / 扩展目录（只读加载），参考随附模板 [`packaging/profiles/yr_example.toml`](packaging/profiles/yr_example.toml) 自备纯标签、零游戏版权资产的明文 `profiles/*.toml` 战术权重配置，将自带 AI 作为靶场进行重度压力测试并反馈问题与瓶颈数据。

---

## 功能简述

*(64 位引擎本体、Vulkan 渲染、原版滚轮缩放与 120 阵营基础均来自上游 VERA20K；本分支仅补充以下单机功能：)*

- **中文单机沙盒控制台（`Ctrl + Alt + C`）**：含综合修改、科技军械、词条突变、辅助 AI、刷兵与超武 5 个分页，用于丰富单机玩法体验与提升测试效率；所有影响原版平衡的选项开局默认关闭。
- **单机规模调整**：将离线遭遇战上限由上游 120 阵营放宽至 240 阵营，并将上游滚轮缩放下限由 `0.5x` 放宽至 `0.2x`。
- **只读目录加载**：只读加载本机已有的原版《红色警戒 2：尤里的复仇》或遵循 Ares / Phobos 规范的本地三/四阵营目录，不改动原目录文件。

---

## 使用方式

1. 从 [Releases](https://github.com/Yanami-manba/iron-sandbox/releases/tag/v1.1.0) 下载 `IronSandbox-v1.1.0.zip`，解压到**独立新文件夹**（切勿解压到原游戏目录内）。
2. 双击 `双击启动_钢铁沙盒.bat`，首次启动选择本机包含 `gamemd.exe` 或 `ra2.mix + ra2md.mix` 的游戏根目录即可只读启动。
3. 局内按 `Ctrl + Alt + C` 打开/关闭单机沙盒控制台；如遇到特效异常想退回上游精确渲染，可在 `VERA.INI` 中将 `MassBattleFastRender=yes` 改为 `no`。

> 核显/轻薄本画质调整请运行 `切换画质与核显兼容模式.bat`；更换游戏目录请运行 `重新选择游戏目录.bat`。

### 常用快捷键

| 快捷键 | 功能说明 |
|---|---|
| `Ctrl + Alt + C` | 打开 / 关闭单机沙盒控制台 |
| `Ctrl + Alt + F` | 开关实时性能监控栏（FPS / Sim TPS / CPU 热点 / GPU 耗时） |
| `Ctrl + Alt + G` | 开关渲染帧统计 |
| `F6` / `F7` | 快捷召唤友方 / 敌方自定义 AI 队友 |
| `鼠标滚轮` | 战场缩放（基于上游缩放机制，下限由 `0.5x` 放宽至 `0.2x`） |

---

## 离线定位与版本状态

- **当前定位（`v1.1.0`）**：**基本可玩测试版（Playable Beta）**，仅支持 Windows 10 / 11 64 位。
- **离线隔离**：使用独立名称 `IronSandbox` 与自定义图标，已断开上游联机大厅与自动更新（拦截 `*.vera20k.org` / `*.vera20k.com`）；需要联机或跨平台请使用官方 [VERA20K](https://github.com/YuriPlanet/vera20k)。
- **存档与目录边界**：因扩展 240 阵营槽位与超武蓄能状态，本分支 `.sav` 存档与上游不互通。所有配置（`VERA.INI`、`game_path.txt`、`commander_armory.json`）、日志（`logs/`）与存档（`saves/`）仅写入 IronSandbox 自身目录，不修改游戏原目录，也不写入 `%LOCALAPPDATA%\VERA20k`。

---

## 从源码构建

工具链版本见 [`rust-toolchain.toml`](rust-toolchain.toml)：

```powershell
# 运行单元测试
python -m tools.cargo_run -- test --lib

# 基于 v1.1.0 标签构建发行压缩包并执行打包校验
git checkout v1.1.0
python -I -X utf8 packaging/build_release.py
```

---

## 资产声明、开源协议与上游致谢

- **零商业资产声明**：发行包 `IronSandbox-v1.1.0.zip` 不包含任何商业游戏或第三方模组素材（无 `.mix`、贴图、模型、音频、地图或第三方规则文件），仅随附原版示例战术表 `profiles/yr_example.toml`。源码树中的 `data/`、`tests/` 与 `.github/release/windows/test-game/` 仅原样保留上游仓库自带的冰面地形、测试地图配置、极简合成文件桩与单元测试夹具（权属边界见 [`LEGAL.md`](LEGAL.md)），均不编译进可执行文件、亦不随发行包分发。
- **免费开源提示**：本项目由维护者基于 GPLv3 免费开源发布，不建议任何付费搬运或捆绑售卖行为（本声明不限制 GPLv3 授予的任何权利）。
- **开源协议与致谢**：本项目遵循 **GNU General Public License v3.0**（见 [`LICENSE-GPL`](LICENSE-GPL)），保留截至上游提交 `901533b3579267549b8f5187f4993a2d651a27eb` 的全部 15,138 笔提交历史，上游法律与商标声明完整保留于 [`LEGAL.md`](LEGAL.md)：
  - **VERA20K**: Copyright © 2026 Halvor Nikolai Rusten and VERA20K contributors (GPLv3) — https://github.com/YuriPlanet/vera20k
  - **Ares**: This product includes software developed by the Ares Contributors. — [`LICENSES/Ares.txt`](LICENSES/Ares.txt)
  - **Phobos**: This product includes software developed by the Phobos Developers (GPLv3) — [`docs/en/phobos.md`](docs/en/phobos.md)
  - **Kratos PP**: This product includes software developed by the Kratos Authors (双杀步枪 / ChrisLv_CN, LGPLv3) — [`LICENSES/KratosPP.txt`](LICENSES/KratosPP.txt)

<details>
<summary>English Legal & Bug-Isolation Notice</summary>

IronSandbox is an unofficial single-player fork of [VERA20K](https://github.com/YuriPlanet/vera20k) (not original `gamemd.exe` / `Syringe`) and is not affiliated with, authorized by, or endorsed by VERA20K official, Electronic Arts Inc. (EA), or any third-party mod team. Please do not report bugs encountered via IronSandbox to VERA20K upstream or any mod team—report them at [Issues](https://github.com/Yanami-manba/iron-sandbox/issues).

</details>
