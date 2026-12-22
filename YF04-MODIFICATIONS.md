# YF04 Modified Enhancements

Changes made on top of Enhanced Triggers 0.2.4 (merged author 0.2.0–0.2.4 features with our YF04 modifications; version 0.2.4), for game build 1.0.2.1.
All new features live on their own menu page, so the original pages and author presets stay as they were.

## Where to turn them on

Open the menu (default **F3**, or hold **R1** + **D-pad Down**; whatever `menu_key` / `menu_pad` says in `EnhancedTriggers.ini`), then open the new page:

**`YF04 modified enhancements`** (Chinese: **YF04修改的增强**) — the last page on the main page, before Menu settings.

| Row (English / Chinese) | ini key | Choices | Default | What it does |
|---|---|---|---|---|
| Car L2/R2 kick preset / 汽车 L2/R2 弹手预设 | `car_kick_preset` | modified, author | modified | One switch for both L2 and R2 in cars. |
| Car R2 kick strength / 汽车 R2 弹手强度 | `car_r2_kick_strength` | off, light, normal, strong | normal | Strength of the modified car R2 rev-limiter bounce. |
| Car L2 kick strength / 汽车 L2 弹手强度 | `car_l2_kick_strength` | off, light, normal, strong | normal | Strength of the modified car L2 brake kick. |
| Motorcycle L2/R2 kick preset / 摩托车 L2/R2 弹手预设 | `bike_kick_preset` | modified, author | modified | One switch for both L2 and R2 on motorcycles. |
| Motorcycle R2 kick strength / 摩托车 R2 弹手强度 | `bike_r2_kick_strength` | off, light, normal, strong | normal | Strength of the modified motorcycle R2 rev-limiter bounce. |
| Motorcycle L2 kick strength / 摩托车 L2 弹手强度 | `bike_l2_kick_strength` | off, light, normal, strong | normal | Strength of the modified motorcycle L2 brake kick. |
| Car L2: free travel / 汽车 L2：无阻力行程 | `car_l2_free_travel` | 0%..100% in 10% steps | 0% | Free travel before any L2 effect starts (per trigger). |
| Car R2: free travel / 汽车 R2：无阻力行程 | `car_r2_free_travel` | 0%..100% in 10% steps | 0% | Same for R2. |
| Motorcycle L2: free travel / 摩托车 L2：无阻力行程 | `bike_l2_free_travel` | 0%..100% in 10% steps | 0% | Same for motorcycle L2. |
| Motorcycle R2: free travel / 摩托车 R2：无阻力行程 | `bike_r2_free_travel` | 0%..100% in 10% steps | 0% | Same for motorcycle R2. |
| R2 kick: RPM threshold / R2 弹手：转速触发百分比 | `rpm_kick_at` | 50%..100% in 5% steps | 95% | Share of the redline where the modified R2 bounce detector starts watching. |
| L2 brake kick: travel threshold / L2 刹车弹手：行程触发百分比 | `brake_kick_at` | 50%..100% in 5% steps | 90% | Share of L2 travel needed before the modified brake kick may fire. |
| Fire rate: dynamic R2 kick / 射速：动态 R2 弹手 | `fire_rate_kick` | off, on | off | Full-auto weapons use the measured fire rate for R2's buzz; semi-auto weapons give one short kick per shot at the player's pace. |
| Per-weapon firing feedback / 武器独立射击反馈 | `weapon_fire_preset` | off, on | on | Full-auto weapons use their own measured preset frequency instead of the weapon-group preset. |
| Gear reading: our telemetry / 挡位读取：使用本模组遥测 | `telemetry_gear` | off, on | on | Gear-change feedback reads the gear from our engine telemetry instead of the author's per-frame gear lookup. |

Notes:

- **To use the modified effects**: keep both presets on `modified` (default). To go back to the author's behaviour for cars and/or motorcycles, set the respective preset to `author`.
- When a preset is `modified`, the original author options for that kick are not used; the matching new strength option above is used instead. With `author`, the new strengths are ignored and the author's original options apply again.
- `off` as a strength disables that modified kick.
- Changes apply live; no restart needed.
- `car_l2_free_travel` etc. apply to both presets (they trim the start of the trigger's effect zones while driving, not during vehicle start/hotwire).
- Old `EnhancedTriggers.ini` files keep working; missing keys take the defaults above.
- The original Cars / Motorcycles and bicycles pages were restored to their original row layout. A Chinese (`zh-CN`) menu language was added and is chosen automatically on Chinese Windows.

## Summary of differences from the original

| Area | Original 0.1.86 | This version (when set to `modified`) |
|---|---|---|
| R2 car/motorcycle kick | `LAUNCH` 35 Hz from R2 travel >= ~80% and low speed (<10 m/s), plus optional `LIMIT` 45 Hz when speed levels off near top speed | Rev-limiter bounce: full gas, RPM reaches the chosen share of redline, RPM drops and rises again; one effect whose vibration frequency follows the measured bounce. No gear or speed limits. |
| L2 brake kick (car) | `BRAKE_END` 30 Hz when L2 is pressed to its end (pad travel >= 235, <= 217 off) | `BRAKE_END_MOD` 12 Hz (ABS-like) when deceleration >= 10 m/s² (stays until <5), L2 >= chosen share (default 90%), speed >= 1 m/s. Does not depend on title brake effect. |
| L2 brake kick (motorcycle) | Same author 30 Hz L2-at-end rule (and required the title's brake effect and a known forward direction) | 12 Hz kick when deceleration >= 10 m/s² (stays until <5, same as cars), L2 >= chosen share, speed >= 1 m/s; works even if the title sends no brake effect or direction is unknown; only rolling back blocks it. |
| Per-vehicle/trigger kick strengths | Reused author options (`hard_start_buzz`, `top_speed_buzz`, `brake_buzz`, `motorcycle_hard_start_buzz`, `motorcycle_brake_buzz`) | Independent `off`/`light`/`normal`/`strong` strengths for car R2, car L2, motorcycle R2, motorcycle L2. |
| Trigger free travel | None | 4 dead-zone settings; clears trigger effect zones below the chosen share of travel (0–100%, 10% steps). |
| Weapon fire rate | Fixed group buzz frequencies (rifle 10 Hz, SMG 14 Hz, MG 9 Hz); semi-auto weapons buzz as long as the title sends vibration | Live magazine read from the game's ammo records; full-auto buzz frequency follows the measured RPM/60 (after 2 intervals, group preset before); semi-auto/burst/manual weapons give one 55 ms kick per shot at the player's own pace; rates are logged. |
| Language | 7 languages | + Simplified Chinese (`zh-CN`). |

Author presets are unchanged: `Car L2/R2 kick preset = author` and `Motorcycle L2/R2 kick preset = author` restore the original logic and options.

## Implementation details

### 1. Engine telemetry (`src/telemetry.rs`, new)

Reads engine RPM/redline/idle for the player's vehicle on build 1.0.2.1, ported from Kerosene's component chain (Kerosene is MIT; credited in `THIRD-PARTY.txt`):

- Vehicle pointer comes from the title's own vehicle hook (`holder + 2200`); ECS handle at `vehicle + 0x9C`.
- Before calling any title function, its first bytes are checked:
  - vehicle validity component `base + 0x575280` (first 13 accessor bytes),
  - engine component `base + 0x50572A0` and gearbox component `base + 0x5056860` (16 accessor bytes each).
- Engine component pointer + `0xF0` gives the engine object; fields read with `ReadProcessMemory`:
  - RPM at `+0x34`, redline at `+0x70`, idle at `+0x74` (rad/s × 9.549296586 = RPM),
  - gearbox fields at `+0x10 + {0xC4, 0xD4, 0xE8, 0xE4}` for current/top/first/reverse gear.
- Gearbox is optional: RPM/redline are still read when the gearbox layout does not match (motorcycles, CVT). All numbers are range-checked before being used.
- On failure (bad signature, missing component, invalid values) it logs once and the modified R2 kick simply stays off; the result is never cached across vehicles (re-resolved each frame).
- Log lines: `engine: its own numbers are read` at startup, `engine: XXXX rpm of XXXX, idle ..., gear ... of ...` per vehicle, or `engine: <reason>; the triggers go by its speed`.

### 2. Modified R2 kick — rev-limiter bounce (`src/ride.rs`)

`RevBounce` state machine, fed once per frame from `ride::poll`:

- Requires R2 >= 242 (about 95%) to engage, releases below 204.
- Samples at **30 Hz** (33 ms gate; faster script frames repeat the last result).
- Arm when `rpm >= redline * rpm_kick_at%` (default 95%).
- Once armed, track the peak; a fall of **0.6% of redline** (about 42 rpm at 7000) starts a cut; a rise of **0.3% of redline** from the trough confirms a complete drop+rise and switches the kick on. A fall deeper than **10% of redline** is treated as leaving the limiter and resets. Releasing the gas, losing telemetry or changing the threshold resets.
- Frequency: first bounce estimated from half a cycle `2 * (t_trough - t_peak)`, later bounces from recovery-to-recovery period `1000 / period_ms`; smoothed with factor 0.5, clamped to 5–60 Hz; written into `MultiVibration.frequency` (11-byte effect byte 9).
- Amplitude uses the same zone pattern as the author's `LIMIT`: `[0,0,0,0,0,0,1,2,2,2]`, scaled with the per-kind `*_r2_kick_strength` option (`off` = disabled).
- Does not depend on gear, wheel speed or whether the vehicle is moving; works standing still and in any gear. Burnout and damaged-engine effects still overlay with their original priorities.
- Logs (bounded): `rev: watching from ...`, `rev: bounce X Hz (... ms; peak ..., trough ...; kick X Hz)`, `rev: left the limiter ...`.
- `author` preset keeps original `Launch` / `Limit` and their options untouched.

### 3. Modified L2 brake kick (`src/ride.rs`, `src/feel.rs`)

- Deceleration is measured from the `SPEED` native frame to frame, smoothed with factor 0.35.
- Cars and motorcycles share the same thresholds: on at >= 10 m/s², off below 5 m/s².
- Also needs: L2 raw travel >= `brake_kick_at%` (via `round(pct * 2.55)`; default 90% = 230/255), speed >= 1 m/s, L2 brake resistance option not `off`, and being in a car/motorcycle (not during vehicle start).
- Does not require the title to send a recognised vehicle-brake effect; on motorcycles it only blocks when direction is `Rolls::Back` (unknown direction is allowed).
- Waveform: `BRAKE_END_MOD` = `MultiVibration` at **12 Hz**, zones `[0,0,0,0,0,0,0,1,2,2]`, scaled by `car_l2_kick_strength` / `bike_l2_kick_strength`.
- Author `BRAKE_END` is restored to its original 30 Hz; author preset uses the original pad `L2_AT_END` hysteresis (>= 235 on, <= 217 off) and original `brake_buzz` handling.
- Logs (bounded): `brake: kick on at X m/s² (speed ..., car|motorcycle)`, `brake: peak X m/s² on ... before it eased off`.

### 4. K17 MCD full-auto

The earlier K17-specific "reuse the SMG preset" option and its fixed 14 Hz burst were removed. K17 MCD (`0x58A6DAA2`) is handled by the generic full-auto path: the catalog marks it FullAuto, its R2 pull/aim stay a pistol's, and its buzz uses the measured fire rate. Where the title sends no vibration while firing, a generic full-auto buzz is synthesised from the live shot events (amplitude from `bursts`, frequency from the measured rate or the group preset).

### 5. Free travel before effects (`src/feel.rs`, `src/trigger.rs`)

- Four options (`car_l2_free_travel`, `car_r2_free_travel`, `bike_l2_free_travel`, `bike_r2_free_travel`), 0–100% in 10% steps, default 0%.
- Applied after all effects are computed, only while driving a car or motorcycle (`in_vehicle`, not `starting`, not the `HOTWIRE` mini-game).
- The DualSense effect payload has ten zones of 10% travel each. For modes `0x21` (Feedback / Slope / MultiFeedback) and `0x26` (MultiVibration), zones below `percent / 10` have their active bits and strength bits cleared; if no active zone is left the trigger is released (`0x05`). `0x25` Weapon effects are left alone.
- 100% makes the selected trigger completely free (resistance and vibration) during normal driving.
- Applies to both author and modified presets; values are rounded up if a non-step percentage is ever used.

### 6. Live magazine and fire rate (`src/live_ammo.rs`, `src/weapon_catalog.rs`, new)

- The game's ammo natives are stale (`GET_PED_AMMO_BY_TYPE`) or fault (`SET_AMMO_IN_CLIP`) on 1.0.2.1, so the live magazine is read from the game's ammo records, using the layout Kerosene researched and tested (MIT, credited in `THIRD-PARTY.txt`):
  - Weapon pool objects have stride `0x11D0` and vtable `image+0x65FB960` or `image+0x6650250`; in an object `O`: weapon hash `+0xE90`, ammo record pointer `+0x11A8`, owner `+0x11C8` (`owner-0x70` is the ped entity, compared with the local player at `image+0xAB56E38`).
  - Record: magazine size at `-0xC`, rounds in the magazine at `-4`, total at `+0`. Only records that pass range checks are used.
  - All reads go through `ReadProcessMemory`, read-only, so a wrong or moved address cannot crash the game. The pool has no fixed global, so the first use searches writable non-image memory `4 MB` per frame (a few seconds; logged once), then walks the pool from the found object. If the pool moves (a load), it is searched again at most once a minute.
- `src/weapon_catalog.rs` holds the game catalog's firing mode and name for all 57 guns (from Kerosene's `weapons_catalog.inc`): 16 full-auto, 22 semi-auto, 3 three-round burst, 16 manual (bolt/pump/break/single). Unknown variants fall back on the weapon group (SMG/MG/HEAVY full-auto; other guns semi-auto).
- Fire-rate tracker:
  - Every frame the magazine of the gun in hand is compared with the previous frame. A decrease of 1–8 rounds is a shot event; an increase (reload/refill/swap) is ignored and resets the shot clock; a weapon change resets the current clock but keeps per-hash results.
  - Full-auto: interval between shot events gives `delta * 60000 / dt_ms` RPM; EMA factor 0.35; after 2 intervals the buzz frequency becomes `clamp(round(rpm / 60), 5, 60)` Hz (before that the group preset is used). Values are cached per weapon hash, so the same gun reuses its measured rate.
  - Semi-auto, burst and manual: each shot event starts a 55 ms single kick; the title's continuous firing vibration is replaced by the ordinary R2 pull between kicks, so the feedback follows the player's trigger pace (a burst weapon kicks once per round).
  - `feel.rs`: full-auto R2 vibration byte 9 (frequency) is replaced by the measured Hz; semi-auto pulses use `single_kick` (amplitude 2/4/6 by `bursts` light/normal/strong, frequency from the group's fire profile or 14 Hz) and `pull_for` between shots.
  - Logs (in `EnhancedTriggers.log`): `fire rate: <name> (<hash>) <mode>: <rpm> rpm = <hz> Hz, <n> shots` for full-auto, and `fire rate: <name> (<hash>) <mode>: player <rpm> rpm (<ms> ms between shots), <n> shots` for the others; logged when first measured and then only on notable changes (≥8%/20 shots for full-auto, ≥25%/10 shots for the others).
- Option `fire_rate_kick` (default off) gates the dynamic measurement.
- With `weapon_fire_preset` on (default), semi-auto and single-shot/manual weapons give one 55 ms kick per shot (detected from `IS_PED_SHOOTING`), and three-round burst weapons (Girardi ES18, Hillinger Heathen, Deever Tech DSG) give three 10 Hz kicks per burst; between kicks the title's continuous vibration is replaced by the ordinary pull. With the option off, the title's original behaviour stays.

### 7. Settings, menu, localisation

- `src/settings.rs`: 15 YF04 choices appended after the author's 66 choices (`CHOICES` length 81), ini keys and defaults as in the table above; helper `rpm_kick_percent()` (50–100), `brake_kick_pull()` (50–100% -> raw pull).
- `src/menu.rs`: new `PARTS` page `"YF04 modified enhancements"` with 15 rows; main page adds it before Menu settings; the author's Cars and Motorcycles pages keep the 0.2.x rows (gear changes, refuelling). The test that checks every choice is reachable now deduplicates because the new page holds all additions in one place.
- `src/lang.rs` + `src/lang/*.txt`: the author's 17 languages (16 text files) all received the YF04 page/option strings (same key order, 237 lines each).
- `Cargo.toml`: version 0.2.4.
- Merged from author 0.2.0–0.2.4: gear-change feedback, refuelling, gym QTE rework, 17 languages, weapon follow-game/empty-click changes, loader performance/stutter fix, cost timing, hot-reload/unload and VISE support.
- `README.md` / `THIRD-PARTY.txt`: updated feature notes, 8 languages, and Kerosene MIT credit.

## Files changed / added

Added:
- `src/telemetry.rs`
- `src/live_ammo.rs`
- `src/weapon_catalog.rs`
- `src/lang/zh-CN.txt`
- `YF04-MODIFICATIONS.md`

Modified:
- `src/lib.rs`, `src/title.rs`, `src/ride.rs`, `src/feel.rs`, `src/trigger.rs`, `src/ammo.rs`, `src/pad.rs`, `src/settings.rs`, `src/menu.rs`, `src/lang.rs`
- `src/lang/{de,es,fr,it,pl,pt-BR}.txt`
- `Cargo.toml`, `README.md`, `THIRD-PARTY.txt`

## Testing

- `cargo test --release -- --test-threads=1`: **79 passed**.
- New tests cover: engine field layout and optional gearbox, rev-limiter arming/drop/rise/frequency/sampling gate, brake thresholds for car and motorcycle, free-travel byte trimming, independent car/motorcycle presets and strengths, the new menu page in every language, weapon catalog modes, magazine record checks, full-auto RPM/Hz measurement and reload handling, semi-auto/burst single-kick pacing, and the fire-rate feel mapping (including a generic full-auto buzz with no title vibration).

## Known limitations / notes

- Telemetry only runs on game build 1.0.2.1 where the checked bytes match; otherwise modified R2 stays off while author presets still work.
- 30 Hz bounce sampling resolves low-frequency limiter bounce best; very fast bounces above ~15 Hz are averaged/approximated.
- Free travel and all DualSense effects are quantised to the pad's ten 10% zones; 5% steps are not physically distinguishable, hence 10% menu steps.
- The live magazine reader depends on the 1.0.2.1 weapon-pool layout (same build check as the rest of the mod); if the layout is not recognised, `fire_rate_kick` stays inactive and the original group presets are used.
- The first weapon-pool search runs on its own low-priority thread (5 ms slices, 1 ms sleeps, 64 KB chunks), so the game thread never scans memory and cannot be starved; a failed read skips only that chunk. Live sampling runs at most once per 4 ms, the cached ammo record is one read (owner/hash re-checked every 500 ms), and the spare-round native log runs at most 4 times a second. The pool is only given up when its anchor is no longer valid, so a weapon swap or reload does not restart the search. Until the search finishes and the first two intervals are measured, the group preset frequency is used.
- The semi-auto single kick is a 55 ms vibration per shot; the minimum gap between distinguishable kicks is therefore about 55 ms.
