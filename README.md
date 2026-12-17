# Enhanced Triggers

Realistic DualSense adaptive triggers for GTA VI free roam, with an in-game menu.
A ViceHook plugin (`.asi`) for game build **1.0.2.1**. Offline story mode only.

You need a **DualSense** or **DualSense Edge**. Other controllers have no adaptive triggers.

## Features

- **Weapons:** pistols, rifles and shotguns each have their own R2 pull, and heavier weapons are felt earlier on L2. Automatic weapons shake R2 while they fire, and grenades end in a small click
- **No ammo:** R2 goes free when the weapon is empty or loading, with a small click at the very end (on, weak or off)
- **Starting vehicles:** two light clicks for a car, like a key in the ignition; a lever that gets heavier and ends in a click for a motorcycle
- **Driving:** the brake gets firmer the further you press and buzzes gently at the end; R2 buzzes when you pull away hard
- **Motorcycles and bicycles:** a throttle spring on motorcycles, light pedals on bicycles
- **Boats:** a light throttle lever and a deep engine buzz on R2, and no brake on L2
- **Planes and helicopters:** L2 and R2 are the throttle lever, back and forward, heavier in helicopters, R2 buzzes with the engine as a plane takes off, and the engine starts with a lever (plane) or a switch (helicopter)
- **Gym:** weights feel heavier with the load and as your character gets tired, both triggers shake when a weight is too heavy and jolt when you drop it; tired arms tremble when you hold a weight up or hang from a bar; kettlebells are heavy at the bottom and light at the top
- **Fishing:** the rod pulls back harder the further you wind up, a light tremble is a nibble and a strong jolt is the bite, the fish jerks L2 when you hook it, and cutting the line gives two snips
- **Free when it should be:** no resistance in the weapon wheel, and the car-starting minigame keeps the game's own triggers
- **Everything is optional:** each effect can be switched off; weapons, cars and motorcycles each have their own strength, and so does every vibration
- **Menu for keyboard and controller:** 5 colour themes, adjustable size, position and background
- **7 languages:** English, Spanish, Portuguese (Brazil), French, German, Italian and Polish

The mod changes only the triggers, not the vibration motors or the controller's speaker.

## Install

1. Install **ViceHook**: https://github.com/0x000NULL/vicehook
2. Copy `EnhancedTriggers.asi` into your layer's mods folder, next to `ViceHook.dll`.
3. Your launcher's own DualSense trigger option (in VODKA: **DualSense Adaptive Triggers**) can stay on or off. The mod replaces its effects.
4. Start the game, load your save and press **F3**, or hold **R1** and press **D-pad Down**.

| Layer | Usual mods folder |
|---|---|
| VODKA | `%LOCALAPPDATA%\VODKA\mods` |
| larp | `%LOCALAPPDATA%\larp\mods`, or `mods` in the larp folder |
| VIctory and its forks | `%LOCALAPPDATA%\victory\mods` |
| darner | `%LOCALAPPDATA%\darner\mods` |

On VIctory, F3 may already be taken: use the controller, or change the key (see Settings).

To remove it, delete `EnhancedTriggers.asi`, `.ini` and `.log`. It does not write to your saves.

## What has been tested

- In game: VODKA 0.7.6, over USB and Bluetooth, with VODKA's own triggers on and off.
- Not yet: larp, VIctory and darner. Reports are welcome.

## Settings

The menu saves to `EnhancedTriggers.ini`, next to the mod. To use another key or pad
combination, close the game and edit `menu_key` and `menu_pad`. The names are listed at the top of the file.

## If you feel nothing

- The top of the menu shows your controller and how it is connected. If it says that no DualSense was found, turn on your launcher's DualSense options, or unplug the controller and plug it in again.
- Close Steam Input, DS4Windows and DSX. They can hide the controller or set the triggers themselves.

## Translations

The menu follows the language of Windows; change it in Menu settings. Each language is one text file in
`src/lang`. Corrections are welcome as an issue or a pull request.

## Reporting bugs

Open an issue and attach `EnhancedTriggers.log` and `EnhancedTriggers.ini` from the `mods` folder.
Copy the log **before starting the game again**: each start overwrites it.

## Credits

- **lagman** (kGierek): idea, design, testing, this mod
- **VIctory-xmem** (PR #273): the PS5 trigger effects and their encoding, which this mod builds on
- **VODKA** project: the game addresses this mod uses
- **ViceHook** and **ViceMenu** (Ethan Aldrich): the plugin loader and the vehicle list

The trigger effects come from lagman's VODKA pull request
[#2443](https://github.com/skuza-oss/vodka/pull/2443), rebuilt as a ViceHook plugin in December 2026.

GPL-3.0-or-later, see `LICENSE`. Other licences: `THIRD-PARTY.txt`.
