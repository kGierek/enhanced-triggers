# Enhanced Triggers — YF04 修改版 / 简体中文

为 GTA VI 故事模式提供 DualSense 自适应扳机反馈的 ViceHook/VISE 插件（`.asi`），支持游戏版本 **1.0.2.1**，仅离线故事模式。

本仓库基于原作者 **kGierek (lagman)** 的 [Enhanced Triggers](https://github.com/kGierek/enhanced-triggers) **0.2.4** 合并修改，保留原版全部功能，并加入 **YF04 修改的增强** 独立菜单页及简体中文支持。

需要 **DualSense** 或 **DualSense Edge** 手柄；其他手柄没有自适应扳机。

## 功能特性

### 原版 0.2.4 功能

- **武器**：手枪、步枪、霰弹枪各有独立的 R2 拉力；重武器在 L2 上更早感受到阻力；自动武器开火时按实测射速或每把武器的预设频率震动 R2；半自动/单发武器每次开火单次弹手；投掷物在末端有小咔哒
- **空仓**：装填时 R2 自动松开（跟随游戏状态）；真正没有弹药时在 R2 末端出现小咔哒
- **载具起步**：汽车像钥匙点火一样两下轻响；摩托车是逐渐变重并在末端咔哒的拉杆
- **驾驶**：刹车越踩越重，末端轻微震动；大油门起步时 R2 震动（快速倒车时 L2 也会）；重卡/巴士刹车更重；由车辆转速、挡位和刹车状态决定触发时机
- **换挡反馈**：油门时换挡会让 R2 松开一下、回弹再震动；刹车时换挡可单独开启（默认关）；摩托车有独立设置，类似快速换挡器断油
- **限速器缺口**：PS5 风格的 R2 行程阻力缺口（30%–90%），推过去有“降挡”轻敲；倒车 L2 和摩托车油门也有
- **打滑与跳跃**：原地烧胎时 R2 震动；跳跃后双扳机自由直到落地，落地有短促震动
- **可选发动机效果**：受损发动机咳嗽、极速时震动（默认关闭）
- **摩托车/自行车**：摩托车油门弹簧，自行车轻踏板；快速摩托车大油门起步震动
- **加油站**：加油时 R2 随油流震动，满油关枪有敲击感；可切换为油枪杠杆阻力
- **船只、飞机、直升机**：各自的油门/刹车与引擎反馈，飞机起飞时 R2 随引擎震动
- **健身房**：重量越重、角色越累扳机越重；QTE 时双扳机震动（按 cross 连打时停止）；手臂疲劳时托举/悬挂会颤抖
- **钓鱼**：收线越紧拉杆越重，鱼咬钩有强震动，鱼上钩时 L2 抖动，剪线两下
- **该自由时自由**：武器轮盘、加油站菜单、车辆启动小游戏等场景保持游戏原样
- **菜单**：支持键盘和手柄，5 种配色，可调大小/位置/背景；长页面提示下方还有选项
- **17 种语言**：英语、西班牙语、葡萄牙语（巴西）、法语、德语、意大利语、波兰语、捷克语、匈牙利语、乌克兰语、俄语、土耳其语、阿拉伯语、简体中文、日语、韩语、印地语

### YF04 修改版新增

全部位于独立菜单页 **YF04 modified enhancements**，不影响作者原有菜单。

- **发动机遥测**：通过 ECS 组件链读取真实 RPM、红线、怠速和挡位，用于断油反弹和换挡反馈
- **R2 断油弹手**：达到红线指定百分比后，检测转速明显下降再回升（断油反弹），震动频率跟随断油周期（30 Hz 采样）
- **L2 刹车弹手**：按减速度 + L2 行程百分比触发，12 Hz 模拟 ABS；汽车和摩托车统一为 10 m/s² 进入、5 m/s² 退出
- **预设切换**：汽车/摩托车各自可选择使用作者原版预设或 YF04 修改版，互不影响
- **独立弹手强度**：汽车/摩托车 R2、L2 各自独立强度（light / normal / strong）
- **无阻力行程**：L2/R2 在阻力介入前保留 0%–100% 无阻力行程（10% 一档），四个选项分别控制汽车/摩托车 L2/R2
- **触发百分比**：RPM 断油触发百分比、L2 刹车触发百分比（汽车/摩托车共用）
- **武器独立射击反馈**：全自动武器使用每把武器自己的预设频率（由实测射速整理）；半自动和单发/手动武器每次开火单次弹手；三连发武器每次三连发 10 Hz 三次弹手
- **动态射速测量**：可选读取实时弹夹，按弹药下降间隔计算当前武器射速并动态调整 R2 震动频率（默认关闭，不影响性能）
- **挡位读取**：换挡反馈改用本模组的发动机遥测读取挡位，避免作者每帧的额外挡位查询（默认开启）
- **K17 MCD**：不再复用 SMG 专用预设，按通用全自动流程测速和弹手；R2 拉力与瞄准保持手枪手感

## 安装

1. 安装 **ViceHook**（https://github.com/0x000NULL/vicehook）或 **VISE**（https://github.com/letilav0/VISE）。同一个 `EnhancedTriggers.asi` 两者通用。
2. ViceHook：把 `EnhancedTriggers.asi` 放到对应层的 `mods` 文件夹，与 `ViceHook.dll` 同目录。VISE：放到游戏 exe 旁边的 `plugins` 文件夹；配置和日志也会保存在那里。
3. 启动器自身的 DualSense 自适应扳机选项可以保持开启或关闭，插件会覆盖它的效果。
4. 进入游戏并载入存档后，按 **F3**，或按住 **R1** 再按 **方向键下** 打开菜单。

| 启动器 | 常见 mods 目录 |
|---|---|
| VODKA | `%LOCALAPPDATA%\VODKA\mods` |
| larp | `%LOCALAPPDATA%\larp\mods`，或 larp 目录下的 `mods` |
| VIctory 及其分支 | `%LOCALAPPDATA%\victory\mods` |
| darner | `%LOCALAPPDATA%\darner\mods` |
| LarpMoreBetter | `%LOCALAPPDATA%\larp-more-better\mods` |
| VISE（任意启动器） | 游戏 exe 旁边的 `plugins`（VODKA：`%LOCALAPPDATA%\VODKA\plugins`） |

在 VIctory 上 F3 可能已被占用：用手柄打开，或修改 `menu_key`。

删除 `EnhancedTriggers.asi`、`.ini` 和 `.log` 即可卸载；不会写入游戏存档。

## YF04 菜单选项

菜单位置：主菜单 → **YF04 modified enhancements**。

| 菜单项 | ini 键 | 可选值 | 默认 |
|---|---|---|---|
| Car kick preset | `car_kick_preset` | modified / original | modified |
| Car R2 kick strength | `car_r2_kick_strength` | off / light / normal / strong | normal |
| Car L2 kick strength | `car_l2_kick_strength` | off / light / normal / strong | normal |
| Motorcycle kick preset | `bike_kick_preset` | modified / original | modified |
| Motorcycle R2 kick strength | `bike_r2_kick_strength` | off / light / normal / strong | normal |
| Motorcycle L2 kick strength | `bike_l2_kick_strength` | off / light / normal / strong | normal |
| Car L2 free travel | `car_l2_free_travel` | 0%–100%（10% 一档） | 0% |
| Car R2 free travel | `car_r2_free_travel` | 0%–100%（10% 一档） | 0% |
| Motorcycle L2 free travel | `bike_l2_free_travel` | 0%–100%（10% 一档） | 0% |
| Motorcycle R2 free travel | `bike_r2_free_travel` | 0%–100%（10% 一档） | 0% |
| RPM kick at | `rpm_kick_at` | 50%–100%（5% 一档） | 95% |
| Brake kick at | `brake_kick_at` | 50%–100%（5% 一档） | 90% |
| Fire rate: dynamic R2 kick | `fire_rate_kick` | off / on | off |
| Per-weapon firing feedback | `weapon_fire_preset` | off / on | on |
| Gear reading: our telemetry | `telemetry_gear` | off / on | on |

更多实现细节与原版差异见：

- [YF04-MODIFICATIONS-zh-CN.md](YF04-MODIFICATIONS-zh-CN.md)（中文说明）
- [YF04-MODIFICATIONS.md](YF04-MODIFICATIONS.md)（英文说明，便于向上游提交）

## 武器射速预设

全自动武器使用以下实测预设（动态测量开启时会被实时值覆盖）：

| 武器 | Hash | 预设 |
|---|---|---:|
| AdB FRA | `0xd20c3144` | 10 Hz |
| AdB M350 | `0xd1882243` | 10 Hz |
| AdB PD-90 | `0x78f78bad` | 12 Hz |
| BZI Vatra | `0x5ea6e528` | 15 Hz |
| Duke 556 | `0x298d4e30` | 10 Hz |
| Goodwin LMG 6 | `0xf2fb85f4` | 10 Hz |
| Klose K17 MCD | `0x58a6daa2` | 15 Hz |
| Kozlov Hind | `0x01b42dd9` | 10 Hz |
| Kozlov KVGA-12 | `0x62315124` | 5 Hz（硬件下限） |
| Kozlov KZ-59 | `0x5dd5e66d` | 10 Hz |
| Schlamm DW-9 | `0x42a2194a` | 15 Hz |
| Vom Feuer VF5 | `0x9b877501` | 10 Hz |
| Vom Feuer VF5C | `0xedda1bf8` | 11 Hz |
| Vom Feuer VF-G1 | `0xb371b958` | 10 Hz |
| Wortham W-10 | `0x241c85a2` | 16 Hz |
| Zhang Wu Type 9 | `0x817f229b` | 14 Hz |

三连发武器：Girardi ES18（`0xb46f4efe`）、Hillinger Heathen（`0x1cdd313e`）、Deever Tech DSG（`0x3b209582`），每次三连发为 10 Hz 三次弹手。

## 构建

需要 Rust 2024 工具链和 MinGW-w64（Windows GNU 目标）：

```powershell
$env:PATH="$env:TEMP\trae-mingw\msys\mingw64\bin;$env:PATH"
cargo build --release
cargo test --release -- --test-threads=1
```

产物为 `target/x86_64-pc-windows-gnu/release/EnhancedTriggers.dll`，改名为 `EnhancedTriggers.asi` 即可使用。

## 日志

插件会在 `.asi` 同目录写入 `EnhancedTriggers.log`，每次启动会重建。包含：

- 启动/环境/hook 状态
- 载具遥测、换挡、加油、健身房等状态变化
- YF04 的断油/刹车弹手调试信息
- 武器/弹药/射速记录（动态测量开启时）
- 作者 0.2.3 新增的每 30 秒性能统计 `time in the mod: ...`

报告问题时请附上 `EnhancedTriggers.log` 和 `EnhancedTriggers.ini`；注意在下次启动游戏前复制日志。

## 兼容性说明

- 仅支持 GTA VI 构建 **1.0.2.1**，与作者原版一致。
- 作者 0.2.4 已在 VODKA、LarpMoreBetter、VISE 上测试；YF04 修改版由 YFTX04 在本地测试。
- 动态射速测量依赖武器池/弹药记录的内存布局，首次启用会在后台扫描内存（低优先级线程，约十几秒）；不匹配时自动回退，不会崩溃。关闭时无额外内存扫描。

## 致谢

- **kGierek (lagman)**：原版 Enhanced Triggers 的创意、设计与实现
- **VIctory-xmem**（PR #273）：PS5 扳机效果及编码基础
- **VODKA** 项目：游戏地址参考
- **Kerosene**（ACDevkit）：发动机/变速箱组件链与武器池/弹药记录布局
- **ViceHook / ViceMenu**（Ethan Aldrich）：插件加载器与车辆列表
- **YFTX04**：YF04 修改版增强与简体中文支持

GPL-3.0-or-later，见 `LICENSE`；其他许可见 `THIRD-PARTY.txt`。
