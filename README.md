# Enhanced DualSense (previously Enhanced Triggers)

200+ effects for the DualSense in GTA VI: adaptive triggers, haptic feedback and the light bar. Pick one of five presets and play, or change the effects yourself in a menu in the game.
One plugin file (`.asi`) for ViceHook or VISE.

You need a **DualSense** or **DualSense Edge**. Other controllers have no adaptive triggers.

Up to 0.3.0 this mod was called Enhanced Triggers. Its files keep that name (`EnhancedTriggers.asi`, `.ini` and `.log`): an update replaces the old file, and your settings are kept.

This is an unofficial mod. It is not affiliated with or endorsed by Sony or Rockstar Games. DualSense is a trademark of Sony Interactive Entertainment.

## Native settings in VISE

After loading a save, open **Pause → VISE Plugins → Enhanced DualSense**. If your pause menu lists plugins separately, choose **Enhanced DualSense** directly. Use **L1** and **R1** to switch tabs. Each row explains what it does on the right. Changes are saved to `EnhancedTriggers.ini` as you make them.

![Haptics tab with the native strength slider and its description](screenshots/06-haptics.jpg)

Use left and right on the 90 sliders to adjust values in their own units. For example, **Haptics → Strength** controls both grips together. **World → Steps: walking** changes just the strength of each footstep, from 0% to 300% in 5% steps.

**General** has presets, overall strength and saved profiles. To load or delete a profile, press the same action twice within five seconds. Moving away cancels it. Reopen the page to see the file list after saving or deleting a profile.

<details>
<summary>Where to find the menu and the other seven tabs</summary>

| Pause menu | Shared plugin list |
| --- | --- |
| ![VISE Plugins](screenshots/01-pause.jpg) | ![Enhanced DualSense](screenshots/02-vise-plugins.jpg) |

| General | Triggers |
| --- | --- |
| ![Presets and profiles](screenshots/03-general.jpg) | ![Weapons and trigger effects](screenshots/04-triggers.jpg) |

| Driving | World |
| --- | --- |
| ![Pedals and vehicles](screenshots/05-driving.jpg) | ![Steps and environmental effects](screenshots/07-world.jpg) |

| Light bar | Signals |
| --- | --- |
| ![Colours and brightness](screenshots/08-light-bar.jpg) | ![Police, health and story effects](screenshots/09-signals.jpg) |

![Controls tab with touchpad gestures and optional overlay settings](screenshots/10-controls.jpg)

</details>

### Help for the selected value

For 37 settings the description follows the selected value. For example, **By weapon** changes R2 resistance to match the gun. **At the shot** also lets the trigger give way when the gun fires.

| By weapon | Unchanged | At the shot |
| --- | --- | --- |
| ![By weapon](screenshots/11-by-weapon.jpg) | ![Unchanged](screenshots/12-unchanged.jpg) | ![At the shot](screenshots/13-at-the-shot.jpg) |

VISE 1.2.2 and 1.3.0 can leave the old text on screen until you move away and back. The setting itself takes effect immediately. The screenshots use the [VISE refresh fix](https://github.com/letilav0/VISE/pull/819) so the description changes while the same row stays selected.

<details>
<summary>Compare the three recoil styles on the Haptics tab</summary>

| A · Dry | B · Deep | C · Deepest |
| --- | --- | --- |
| ![A · Dry](screenshots/14-recoil-dry.jpg) | ![B · Deep](screenshots/15-recoil-deep.jpg) | ![C · Deepest](screenshots/16-recoil-deepest.jpg) |

</details>

The screenshots show the English plugin in a French game at 1920 × 1080 in SDR. VISE draws the shared plugin list when `pause_plugins_submenu` and its own overlay are enabled. The settings page uses the game's interface.

The plugin's own overlay is off by default when the native page is available. Turn on **Controls → Enable overlay** for live trigger graphs, recording custom button combinations or the Berserk page. Standalone ViceHook and VISE versions without the required settings API keep the original overlay.

## Features

The menu paths below refer to the original overlay. It has four sections: **Triggers**, **Haptics**, **Light bar** and **Settings**. Nearly every effect can be switched off there. The presets and your profiles are at the top of Settings.

### Presets and overall strength

**Preset** (Settings > Presets) selects what you feel and see, in the triggers, the haptics and the light bar at once:

- *balanced:* the default; what happens is felt, and little of what goes on all the time
- *minimal:* only what matters: shots, blows, explosions, crashes, falls and calls. The triggers have their resistance, but no extras, and the light bar shows police, stars and health
- *immersive:* nearly everything: your steps, your clothes and the seat, thunder, and rain while you walk too
- *action:* weapons and fights in full, vehicles lighter, the world around you quiet. The light bar shows police, health and fights
- *driver:* vehicles in full, weapons lighter, on foot only what matters. The light bar shows driving, police and health
- *your own:* as you have set it; it is kept while you try the others

**Overall strength** says how strong all of it is, on top of every other setting. *Gentle*, for the night and long sessions: softer haptics (70%), the lightest triggers and half the brightness. *Strong*: stronger haptics (130%) and firmer triggers.

A preset does not change colours, priorities, the touchpad or your settings for the resistance of guns and pedals, and it does not turn **Haptic feedback** on.

### Triggers

- **Weapons:** pistols, rifles and shotguns each have their own R2 pull, and R2 gives way just as the gun fires. Each round is one kick, at the pace the weapon really fires, slower in slow motion. Heavier weapons are felt earlier on L2; if you like, L2 gives way once as you bring one up and the stock clicks against your shoulder (*into the sights*). Grenades end in a small click. The sticky bomb is a button under R2: free, a click as it is armed, then a push back as you let go. While adrenaline works, the guns' triggers are lighter
- **No ammo:** R2 is free while the weapon loads, as in the game; with no rounds left at all, a small click at the very end
- **Starting vehicles:** two light clicks for a car, like a key in the ignition; a lever that gets heavier and ends in a click for a motorcycle
- **Cars:** each kind of car has its own pedals: sports cars, old ones with a big engine, trucks and electric ones. In all others the gas is free for the first half and light after it. If you prefer one gas or one brake for every car, choose it in the menu instead of *by car*. The brake gets firmer the further you press, and pulses like an ABS pedal while a wheel is about to lock. The resistance rests while you hold a pedal still (on or off). When L2 drives backwards it feels like the gas. Trucks, buses and other heavy vehicles brake firmer
- **Hot brakes** (cars and motorcycles): after a few hard stops from speed the brakes fade: L2 goes further before it pushes back, and is lighter. They cool down again while you do not brake
- **Engine in R2** (cars and motorcycles; off by default): close to the redline the engine beats against your finger, in the gears you choose, and on L2 in reverse. At the redline the pedal gives way for a moment, and short bursts hammer back.
- **Gear changes:** R2 lets go for a moment, pushes back and buzzes when the car changes gear on the gas, like a shift lever's gate, also with the pedal to the floor; the same on L2 while braking (off by default). Motorcycles have their own, like a quickshifter's cut
- **Jumps:** after a jump in a car both triggers go free until the wheels touch down, then a short thump
- **Engine off:** dead pedals, on a motorcycle a dead throttle, and a knock as the engine catches
- **A car that sinks:** once the water has stopped its engine, both triggers are loose
- **Speed limiter notch**, as on the PS5: a notch in R2's pull for your finger to rest on, from light (the PS5's own) to extra firm, at 30 to 90% of the pull. By default it is there, light and at 70%, while your launcher's speed limiter is on; set it to a strength of your own and it is always there. Up to the notch R2 has no other effects, not even gear changes, so that it keeps still under your finger. If your launcher has a speed limiter, its limit ends at the notch, wherever you put it (with some launchers it stays at 70%, and the menu says so), and away from the roads both are gone. The same notch is on a motorcycle's grip, and, with a strength of your own, on L2 when you reverse
- **Also off by default:** a buzz while the wheels spin, in place or on the move, or at top speed; a damaged engine that coughs on the gas; three clicks on L2 in a handbrake turn; a push on R2 as the nitro kicks in; a jolt in both triggers as you crash or something blows up near you
- **Motorcycles:** choppers, sports motorcycles and scooters each have their own throttle and brake, or all the one you choose; the brake is an even spring, and pulses only while the ABS works. The electric scooter's levers are lighter, and free for the first half
- **Bicycles:** R2 pushes back with each stroke of the pedals, harder as you set off, uphill and at a sprint; it is free while you coast. The brake lever is light
- **Boats:** one light throttle lever on both triggers, ahead on R2 and astern on L2, free for the first half; the airboat's long lever gets firmer as you push it; jet skis have a motorcycle's throttle and brake, with L2 as the gas when reversing. If you like, a deep engine buzz at full throttle until the boat is fast
- **Kayak and inflatables:** a light resistance on both triggers from half of the pull. In the kayak the trigger you hold also gets firm each time a blade is pulled through the water, and lets go as it comes out. In an inflatable R2 is like air in rubber: firmer towards the end, a little fuller with each stroke of your hands, and it gives way as a wave drops you
- **Planes and helicopters:** in planes L2 and R2 are the throttle lever, back and forward, and R2 buzzes with the engine at take-off; in helicopters they are the lever at the seat, R2 up and L2 down, and R2 buzzes with the rotor until you lift off; the engine starts with a lever (planes) or a switch (helicopters and the Lazer)
- **Parachute:** L2 pulls the left line down and R2 the right one, with a light resistance from half of the pull on, or, if you like, heavier the further you pull; a tug in both as it catches the air
- **Refuelling:** at the pump, R2 is the lever of the nozzle: loose at first, then it pushes back lightly for as long as you hold it. With a full tank it snaps against your finger and lets go
- **Gym:** when the weight is too heavy for a rep (the cross-mashing QTE), both triggers shake from the moment it starts to creep up, unless you mash cross, and they jolt when you drop it; tired arms tremble when you hold a weight up or hang from a bar. Weights feel heavier with the load and as your character gets tired; kettlebells are heavy at the bottom and light at the top
- **Fishing:** R2 is light as you pull the rod back and is pushed back as you let go for the cast; a light tremble is a nibble, a strong jolt is the bite, and cutting the line gives two snips
- **Holding hands:** while Jason and Lucia hold hands, R2 pushes back softly at the very end of its pull; if you like, a heart beats in it
- **Trigger specials:** more detailed effects for guns, cars, motorcycles, boats and aircraft. See the list below
- **Free when it should be:** there is no resistance in the weapon wheel, the pause menu's map or the petrol station's menu, nor while you look at a note or a sign with a gun in your hand. The minigame that starts a car keeps the game's own triggers, and so do scenes on foot in which the game has trigger effects of its own. One exception is a wrench: R2 is stiff at first, and clearly lighter with each of its five turns
- **Your launcher's triggers instead:** guns, cars, motorcycles, boats and aircraft can each be set to *unchanged*; they stay as they are without the mod, and the rest keeps the mod's effects. The first row of the Triggers page does that for all of them, or leaves both triggers free

### Trigger specials

A new installation has them at *normal*. After an update they are off until you turn them on: **Trigger specials: all**, on the Triggers page, sets them all to *off*, *light*, *normal* or *strong*. Each also has a row of its own, most of them under **More options**.

- **Weapons**
  - Pistols and semi-automatic rifles: a click where you have let R2 out far enough to fire again; from there the next pull is short
  - Automatic weapons: each round knocks R2 back, a machine gun R2 and L2 in turn, and a click ends the burst. A submachine gun has a short, springy pull, and its light bolt taps quickly against your finger
  - Shotguns: a heavy pull, and a kick that throws R2 all the way out. The pump goes back and forward in L2, and the next pull has its full resistance again as soon as you let R2 go. Each of two barrels has a pull of its own
  - Sniper rifles: a light pull up to a thin wall that breaks with the shot, then the bolt in L2, and R2 ready again with a click as it locks; a heartbeat in L2 while you look through a scope
  - Launchers: the heaviest pull, then a shove in both triggers; the grenade launcher thumps, the speargun snaps like a band
  - A hit that you take while you aim jerks L2: the barrel is knocked aside. If you like, the barrel climbs too (off by default, not set by *all*): a burst pushes L2 back harder with each round and settles as you stop, a single shot gives it one short push
  - End of a magazine: the pull gets lighter over the last rounds, R2 is loose after the last one, and the first pull after a reload is heavier
  - Silencer: softer shots
  - Hits: L2 ticks when your shot hits somebody
  - Flashbang: no walls for a second, and both triggers tremble
  - Reloading: the magazine clicks on L2 and the bolt on R2 (off by default, not set by *all*; it needs Haptic feedback)
  - **Focus on L2** (off by default, not set by *all*): L2 gets a second stage behind a wall, whose place and strength you choose. Up to the wall you aim, push through it for Focus, ease L2 and Focus ends while the gun stays up. The less Focus is left, the harder L2 pushes back. The jerks and the climbing of the barrel rest while this is on
- **Cars and motorcycles**
  - Edge of the grip: L2 gets firmer where the wheels begin to lock, and R2 has a wall where they begin to spin; on a motorcycle only R2
  - Kerbs, potholes and a flat tyre
  - Trucks and buses: air brakes
  - Motorcycles: wheelies, and the uneven idling of choppers
- **Boats:** R2 gives way as the boat gets on top of its own wave, and falls into nothing in a jump; a bang in both triggers as it lands, weaker with each further jump in a row; the gear from ahead to astern; stiff levers when you run aground
- **Helicopters:** the rotor as it comes up to speed and the take-off, the shake into forward flight, the cushion of air and each skid, being shot down
- **Planes:** the joints of the runway, touchdown and landing gear, the stick shaker, an engine that needs time, an R2 that gets heavier the harder you turn or pull out of a dive, and the air on L2, stiffer the faster you dive

### Light bar

On from the start. The first row of its page sets all of it: *on* (the effects below), *launcher's* (the mod leaves the bar to your launcher and to other mods) or *off* (always dark). **Effects shown**, below it, is *all*, or fewer of them, as the presets have it: *minimal*, *action* or *driver*.

- **Engine speed** in cars and on motorcycles: a dim yellow at low revs, then orange, turning red near the redline, and a shift light there while there is a gear to shift up to (steady in an electric car, which has none); or only one of the two
- **Start, gears, brakes:** as the engine starts, a gauge check: the bar runs through its colours to the redline and back. It goes dark for an instant with each gear change on the gas, and gets darker the harder you brake; while the ABS works it flashes. While you stand with the handbrake pulled it is yellow
- **A car that sinks:** once the water has stopped its engine with you at the wheel, the colour of the engine speed turns into that of the water, flickers twice and goes out, until you are out of the car
- **Fuel** on the five small lights under the touchpad (work in progress, off by default): one for each fifth of the tank, going out from right to left; under 10% the last one blinks. At the pump they fill up one by one. If you like, they are only shown as you get in and when there is little left
- **Police chase:** red and blue in turn: a few quick ones as it begins, then slower, and much slower while they have lost you: the further you are from the middle of the area they search, the slower and the darker. **Your own siren** shows the same two colours, for a moment or for as long as it is on
- **A car the police know:** a short warning in their two colours as you get into a car that they would recognize
- **Wanted stars** on the five small lights, from the right as in the game: with six, the middle one blinks; all blink slowly while the police have lost you. While a crime is only reported they show its stars too, bright in the inner circle on the map and dim in the outer one
- **Low health:** red, beating like a heart, under 20% (or 30, or 40): the less health you have, the faster. It gets dimmer a few seconds after the last hit, and in a vehicle it stops as soon as you recover; green for a moment as you are healed to half, and four last heartbeats as you die, each fainter and later
- **Adrenaline, joint and cocaine:** yellow for as long as they work (for a joint that is 30 seconds, as the game does not tell); before that lime while you smoke, white while you take cocaine
- **Focus:** purple while it is on, darker the less of it is left. The flashes for your hits last longer in slow motion
- **Jason and Lucia:** sky blue or magenta for a moment when you switch to one of them, load a game or come back after dying; **Keep the colour** lets it stay while nothing else is shown
- **Holding hands:** while Jason and Lucia hold hands, the bar beats like a slow, soft heart, in his colour and in hers in turn, the two set for switching to them
- **Hit markers:** a yellow flash when someone you shot can no longer fight but lives, a red one when you kill someone, as the marks at the game's crosshair
- **Criminal profile:** a flash when Jason's or Lucia's profile moves, and three slow ones when it becomes another one, in the colour of that profile; *Irredeemable* appears once and slowly goes out. Or, with **Up and down**, purple as it goes down and yellow as it goes up
- **Relationship:** when the two drift apart, a lilac light that slowly goes out; when they grow closer, a hot pink one that slowly lights up; three times for a whole level
- **Flashlight:** white while yours is on
- **Hazard lights:** amber in time with them, only while the vehicle stands still
- **Flashbang:** white at once, then it fades back
- **Stun gun:** arcs in ice blue while one has you
- **Metal detector:** while you aim it, the bar is off and shows the detector's lamp: red, or green with each tone
- **Underwater:** cyan, or another blue, while you dive: bluer and then darker the deeper you are. In your last 15 seconds of air it dims and flashes light blue, faster and faster, and red once there is none left
- **Lightning:** when lightning lights up the clouds on your screen, the bar flashes with it and fades as it fades. The mod reads from the game where each flash is, how bright it is and where you are looking: a near one is bright, a far one is fainter, and one behind your back is not shown
- **Loading:** while the game loads, one light runs over the five small ones
- **Nothing to show:** the bar is dark, or in a colour you choose, or in your launcher's
- **Off until you choose them:** the bar blinks at full gas or brake; in boats, planes and helicopters it shows the engine speed, how fast you go or how far you pull, or, in the air, a red beacon

You choose the brightness, which effect comes first, and one of 26 colours, one of four that you mix yourself, or none, for nearly every effect. You mix one by its hue, saturation and brightness, or with a finger that slides over the touchpad. While you do, or select any other colour in the menu, the bar shows it live. However many effects come together, the bar does not flash more than three times a second. There is one exception, which you have to choose: with **Metal detector lamp** (Light bar > Flashlight, fire, water, weather) at *as its lamp* the bar follows that lamp, up to seven flashes a second near a find. Leave it at *no fast flashes* if you are sensitive to flashing light. Only the lights' colour is changed, never where DualSense PS5 or DualSense+ has the light bar.

### Overlay menu

- For keyboard and controller. **L1** and **R1**, or **Q** and **E**, go from one section to the next, and the line at the bottom shows the buttons of what you use: PlayStation, Xbox, Nintendo or the keyboard
- A star marks what is new since your last version. An option that depends on another one is right below it and appears with it. If the other one is on another page, it is dimmed until that is on, and tells you which
- Each page shows its main options first. Where there are more, they are behind its last row, **More options**, in groups with headings. That row says what is in there, and how many of them you have changed
- Options that do not go together say so: one of them turns the other off, or rests while the other is on
- **Profiles** (Settings > Presets > Profiles): save all your settings under a name, load them again, copy or share the files
- On the pages of the gas and the brake a graph shows how hard the trigger pushes back along its way, and how far you pull it
- It looks like neon signs on a wall at night, another one for each section, and the tube beside them shines in the colour that your light bar has at that moment. Its font (round, poster or art deco), size, position and background can be set, and its pictures can be turned off (Settings > Look). The fonts have the Latin letters and need ViceHook 0.15 or newer
- **Touchpad swipes** (Settings > Touchpad): one finger up, down, left or right over the touchpad presses what you choose for it: any button, several together (switching character and Focus are ready to pick), a key of the keyboard, or my mod Berserk: berserk on or off, or its next or previous fire rate. Leave the finger there and the button stays held. With haptic feedback on, a swipe is felt as soon as it counts: it runs from hand to hand in its direction and ends in a click. All four are off by default. Buttons need a launcher that reads the DualSense by itself (if yours does not, the menu says so); keys work with every one
- **Your phone under your finger** (Settings > Touchpad, off by default): while you look at your phone, the selection follows your finger in all directions, without lifting it, and goes on by itself at the edge of the touchpad. Press the touchpad to choose, or press it at its left edge to go back; a tap and a slide from the left edge do the same. With haptic feedback on you feel each entry, and nothing once a list has ended. It needs a launcher that reads the DualSense by itself
- **The large map under your finger** (Settings > Touchpad, off by default): one finger on the touchpad moves the cursor like a mouse, slow, medium or fast, and you feel each tick of the map. Two fingers zoom, and after a quick flick the map glides on. It needs haptic feedback at "on" with the feel *clear*, and a launcher that reads the DualSense by itself
- **With my mod Berserk** in the game, its options are in this menu too, under Settings
- **Slow motion:** while the menu is open, the game goes on at 10% of its speed. You can also choose 25, 50 or 75%, or switch it off. Triangle (Y, or the key S) switches it on and off on every page of the menu
- **Update check:** a short notice in the game when a newer version is out (one request to GitHub at start-up; can be turned off)

The mod changes the triggers, and the light bar with the small lights under the touchpad unless you leave those to your launcher. The vibration it leaves alone unless you turn haptic feedback on. It never plays anything on the controller's speaker: while the haptics play, it keeps the speaker silent and the controller's volume in Windows up, and puts that back when the game ends. While a swipe is set, your launcher's own swipes do not work, and with the options for the phone and the large map they do not work there.

## Haptic feedback

The haptics play through the controller's own actuators. They need the USB cable; over Bluetooth the triggers and the light bar work, the haptics do not.

**Haptic feedback** is at *launcher's* by default: then this mod plays none, and your launcher's haptics or those of another mod stay as they are. To use this mod's:

1. **Set the vibration in the game's own menu to 0, and turn off the vibration and haptic feedback in your launcher.** Otherwise you feel everything twice. Leave your launcher's support for the DualSense itself on.
2. Open **Haptics** in the [native settings](#native-settings-in-vise) or the overlay and enable haptic feedback.
3. Look at **Feel**: it should be at *clear*. A new installation starts with that, an update keeps what you had. Most of the effects below are only there with *clear*.
4. Choose a **Preset** (Settings > Presets), or set each strength yourself. A preset also sets **Feel** to *clear*.

The mod plays the game's own haptics and, with *clear*, adds effects of its own or puts them in the place of the game's. They are mostly short, separate contacts; nothing hums all the time unless you turn that on. They begin in the game's start menu, before your save is loaded.

Some things are felt just as you hear them, for as long as the sound lasts: collisions, the water around your feet and at the hull of a boat, the wires as you hot-wire a car, the freewheel of a bicycle.

### Settings for all of it

- **Strength** of all of it, 5 to 200%, and one for nearly every kind of effect, from off to 300%, in steps of 5%
- **Feel:** *clear*, or one of the older ones: *soft*, *smooth*, *detailed*, *raw*
- **Straight to the controller** (on by default): goes around Windows' mixer, so that the haptics come sooner. Meanwhile no other sound can play on the controller. When something else needs it, for example headphones connected to it, the mixer is used by itself, and the menu tells you why
- **Priority:** what matters more is felt and the rest gives way, in an order you can change
- **Balance** (on by default): the more happens within a few seconds, the more the small things step back: steps, clicks, the road, the weather. Blows, shots and crashes keep their full strength and stand out. While little happens, you feel all of it

### Effects

At 100% by default, unless it says *off by default*.

- **Weapons and fights**
  - **Gunshots:** one strength for all guns and, if you like, one for each kind on top (**More options**, off by default): pistols, revolvers, submachine guns, rifles, machine guns, shotguns, sniper rifles, launchers
  - **Recoil in the grips:** each shot is a blow in both hands, heavier for a bigger gun, and then the metal of that gun rings in them, with its own sound. *Style* sets how it feels: *A* is dry and hard, quick knocks and the ring of metal; *B* is deeper, one round thump with more bass (the default); *C* is the deepest and strongest, the same thump, longer and heavier. You feel a shot as you choose. *Punch* sets how much rings on after the blow. The strength of the gunshots and those of the kinds apply to it as well. After an update from 0.3.0 it is off until you turn it on
  - Weapon handling: as you reload, one light click for the magazine or shell that goes in and one for the bolt, the slide or the cylinder, exactly with their sound and in its rhythm; as light, the bolt or the slide that you work as you draw a gun or check its chamber, back in your left hand and forward in your right one; nothing as you put a gun away; after a shot the pump of a shotgun in your left hand or the bolt of a sniper rifle in your right one, back and forward
  - Throwing, the flashlight's switch
  - Explosions, where they can hurt you: up to about 17 metres away, or, with **Explosions: distance**, from anywhere; a flashbang: silence, a ringing, and then all else comes back, weak and dull at first
  - Your blows: a punch or a kick is one short, heavy blow on the side that strikes, hard on a head, dull on a body or a punching bag; a weapon is felt by what it is and what it hits: a steel pipe rings, a machete cuts and is pulled out again
  - Hits you take, from the side they came from: a bullet is a push with a crack, as strong as the gun: hard on armour, dull on a leg, sharp on the head. A fist or a foot is a dull blow. A stun gun jolts, and your own one crackles as you fire it
  - A slow, soft heartbeat while Focus is on, and a click for each step as you zoom a scope
  - Low health while you aim: your heart in the left hand, in step with the light bar, and a right hand that trembles now and then
  - One strong heartbeat as an adrenaline shot or cocaine begins to work, and a weak one as it wears off; and the last ones as you die
- **Vehicles**
  - Road and suspension: bumps, kerbs and potholes; rumble strips, joints, reflectors and puddles under the wheel that meets them; the metal deck of a bridge; rails as you cross them and each sleeper as you drive along the track; gravel, grass or sand for as long as you roll over it (off by default)
  - **Repeats get weaker** (on by default): of raised reflectors, joints, rails and other small knocks in a row, three are felt as they are, then each one a little less, each kind for itself, but none of them ever goes silent; after a few seconds without them they are back. So it is with skids, and with the waves and jumps of a boat. Potholes, kerbs and speed bumps always keep their full strength
  - The tyres as you turn them at a standstill, by the ground they stand on
  - Collisions: a blow as hard as the impact, from the front, the back, a side or below, together with the crash you hear; posts and cones that you mow down; the leaves of a field of tall plants; scraping along a wall, a rail or another car for as long as it lasts
  - Drifts, from an angle you choose (3 to 30 degrees), and locked wheels: a short scrape as the tyres let go, and nothing after it. With **Drift: length** at *long* you feel the tyres scrape for as long as the car slides sideways, the harder the wider the angle; the ABS; flat tyres, bare rims and the bang of a tyre that bursts
  - Engines: the start, the revs while you hold the handbrake or the brake and give it gas, its idle while you stand with the camera right behind the exhaust pipe, the bangs of the exhaust as they sound, the nitro as it sounds (a blast, then the flame), the handbrake while you stand (or always); refuelling, where the fuel sounds higher the fuller the tank is; off by default: its roar as it sounds right before a gear change or at the limiter, and the jerks of a damaged engine as it coughs
  - The wind of vehicles that pass yours closely, of a lorry or a bus from further away, also while your car stands; posts and walls that you drive past closely
  - Bicycle: the bell with each press of L3, and each click of the freewheel while you coast, fewer and fewer as you slow down
- **Vehicles: doors and switches**
  - Doors, boot and bonnet, windows and a convertible's roof; a boot that you force open; on foot, the doors of buildings, one that you kick in, and the button of a shutter; your clothes and the seat as you get in and out (off by default)
  - Front lights, indicators and hazard lights, with the tick of their relay; the radio that you switch with the D-pad
  - Tuning shop: each part as it goes on or comes off
- **On foot**
  - Steps on level ground, left and right, each with its own strength for walking, a fast walk and running (off by default)
  - Steps on stairs and in puddles, and water up to your knees or your waist that you wade through, as it splashes. Snow crunches as you land in it, as with my mod [Dynamic Weather & Seasons](https://github.com/kGierek/dynamic-weather-seasons); your steps in it are an option
  - Sharp turns at a run, and stones, sand or snow giving way as you slide down a slope
  - Tall grass and bushes, as you hurry through them in a crouch
  - Jumps, climbing with hands and feet, out of the water onto a boat too, landings and falling over; a ladder or something else of that size that you knock over
  - Vehicles that pass right beside you: cars and motorcycles within about 1.5 m, heavy ones a little further away; and the axles of a train, as far as the edge of the platform
- **Hands and activities**
  - Things in your hands: a bag of chips, a bottle or a can as you open it and as it lands in a bin, each bite into an apple, and nothing else of food and drinks; the door of a fridge or a cupboard as it falls shut, pills, a vial, a tattoo needle, a fuel nozzle, switches, locks, an alarm that you switch off, cash, and the drawer of a cash register
  - Starting a vehicle without its key: each spark of the two wires in the hand that holds the wire
  - The lighter, for a cigarette, a joint or a molotov: its wheel, then the ignition; and the butt as you flick it away
  - Binoculars and your phone's camera: a click for each step of the zoom, and one as you take a picture
  - Metal detector: a soft pulse with each tone, faster the closer the find
  - Holding hands: a click as the hands meet
  - Animals: a cat purrs while you pet it and once while it eats from your hand, where you feel its licks too; pats and rubs on a dog
  - Gym: weights that come down or are put away, a light step on the treadmill, the pedals of the bike
  - Fishing: the rod as you unfold and fold it, the cast, the bite, the clicks of the reel, the fish's pull, and the splash as you throw it back
- **Weather, water and air**
  - Rain as single drops and snow as single flakes, on you, in an open car and on a motorcycle; rain on the roof of a car always, until you drive off, or never. On foot while you stand, and while you walk if you look up; both can be changed
  - Thunder (off by default): the sharp claps, not the ones that roll
  - Swimming, the paddle of a kayak, a boat's hull as it drops back onto the water after a jump, now and then a wave that rushes along it, and the water in a sharp turn; the parachute with the jerk as it catches the air
- **Phone and the rest**
  - Your phone vibrates in the rhythm of its ringtone, also as you choose one on the phone; a message is two dry clicks, with the two notes of its tone
  - One crisp click, exactly with its sound, for each step in your phone, in the weapon wheel and in menus, and for each tick of the large map as you zoom, move, turn or tilt it
  - Cutscenes (experimental, hardly tested yet): a short click for what is touched, set down or shut
  - Clubs: a pulse for each beat of the bass, stronger near the loudspeakers and on their side
  - **Classic rumble** (off by default): the game's old buzz, as on any controller with two motors, played under the haptics

## Install

You need one of these two, already working in your game: **ViceHook** (https://github.com/0x000NULL/vicehook) or **VISE** (https://github.com/letilav0/VISE). The mod is the same file for both. If there is a `plugins` folder with `vise-menu.asi` in it, you use VISE.

1. Close the game and unpack the zip.
2. Copy `EnhancedTriggers.asi` into the folder of your loader:
   - **VISE:** the `plugins` folder that has `vise-menu.asi` in it. It is next to the game's exe, or in your launcher's folder.
   - **ViceHook:** the folder that has `ViceHook.dll` in it, usually called `mods`.
3. Connect your DualSense, by USB or Bluetooth.
4. Start the game and load your save.
5. With VISE, open [Enhanced DualSense from Pause](#native-settings-in-vise). With standalone ViceHook or the optional overlay, press **F3** or hold **R1** and press **D-pad Down**. The overlay shows the connected controller at the bottom left.

### Good to know

- Copy the file to **one** place only, never to both folders.
- The native page leaves F3 and R1 + D-pad Down free for other mods such as gVIro Aim. If you enable the overlay, you can change its shortcuts under **Controls**.
- Your launcher's own DualSense trigger option can stay on or off. The mod replaces its effects.
- An old ViceHook works too, but before 0.10.0 some effects are missing or only partly there: the click of a photo and of an opened safe, the metal detector, fishing, the tuning shop, and lights and radios that you switch. `EnhancedTriggers.log` says so.

### Update

1. Close the game.
2. Replace the old `EnhancedTriggers.asi` with the new one. The file has the same name as before.
3. Leave `EnhancedTriggers.ini` where it is: your settings are in it.

After an update from 0.3.0 the menu asks once whether to use the new defaults. Your own settings are saved as a profile first, so you can go back to them. If you keep yours, some new effects are off until you turn them on: the trigger specials, the recoil in the grips, the pedals that rest while you hold them, the strokes of the bicycle and the kayak, and the air in inflatables. New and changed options (and their pages) are marked in the menu until you look at them; a changed one tells you its new default.

### Remove

1. Close the game.
2. Delete `EnhancedTriggers.asi`, `EnhancedTriggers.ini`, `EnhancedTriggers.log` and, if there is one, the folder `EnhancedTriggers profiles`. Your saves are not touched.

## What has been tested

1.0 in the game, with a DualSense Edge over USB: with ViceHook 0.36 and with VISE, also in launchers that run the game's own program (native builds). Not every effect was tried with each of them, and the haptics in cutscenes have hardly been tested. Bluetooth was tried with earlier versions only. Reports are welcome.

## Settings

The menu saves to `EnhancedTriggers.ini`, next to the mod. The overlay’s Settings section offers a few keys and pad
combinations. For any other, close the game and edit `menu_key` and `menu_pad`; the names are listed at the top of the file, and so is what a swipe can be set to.

The menu's pictures are kept in the folder `EnhancedTriggers` of Windows' temporary files (`%TEMP%`), a few MB at most.

**Update check:** on start the mod asks GitHub once (one HTTPS request to api.github.com, with the mod's version in its User-Agent) whether a newer version is out, and if so shows a short notice in the game. Nothing is downloaded or installed. Turn it off in **General** on the native page, in **Settings** on the overlay, or with `check_updates = off` in `EnhancedTriggers.ini`.

## If you feel nothing

- The bottom left of the overlay shows your controller and how it is connected. If it says that no DualSense was found, turn on your launcher's DualSense options, or unplug the controller and plug it in again.
- Close Steam Input, DS4Windows and DSX. They can hide the controller or set the triggers themselves.
- If another mod or your launcher also drives the triggers, turn its adaptive triggers off. Its vibration and haptics can stay on only while this mod's Haptic feedback is at *launcher's*.
- If you feel things twice, set the vibration in the game's menu to 0 and turn off the vibration and haptic feedback in your launcher.
- Haptic feedback needs the USB cable, and the DualSense has to be among Windows' sound outputs with four channels. The overlay's Haptics page tells you what is missing.
- If only a few haptic effects are felt, set **Feel** to *clear* on the same page.
- If the menu does not open either, look into `EnhancedTriggers.log` next to the mod. When there is no ViceHook that the mod can use, the log says so a minute after the start of the game. If there is no log, the mod has not been loaded.

## Translations

The menu is in English for now, because many of its texts are new. The translations of earlier versions are kept, one text file for each
language in `src/lang`, and come back once they are complete. Corrections are welcome as an issue or a pull request.

## Reporting bugs

Open an issue and attach `EnhancedTriggers.log` and `EnhancedTriggers.ini` from the folder the mod is in (`mods`, or `plugins` with VISE).
Copy the log **before starting the game again**: each start overwrites it.

## Credits

- **lagman** (kGierek): idea, design, testing, this mod
- **VIctory-xmem** (PR #273): the PS5 trigger effects and their encoding, which this mod builds on
- **VODKA** project: the game addresses this mod uses
- **mitschud** (VODKA pull request #3695): how to read the car's gear, and the timing of the gear-change effect in the trigger
- **ViceHook** and **ViceMenu** (Ethan Aldrich): the plugin loader and the vehicle list
- **YFTX04** ([YF04 fork](https://github.com/YFTX04/enhanced-triggers_zh-CN)): reading the engine's revolutions, for the rev limiter and the light bar; the K17 as an automatic pistol, and which weapons fire on and how fast; the ideas of an ABS pedal, of the brake's longer free travel, of the game's own gas trigger as a choice and of a buzz at each weapon's own pace
- **Kerosene** (ACDevkit): the engine's component chain those revolutions are read from, how fast the wheels turn, and how the game keeps the criminal profile and the relationship
- **VISE**: its notes on the game's vehicles and police, where the wheels and the stars of a reported crime were found
- **Linux** (hid-playstation, Sony): where the fingers are in the DualSense's reports

The haptic feedback is written from scratch, without code from other haptics mods. The idea of playing the game's own PS5 haptics on the
controller came from **VIctory-xmem** (PR #273, k-qno1) and VODKA pull request #3451.

Based on my trigger effects from VODKA pull request
[#2443](https://github.com/skuza-oss/vodka/pull/2443), rebuilt as a ViceHook plugin.

Source code: https://github.com/kGierek/enhanced-triggers

GPL-3.0-or-later, see `LICENSE`. Other licences: `THIRD-PARTY.txt`.
