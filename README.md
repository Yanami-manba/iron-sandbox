# IronSandbox（钢铁沙盒）

> [!WARNING]
> **非官方声明与反馈说明 / Unofficial Fork Notice**
>
> - **中文**：IronSandbox 是基于 VERA20K 的非官方纯单机分支，并非原版 `gamemd.exe` / `Syringe`，与 **VERA20K 官方团队**、**Electronic Arts Inc. (EA)** 及 **Speeder & Mentalmeisters（《心灵终结 Mental Omega》，`https://mentalomega.com`）** 等模组制作组均无隶属或背书关系。如使用本程序打开《心灵终结》，启动器会弹出中英文双语《用户须知》提示；游玩中遇到的任何崩溃、触发器或 AI 问题请勿提交给《心灵终结》制作组或 VERA20K 上游，请直接在本仓库 [Issues](https://github.com/Yanami-manba/iron-sandbox/issues) 反馈。
> - **English**: IronSandbox is an unofficial single-player fork of VERA20K (not `gamemd.exe` / `Syringe`) and is not affiliated with or endorsed by VERA20K official, Electronic Arts Inc. (EA), Speeder & Mentalmeisters (*Mental Omega*, `https://mentalomega.com`), or any mod team. Opening *Mental Omega* shows a friendly bilingual User Notice; please do not report bugs encountered via IronSandbox to Speeder & Mentalmeisters or VERA20K upstream—report them at [Issues](https://github.com/Yanami-manba/iron-sandbox/issues).

---

## 大规模会战实机性能实测（Performance Benchmarks）

> **说明与归属**：底层 64 位多核引擎（能承载上万单位的根本前提）归功于 [VERA20K](https://github.com/YuriPlanet/vera20k) 上游团队；本分支在大规模多阵营高复杂度 AI 同屏混战场景下，针对 **Render Pass 拆批过多**、**`Late AI` 大规模军团 `O(N²)` / 全表扫描** 与 **密集窄口索敌 / 寻路退化** 做了专项优化。以下为同一台 Windows 桌面主机（Vulkan 渲染后端、全屏高分辨率、通过引擎内置 `Ctrl + Alt + F` / `Ctrl + Alt + G` 性能面板与运行日志于不同战斗阶段采样，仅供参考）的实机表现：

| 测试阶段 | 同场单位数 | 实时帧率 (FPS) | 仿真速度 (Sim TPS) | Render Passes / 提交次数 | GPU 耗时（占帧时间） | 单帧录制耗时 | 主要 CPU 热点 |
|---|---:|---:|---:|---:|---:|---:|---|
| **优化前（初段混战）** | ~3,500 | 9.2 – 10.5 FPS | 9.0 TPS | 453 – 970 次 / 4 – 8 次提交 | — | — | 主线程单核 85.2% + Render Pass 拆批过多 |
| **优化前（峰值混战）** | ~6,900+ | ~8 – 10 FPS | < 9 TPS | 峰值 2,642 次 / 21 次提交 | — | 97.0 – 109.4 ms | 严重掉帧（Pass 拆批阻塞主线程并反压仿真） |
| **阶段一（仅渲染合批优化后）** | 3,713 | 29 FPS | 12 TPS | < 30 次 / 1 次提交 | 2.1 ms (6%) | — | `Late AI` 64%（单核瓶颈暴露）；`Draw calls` / `Draw shroud` < 1% |
| **v1.1.0（渲染 + Late AI 全优化）** | **5,373** | **58 FPS** (17 ms) | **29 TPS** | 常态 14 – 20 次 / 1 次提交 | **3.1 ms (18%)** | **13.1 – 18.0 ms** | `Draw world` 29% · `Unit AI` 23% · `Late AI` 15%（近满帧满速） |
| **v1.1.0（1.5 万单位高负载实测）** | **15,024** | **35 FPS** (29 ms) | **17 TPS** | 常态 14 – 16 次（峰值 124）/ 1 次提交 | **4.8 ms (17%)** | **22.1 – 34.4 ms** | `Draw objects` 33% · `Unit AI` 25% · `Draw world` 24% · `Late AI` 15% |

- **同档位对比（~3,500 → 5,373 单位）**：单位数增加约 53% 的同时，帧率由 `~10 FPS` 提升至 **`58 FPS`（约 5.5×）**，仿真速度由 `9 TPS` 提升至 **`29 TPS`（约 3.2×）**。
- **超大规模对比（~6,900+ → 15,024 单位）**：单位数翻倍至 **1.5 万+** 后，Render Pass 峰值由 `2,642` 次降至 `124` 次（常态 `14–16` 次 / 单次提交，峰值降至约 **1/21**，减少约 **95%**），`Late AI` 稳定维持在 **`15%`**，GPU 耗时 **`4.8 ms (17%)`**，实测维持在 **`35 FPS / 17 TPS`**。

\* 后期本项目将继续花费数月持续优化性能并测试更多极端情况。欢迎基于您本机合法持有的游戏 / 扩展目录（只读加载），参考随附模板 `profiles/yr_example.toml` 自备纯标签、零游戏版权资产的明文 `profiles/*.toml` 战术权重配置，将自带 AI 作为靶场进行重度压力测试并反馈瓶颈数据。

---

## 项目简介

- **版本**：`v1.1.0`（修改与发布日期：`2026-12-19`，仅支持 Windows 10 / 11 64 位）
- **上游致谢**：本项目基于 **[YuriPlanet/vera20k](https://github.com/YuriPlanet/vera20k)**（GPLv3，保留截至 `901533b3579267549b8f5187f4993a2d651a27eb` 的全部 15,138 笔提交历史）开发。底层 64 位多核 Rust 引擎、GPU 渲染、寻路、音频以及 Ares / Phobos / KratosPP 规则支持均归功于 Halvor Nikolai Rusten 及 VERA20K 贡献者；本分支仅在其基础上扩展了离线单机沙盒面板、自定义 AI 战术与大规模战役稳定性优化。
- **离线单机定位**：
  - 使用独立名称 `IronSandbox` 与自定义图标，已断开上游联机大厅与自动更新服务器（拦截 `*.vera20k.org` / `*.vera20k.com`），需要联机对战请使用官方 [VERA20K](https://github.com/YuriPlanet/vera20k)。
  - 因扩展了 240 阵营槽位与超武蓄能存档，本分支生成的 `.sav` 存档与上游官方版本不互通。
  - 运行时仅**只读**加载玩家本机已有的游戏目录，所有配置（`VERA.INI`、`game_path.txt`、`commander_armory.json`）、日志（`logs/`）与存档（`saves/`）均写入 IronSandbox 自身目录，不修改游戏原目录，也不写入 `%LOCALAPPDATA%\VERA20k`。
- **资产与开源说明**：
  - 发行压缩包 `IronSandbox-v1.1.0.zip` 不包含任何商业游戏或第三方模组素材（无 `.mix`、贴图、模型、音频、地图或第三方规则文件），仅随附一份原版示例战术表 `profiles/yr_example.toml`。
  - 源码树中的 `data/`、`tests/` 与 `.github/release/windows/test-game/` 仅原样保留上游仓库自带的冰面地形、测试地图配置、极简合成文件桩与单元测试夹具（不含任何商业游戏资产，权属边界见 [`LEGAL.md`](LEGAL.md)），均不编译进可执行文件、亦不随发行包分发。
  - 本项目由维护者基于 GPLv3 免费开源发布，不建议任何付费搬运或捆绑售卖行为（本声明不限制 GPLv3 授予的任何权利）。

### 开发进度与后续计划

- **当前定位（`v1.1.0`）**：**基本可玩测试版（Playable Beta）**。核心单机玩法、高密度混战渲染与多 AI 性能已通过实机验证，但鉴于扩展覆盖面较广，在偏门地图触发器或极端高负载场景下仍可能存在尚未暴露的边缘问题，欢迎通过 [Issues](https://github.com/Yanami-manba/iron-sandbox/issues) 附带日志与存档反馈。
- **架构重构承诺**：现阶段优先验证了功能完整度与大规模性能，部分新增模块（如沙盒控制台与扩展 AI 调度）单文件体积偏大、耦合偏高。**计划在未来约一个月内逐步完成模块拆解与接口收拢**，提升代码可读性、长期可维护性以及后续跟进上游 VERA20K 的效率。

---

## 主要改动

1. **单机沙盒控制台（`Ctrl + Alt + C`）**
   - 默认允许在单人战役和遭遇战中直接按 `Ctrl + Alt + C` 打开中文控制台。
   - 所有影响原版平衡的修改项（无限金钱/电力、加速建造、无敌、倍率、军械库改装、敌方突变等）开局默认关闭，需手动勾选才生效；控制台顶部“全局热键”（`F6`–`F11` 及 `Ctrl + Alt + M/H/V/I/T/B/R/S/Q/E/1/2/3`）在单人局默认开启以便快捷测试，如偏好纯原版键位可在控制台顶部一键关闭。
   - 包含综合修改、科技军械、词条突变、辅助 AI、刷兵与超武等 5 大分区（支持关键目标保护、超武蓄能与阵型轰炸、单人遭遇战观察者席位）。

2. **AI 行为与大规模战斗优化**
   - 自动识别 `ParentCountry=` 派生的中立平民阵营、排除可占领科技建筑误判主基地、盟友基地集结点避让、海军 25 格战列线散开；默认先建宿主再装 `PowersUpBuilding=` 插件并遵守 `RequiredHouses` / `BuildLimit`。
   - 内置无硬编码规则图谱推导（反向 `Prerequisite` 攀科技、基于弹头有效 DPS 分流主战/辅助载具、按 `(TechLevel, Cost, RechargeTime)` 选择超武）。
   - 支持从 `profiles/*.toml` 读取外置战术权重表，可通过表头 `require_all_types = [...]` 按当前加载规则自动匹配（不匹配时自动跳过）；仓库与发行包仅随附原版示例 [`packaging/profiles/yr_example.toml`](packaging/profiles/yr_example.toml)。
   - 战役 `TAction 42` 爆炸避免误触发 Ares EMP 软锁；支持最多 240 阵营错峰调度、多核弹井独立冷却、滚轮 `0.2x` 远距缩放及超武蓄能存档。

3. **本地目录兼容性**
   - 只读加载玩家本机合法持有的原版《红色警戒 2：尤里的复仇》（含 `ra2.mix` + `ra2md.mix`）及遵循 Ares / Phobos 规范的本地三/四阵营扩展目录。
   - 单人离线遭遇战自动只读叠加目录内存在的 `INI/Map Code/Standard.ini` 与 `INI/Game Options/Stolen Tech.ini`。

---

## 玩家使用方式

1. 将 `IronSandbox-v1.1.0.zip` 解压到独立文件夹（不要解压到游戏原目录内）。
2. 双击 `双击启动_钢铁沙盒.bat`，首次启动选择本机游戏根目录即可只读启动。
3. 局内按 `Ctrl + Alt + C` 打开/关闭单机沙盒控制台。
4. 核显或老设备可运行 `切换画质与核显兼容模式.bat` 调整档位；切换游戏目录请运行 `重新选择游戏目录.bat`。

---

## 从源码构建

工具链版本见 `rust-toolchain.toml`：

```powershell
# 运行单元测试
python -m tools.cargo_run -- test --lib

# 基于 v1.1.0 标签构建发行压缩包并执行打包校验
git checkout v1.1.0
python -I -X utf8 packaging/build_release.py
```

---

## 开源协议与致谢

本项目遵循 **GNU General Public License v3.0**（见 [`LICENSE-GPL`](LICENSE-GPL)），上游法律与商标声明保留于 [`LEGAL.md`](LEGAL.md)：

- **VERA20K**: Copyright © 2026 Halvor Nikolai Rusten and VERA20K contributors (GPLv3) — https://github.com/YuriPlanet/vera20k
- **Ares**: This product includes software developed by the Ares Contributors. — [`LICENSES/Ares.txt`](LICENSES/Ares.txt)
- **Phobos**: This product includes software developed by the Phobos Developers (GPLv3) — [`docs/en/phobos.md`](docs/en/phobos.md)
- **Kratos PP**: This product includes software developed by the Kratos Authors (双杀步枪 / ChrisLv_CN, LGPLv3) — [`LICENSES/KratosPP.txt`](LICENSES/KratosPP.txt)
