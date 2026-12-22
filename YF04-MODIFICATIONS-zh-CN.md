# YF04 修改的增强

基于 Enhanced Triggers 0.2.4 的改动（已合并作者 0.2.0–0.2.4 功能并保留 YF04 修改；版本号 0.2.4），仅适用于游戏 1.0.2.1。
所有新增功能都放在独立的菜单页中，因此作者原有的页面和作者原版预设保持原样。

## 在哪里开启

打开菜单（默认 **F3**，或按住 **R1** + **方向键下**；以 `EnhancedTriggers.ini` 里的 `menu_key` / `menu_pad` 为准），进入新增页面：

**`YF04 modified enhancements`**（中文：**YF04修改的增强**）——主页面上的最后一个页面，在“菜单设置”之前。

| 选项（英文 / 中文） | ini 键 | 可选值 | 默认 | 作用 |
|---|---|---|---|---|
| Car L2/R2 kick preset / 汽车 L2/R2 弹手预设 | `car_kick_preset` | modified, author | modified | 一个开关同时控制汽车的 L2 和 R2。 |
| Car R2 kick strength / 汽车 R2 弹手强度 | `car_r2_kick_strength` | off, light, normal, strong | normal | 汽车修改版 R2 断油弹手的强度。 |
| Car L2 kick strength / 汽车 L2 弹手强度 | `car_l2_kick_strength` | off, light, normal, strong | normal | 汽车修改版 L2 刹车弹手的强度。 |
| Motorcycle L2/R2 kick preset / 摩托车 L2/R2 弹手预设 | `bike_kick_preset` | modified, author | modified | 一个开关同时控制摩托车的 L2 和 R2。 |
| Motorcycle R2 kick strength / 摩托车 R2 弹手强度 | `bike_r2_kick_strength` | off, light, normal, strong | normal | 摩托车修改版 R2 断油弹手的强度。 |
| Motorcycle L2 kick strength / 摩托车 L2 弹手强度 | `bike_l2_kick_strength` | off, light, normal, strong | normal | 摩托车修改版 L2 刹车弹手的强度。 |
| Car L2: free travel / 汽车 L2：无阻力行程 | `car_l2_free_travel` | 0%–100%，10% 一档 | 0% | 阻力/效果介入前的无阻力行程（按扳机分别设置）。 |
| Car R2: free travel / 汽车 R2：无阻力行程 | `car_r2_free_travel` | 0%–100%，10% 一档 | 0% | 汽车 R2 同上。 |
| Motorcycle L2: free travel / 摩托车 L2：无阻力行程 | `bike_l2_free_travel` | 0%–100%，10% 一档 | 0% | 摩托车 L2 同上。 |
| Motorcycle R2: free travel / 摩托车 R2：无阻力行程 | `bike_r2_free_travel` | 0%–100%，10% 一档 | 0% | 摩托车 R2 同上。 |
| R2 kick: RPM threshold / R2 弹手：转速触发百分比 | `rpm_kick_at` | 50%–100%，5% 一档 | 95% | 修改版 R2 断油检测从红线这个百分比开始监测。 |
| L2 brake kick: travel threshold / L2 刹车弹手：行程触发百分比 | `brake_kick_at` | 50%–100%，5% 一档 | 90% | 修改版刹车弹手需要 L2 达到这个行程百分比才允许触发。 |
| Fire rate: dynamic R2 kick / 射速：动态 R2 弹手 | `fire_rate_kick` | off, on | off | 全自动武器按实测射速调整 R2 弹手频率；半自动武器按玩家开火节奏每次单发弹手。 |
| Per-weapon firing feedback / 武器独立射击反馈 | `weapon_fire_preset` | off, on | on | 全自动武器使用各自测得的预设频率，而不是按武器组统一预设。 |
| Gear reading: our telemetry / 挡位读取：使用本模组遥测 | `telemetry_gear` | off, on | on | 换挡反馈改用本模组的发动机遥测读取挡位，而不是作者每帧的挡位查询。 |

说明：

- **使用修改版效果**：保持两个预设为 `modified`（默认）。如果想对汽车和/或摩托车切回作者行为，把对应预设改为 `author`。
- 预设为 `modified` 时，该弹手不再使用作者原来的对应选项，而是使用上面新的强度选项；预设为 `author` 时，新强度无效，重新使用作者的原选项。
- 强度选 `off` 表示关闭该修改版弹手。
- 修改即时生效，无需重启。
- `car_l2_free_travel` 等四个无阻力行程对作者原版和修改版预设都生效（只在正常驾驶时裁剪扳机效果的前段区域，不包括载具起步小游戏/HOTWIRE 阶段）。
- 旧的 `EnhancedTriggers.ini` 可以继续使用；缺少的新键自动使用上表默认值。
- 原来的 Cars / Motorcycles and bicycles 页面已恢复为作者原始行布局。新增了简体中文（`zh-CN`）菜单语言，中文 Windows 下会自动选中。

## 与原版的主要区别

| 项目 | 原始 0.1.86 | 本版本（预设为 `modified` 时） |
|---|---|---|
| 汽车/摩托车 R2 弹手 | `LAUNCH` 35 Hz：R2 行程 ≥ 约 80% 且低速（<10 m/s）；达到可选的 `LIMIT` 45 Hz：速度接近极速并平稳时 | 断油反弹：大油门，转速达到所选红线百分比后，监测转速明显的下降→回升；单一效果，震动频率跟随实测断油周期。不限挡位、不限车速。 |
| 汽车 L2 刹车弹手 | `BRAKE_END` 30 Hz：L2 踩到底（手柄行程 ≥235 开，≤217 关） | `BRAKE_END_MOD` 12 Hz（类似 ABS）：减速度 ≥10 m/s² 开启（降到 <5 才停），L2 ≥ 所选行程百分比（默认 90%），车速 ≥1 m/s。不依赖标题是否发送刹车效果。 |
| 摩托车 L2 刹车弹手 | 同样为作者原版 30 Hz 的 L2 踩到底规则（并且要求标题刹车效果可识别、方向为已知向前） | 12 Hz 弹手：减速度 ≥10 m/s² 开启（<5 才停，与汽车一致），L2 ≥ 所选百分比，车速 ≥1 m/s；即使标题不发刹车效果或方向未知也能触发，只有明确后退会屏蔽。 |
| 各载具/扳机弹手强度 | 复用作者选项（`hard_start_buzz`、`top_speed_buzz`、`brake_buzz`、`motorcycle_hard_start_buzz`、`motorcycle_brake_buzz`） | 汽车 R2、汽车 L2、摩托车 R2、摩托车 L2 各自独立的 `off`/`light`/`normal`/`strong` 强度。 |
| 扳机无阻力行程 | 无 | 4 个死区设置；清除所选行程比例以下的扳机效果区（0–100%，10% 一档）。 |
| 武器射速 | 按武器组固定频率（步枪 10 Hz、SMG 14 Hz、机枪 9 Hz）；半自动武器在标题发震动的整个期间持续震动 | 从游戏弹药记录读取实时弹夹：全自动武器按实测 RPM/60 调整连发频率（先使用组预设，测出 2 个间隔后切换）；半自动/三连发/手动武器按玩家开火节奏每次单发弹手 55 ms；射速写入日志。 |
| 语言 | 7 种 | 新增简体中文（`zh-CN`）。 |

作者原版预设没有改动：`Car L2/R2 kick preset = author` 和 `Motorcycle L2/R2 kick preset = author` 会恢复原来的逻辑和选项。

## 实现细节

### 1. 引擎遥测（`src/telemetry.rs`，新增）

在 1.0.2.1 构建上读取玩家当前载具的发动机转速、红线、怠速，移植自 Kerosene 的组件链（Kerosene 为 MIT 许可，已在 `THIRD-PARTY.txt` 署名）：

- 载具指针来自标题自己的载具 hook（`holder + 2200`）；ECS 句柄位于 `vehicle + 0x9C`。
- 调用任何标题函数前先校验其开头字节：
  - 载具有效性检查组件 `base + 0x575280`（accessor 前 13 字节），
  - 发动机组件 `base + 0x50572A0` 和变速箱组件 `base + 0x5056860`（各 16 字节 accessor）。
- 发动机组件指针 `+0xF0` 才是发动机对象；通过 `ReadProcessMemory` 读取字段：
  - RPM 在 `+0x34`，红线在 `+0x70`，怠速在 `+0x74`（rad/s × 9.549296586 = RPM），
  - 变速箱字段在 `+0x10 + {0xC4, 0xD4, 0xE8, 0xE4}`（当前挡/挡数/一挡/倒挡）。
- 变速箱是可选的：当变速箱布局不匹配（摩托车、CVT）时仍能读取 RPM/红线。所有数值使用前都做范围校验。
- 失败时（签名不符、组件缺失、数值无效）只记一次日志，修改版 R2 弹手保持关闭；不会跨载具缓存结果（每帧重新解析）。
- 日志：启动时 `engine: its own numbers are read`；每辆载具 `engine: XXXX rpm of XXXX, idle ..., gear ... of ...`；或 `engine: <原因>; the triggers go by its speed`。

### 2. 修改版 R2 弹手——断油反弹（`src/ride.rs`）

`RevBounce` 状态机，在 `ride::poll` 中每帧喂入数据：

- 需要 R2 ≥242（约 95%）才进入检测，低于 204 退出。
- 采样频率 **30 Hz**（33 ms 闸门；更快的脚本帧只沿用上一次结果）。
- 当 `rpm >= redline * rpm_kick_at%`（默认 95%）时进入预备状态。
- 预备后跟踪峰值；从峰值回落 **红线的 0.6%**（7000 转时约 42 rpm）视为开始断油；从谷底回升 **红线的 0.3%** 确认完成一次“降→升”，弹手才启动。回落超过 **红线的 10%** 视为离开断油区并复位。松油门、丢失遥测或切换百分比都会复位。
- 频率：第一次反弹用半周期估算 `2 * (t_trough - t_peak)`，之后用相邻两次回升确认之间的周期 `1000 / period_ms`；系数 0.5 做平滑，限幅 5–60 Hz；写入 `MultiVibration.frequency`（11 字节效果的第 9 字节）。
- 振幅使用与作者 `LIMIT` 相同的分区模板：`[0,0,0,0,0,0,1,2,2,2]`，按对应载具的 `*_r2_kick_strength` 选项缩放（`off` 表示关闭）。
- 不依赖挡位、轮速或车辆是否移动；原地空挡、任何挡位都能工作。烧胎与引擎受损效果仍按原有优先级叠加/覆盖。
- 日志（有上限）：`rev: watching from ...`、`rev: bounce X Hz (... ms; peak ..., trough ...; kick X Hz)`、`rev: left the limiter ...`。
- `author` 预设保持原来的 `Launch` / `Limit` 及其选项不变。

### 3. 修改版 L2 刹车弹手（`src/ride.rs`、`src/feel.rs`）

- 减速度由 `SPEED` 原生值按帧差计算，用系数 0.35 平滑。
- 汽车和摩托车统一使用相同阈值：≥10 m/s² 开启，<5 m/s² 关闭。
- 还需要：L2 原始行程 ≥ `brake_kick_at%`（通过 `round(pct * 2.55)` 换算；默认 90% = 230/255）、车速 ≥1 m/s、L2 刹车阻力选项不是 `off`、处于汽车/摩托车内（非起步阶段）。
- 不要求标题发送可识别的车辆刹车效果；摩托车上只有方向为 `Rolls::Back` 时才屏蔽（方向未知允许）。
- 波形：`BRAKE_END_MOD` = `MultiVibration`，**12 Hz**，分区 `[0,0,0,0,0,0,0,1,2,2]`，按 `car_l2_kick_strength` / `bike_l2_kick_strength` 缩放。
- 作者的 `BRAKE_END` 恢复为原始 30 Hz；作者预设使用原来的手柄 `L2_AT_END` 滞回（≥235 开，≤217 关）和原 `brake_buzz` 逻辑。
- 日志（有上限）：`brake: kick on at X m/s² (speed ..., car|motorcycle)`、`brake: peak X m/s² on ... before it eased off`。

### 4. K17 MCD 全自动

已移除之前专门给 K17 的“复用 SMG 预设”选项及其固定 14 Hz 连发。K17 MCD（`0x58A6DAA2`）现在走通用全自动流程：目录将其标记为 FullAuto，R2 拉力/瞄准保持手枪，连发频率使用实测射速；当标题在开火时不发震动时，根据实时开火事件合成通用全自动震动（振幅按 `bursts`，频率取实测值或武器组预设）。

### 5. 效果开始前的无阻力行程（`src/feel.rs`、`src/trigger.rs`）

- 四个选项（`car_l2_free_travel`、`car_r2_free_travel`、`bike_l2_free_travel`、`bike_r2_free_travel`），0–100%，10% 一档，默认 0%。
- 在所有效果计算完之后应用，仅限驾驶汽车/摩托车时（`in_vehicle`、非 `starting`、非 `HOTWIRE` 小游戏）。
- DualSense 效果负载只有 10 个区，每区 10% 行程。对于 `0x21`（Feedback / Slope / MultiFeedback）和 `0x26`（MultiVibration）模式，位于 `percent / 10` 以下的区会清除 active 位和强度位；如果没有剩余有效区，则释放扳机（`0x05`）。`0x25` Weapon 效果不处理。
- 100% 时，该扳机在正常驾驶期间完全无阻力、无震动效果。
- 对作者原版和修改版预设都生效；如果使用了非档位百分比会向上取整。

### 6. 实时弹夹与射速（`src/live_ammo.rs`、`src/weapon_catalog.rs`，新增）

- 1.0.2.1 上弹药原生函数不可靠（`GET_PED_AMMO_BY_TYPE` 滞后）甚至会崩溃（`SET_AMMO_IN_CLIP`），因此实时弹夹直接从游戏的弹药记录读取，布局来自 Kerosene 的研究和实测（MIT，已在 `THIRD-PARTY.txt` 署名）：
  - 武器池对象步长 `0x11D0`，vtable 为 `image+0x65FB960` 或 `image+0x6650250`；对象 `O` 中：武器哈希 `+0xE90`、弹药记录指针 `+0x11A8`、owner `+0x11C8`（`owner-0x70` 是 ped 实体，与 `image+0xAB56E38` 的本地玩家比较）。
  - 记录：`-0xC` 弹夹容量、`-4` 弹夹当前余弹、`+0` 总弹药；只有通过范围校验的记录才会被使用。
  - 所有读取都通过 `ReadProcessMemory` 只读进行，地址错误或移动不会导致游戏崩溃。武器池没有固定全局地址，首次启用时每帧扫描 4 MB 可写非镜像内存（几秒，日志提示一次），找到后沿池遍历；读档导致池移动时最多每分钟重新搜索一次。
- `src/weapon_catalog.rs` 内置游戏武器目录中全部 57 把枪的射击模式与名称（来自 Kerosene 的 `weapons_catalog.inc`）：16 把全自动、22 把半自动、3 把三连发、16 把手动（栓动/泵动/折管/单发）。目录未收录的变体按武器组回退（SMG/MG/HEAVY 视为全自动，其他枪视为半自动）。
- 射速跟踪器：
  - 每帧比较当前武器弹夹与上一帧。减少 1–8 发视为开火事件；增加（换弹/补弹/换枪）忽略并重置开火计时；换枪重置当前计时但保留按武器 hash 缓存的结果。
  - 全自动：用两次开火事件的间隔计算 `delta * 60000 / dt_ms` RPM，EMA 系数 0.35；测出 2 个间隔后，连发频率改为 `clamp(round(rpm / 60), 5, 60)` Hz（之前用武器组预设）。按武器 hash 缓存，同一把枪下次直接使用实测值。
  - 半自动、三连发与手动：每次开火事件触发一次 55 ms 单发弹手；两次开火之间把标题持续发送的开火震动替换为普通 R2 阻力，因此反馈跟随玩家扣扳机的节奏（三连发按每发单次弹手）。
  - `feel.rs`：全自动 R2 震动第 9 字节（频率）替换为实测 Hz；半自动脉冲使用 `single_kick`（振幅按 `bursts` light/normal/strong 为 2/4/6，频率取武器组 fire 档案或 14 Hz），两发之间使用 `pull_for`。
  - 日志（`EnhancedTriggers.log`）：全自动输出 `fire rate: <名称> (<hash>) <模式>: <rpm> rpm = <hz> Hz, <n> shots`；其他输出 `fire rate: <名称> (<hash>) <模式>: player <rpm> rpm (<ms> ms between shots), <n> shots`；首次测出时记录，之后只在明显变化时记录（全自动 ≥8%/20 发，其他 ≥25%/10 发）。
- 选项 `fire_rate_kick`（默认 off）控制动态测量。
- 当 `weapon_fire_preset`（默认 on）开启时：半自动与单发/手动武器每次开火给一次 55 ms 单次弹手（用 `IS_PED_SHOOTING` 检测）；三连发武器（Girardi ES18、Hillinger Heathen、Deever Tech DSG）每次三连发给三次 10 Hz 弹手；两次弹手之间把标题持续震动替换为普通阻力。开关关闭时保持标题原始行为。

### 7. 设置、菜单与本地化

- `src/settings.rs`：在作者 66 个选项之后追加 15 个 YF04 选项（`CHOICES` 长度 81），ini 键和默认值见上表；辅助函数 `rpm_kick_percent()`（50–100）、`brake_kick_pull()`（50–100% → 原始行程值）。
- `src/menu.rs`：新增 `PARTS` 页面 `"YF04 modified enhancements"`，包含 15 行；主页面在“菜单设置”之前加入该页；作者的 Cars 与 Motorcycles 页面保留 0.2.x 新行（换挡、加油等）。检查所有选项可到达的测试现在改为去重（所有新增项集中在新页面）。
- `src/lang.rs` 及 `src/lang/*.txt`：作者 17 种语言（16 个文本文件）都追加了 YF04 页面/选项文本（键顺序一致，各 237 行）。
- `Cargo.toml`：版本 0.2.4。
- 已合并作者 0.2.0–0.2.4：换挡反馈、加油站加油、健身房 QTE 重做、17 种语言、武器跟随游戏开火/装填状态与空仓咔哒调整、loader 性能/卡顿修复、cost 耗时统计、热重载/卸载以及 VISE 支持。
- `README.md` / `THIRD-PARTY.txt`：更新功能说明、8 种语言以及 Kerosene MIT 署名。

## 改动/新增的文件

新增：
- `src/telemetry.rs`
- `src/live_ammo.rs`
- `src/weapon_catalog.rs`
- `src/lang/zh-CN.txt`
- `YF04-MODIFICATIONS.md`（英文版）

修改：
- `src/lib.rs`、`src/title.rs`、`src/ride.rs`、`src/feel.rs`、`src/trigger.rs`、`src/ammo.rs`、`src/pad.rs`、`src/settings.rs`、`src/menu.rs`、`src/lang.rs`
- `src/lang/{de,es,fr,it,pl,pt-BR}.txt`
- `Cargo.toml`、`README.md`、`THIRD-PARTY.txt`

## 测试

- `cargo test --release -- --test-threads=1`：**79 项全部通过**。
- 新增测试覆盖：引擎字段布局及变速箱可选、断油预备/下降/回升/频率/采样闸门、汽车与摩托车刹车阈值、自由行程字节裁剪、汽车/摩托车独立预设与强度、每种语言下的新菜单页、武器目录射击模式、弹药记录校验、全自动 RPM/Hz 测量与换弹处理、半自动/三连发单发弹手节奏，以及射速到扳机反馈的映射（包括无标题震动时的通用全自动震动）。

## 已知限制/说明

- 遥测只在游戏构建 1.0.2.1 且校验字节匹配时运行；否则修改版 R2 保持关闭，作者预设仍可用。
- 30 Hz 的断油采样最擅长分辨低频断油反弹；非常高的反弹频率（约 15 Hz 以上）只能平均/近似。
- 无阻力行程和所有 DualSense 效果都受手柄 10 个 10% 分区的量化限制；5% 的步进在硬件上无法区分，所以菜单采用 10% 一档。
- 实时弹夹读取依赖 1.0.2.1 的武器池布局（与模组其余部分相同的版本校验）；若布局不匹配，`fire_rate_kick` 保持不生效并使用原来的武器组预设。
- 首次搜索武器池放在独立的低优先级后台线程（5 ms 分片、间隔 1 ms 休眠、64 KB 块），游戏线程不再扫描内存，不会被拖慢；读取失败只跳过当前块。实时采样最多每 4 ms 一次，缓存的弹药记录只读一次（owner/hash 每 500 ms 复核），备弹原生日志最多每秒 4 次。只有池的 anchor 失效时才放弃武器池，因此换枪或换弹不会重新开始搜索。在搜索完成并测出前两个间隔之前，使用武器组预设频率。
- 半自动单次弹手是每次 55 ms 的短震动，因此两次可分辨弹手的最小间隔约为 55 ms。
