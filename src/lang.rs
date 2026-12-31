//! The languages of the menu. The texts in the code are English and serve as the keys of `lang/*.txt` (`English =
//! translation`, with `|` for a line break). A text without a translation is shown in English. The ini and the log are
//! always in English.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The codes of the languages in the ini, "auto" first, in the order of the choices of `menu_language`.
pub(crate) const CODES: &[&str] =
    &["auto", "en", "es", "pt-BR", "fr", "de", "it", "pl", "cs", "hu", "uk", "ru", "tr", "ar", "zh-CN", "ja", "ko", "hi"];
/// The languages' own names, for the menu.
const NAMES: [&str; 18] = [
    "auto", "English", "Español", "Português (Brasil)", "Français", "Deutsch", "Italiano", "Polski", "Čeština", "Magyar", "Українська",
    "Русский", "Türkçe", "العربية", "简体中文", "日本語", "한국어", "हिन्दी",
];
/// The translation files, starting with "es".
const TEXTS: [&str; 16] = [
    include_str!("lang/es.txt"),
    include_str!("lang/pt-BR.txt"),
    include_str!("lang/fr.txt"),
    include_str!("lang/de.txt"),
    include_str!("lang/it.txt"),
    include_str!("lang/pl.txt"),
    include_str!("lang/cs.txt"),
    include_str!("lang/hu.txt"),
    include_str!("lang/uk.txt"),
    include_str!("lang/ru.txt"),
    include_str!("lang/tr.txt"),
    include_str!("lang/ar.txt"),
    include_str!("lang/zh-CN.txt"),
    include_str!("lang/ja.txt"),
    include_str!("lang/ko.txt"),
    include_str!("lang/hi.txt"),
];
const EN: usize = 1;
/// Whether the menu is in English whatever `menu_language` says, and does not offer the choice. As long as many texts have no
/// translation, any other language would be a mixture of two. The value in the ini is kept. The tests still cover all languages.
const ENGLISH_ONLY: bool = !cfg!(test);

/// The display language of Windows, as an index into [`CODES`].
fn of_windows() -> usize {
    #[cfg(test)]
    return EN;
    #[cfg(not(test))]
    {
        static FOUND: OnceLock<usize> = OnceLock::new();
        // SAFETY: a query without arguments.
        *FOUND.get_or_init(|| from_id(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() }))
    }
}

/// The language that belongs to the primary language of a Windows language id.
fn from_id(id: u16) -> usize {
    let code = match id & 0x3FF {
        0x0A => "es",
        0x16 => "pt-BR",
        0x0C => "fr",
        0x07 => "de",
        0x10 => "it",
        0x15 => "pl",
        0x05 => "cs",
        0x0E => "hu",
        0x22 => "uk",
        0x19 => "ru",
        0x1F => "tr",
        0x01 => "ar",
        0x04 => "zh-CN",
        0x11 => "ja",
        0x12 => "ko",
        0x39 => "hi",
        _ => "en",
    };
    CODES.iter().position(|&c| c == code).unwrap_or(EN)
}

/// The current language, as an index into [`CODES`]; never "auto".
fn now() -> usize {
    if ENGLISH_ONLY {
        return EN;
    }
    match usize::from(crate::settings::value(crate::settings::LANGUAGE)) {
        0 => of_windows(),
        n => n.min(CODES.len() - 1),
    }
}

/// Whether the current language is written with Latin letters.
pub(crate) fn latin() -> bool {
    !["ar", "hi", "ja", "ko", "ru", "uk", "zh-CN"].contains(&CODES[now()])
}

/// Whether the current language is written from right to left.
pub(crate) fn rtl() -> bool {
    CODES[now()] == "ar"
}

fn table(lang: usize) -> Option<&'static HashMap<&'static str, &'static str>> {
    static TABLES: [OnceLock<HashMap<&'static str, &'static str>>; TEXTS.len()] = [const { OnceLock::new() }; TEXTS.len()];
    let i = lang.checked_sub(EN + 1)?;
    Some(TABLES.get(i)?.get_or_init(|| TEXTS[i].lines().filter_map(|l| l.split_once(" = ")).collect()))
}

#[cfg(test)]
pub(crate) static MISSING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Whether `text` has a translation, or is listed as not translated yet.
#[cfg(test)]
pub(crate) fn has(text: &str) -> bool {
    LATER.contains(&text) || table(EN + 1).unwrap().contains_key(text)
}

pub(crate) fn tr(text: &str) -> &str {
    #[cfg(test)]
    if table(now()).is_some_and(|t| !t.contains_key(text)) {
        MISSING.lock().unwrap().push(text.to_owned());
    }
    table(now()).and_then(|t| t.get(text).copied()).unwrap_or(text)
}

/// [`tr`] of a strength, "strength: " before it.
pub(crate) fn strength(text: &str) -> String {
    tr(text).trim_start_matches("strength: ").to_owned()
}

/// [`tr`] of a text with `{}` in it, filled in order.
pub(crate) fn fill(text: &str, with: &[&str]) -> String {
    let mut out = String::new();
    let mut with = with.iter();
    for (i, part) in tr(text).split("{}").enumerate() {
        if i > 0 {
            out.push_str(with.next().copied().unwrap_or_default());
        }
        out.push_str(part);
    }
    out
}

/// A letter in upper case, by the rules of the menu's language.
pub(crate) fn upper(letter: char) -> String {
    if letter == 'i' && CODES[now()] == "tr" { "İ".to_owned() } else { letter.to_uppercase().collect() }
}

/// The name of choice `v` of the language itself.
pub(crate) fn name(v: u8) -> String {
    match usize::from(v) {
        0 => format!("{} ({})", tr("auto"), NAMES[of_windows()]),
        n => NAMES[n.min(NAMES.len() - 1)].to_owned(),
    }
}

/// Approximate width of `text`, in units of its height; rather too large than too small.
pub(crate) fn width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{D7FF}' | '\u{F900}'..='\u{FFEF}' | '\u{1F000}'..='\u{3FFFF}' => 1.0,
            'i' | 'j' | 'l' | 'ı' | 'І' | 'і' | 'ї' | 'I' | 'İ' | ' ' | '.' | ',' | ':' | ';' | '|' | '!' | '\'' | '(' | ')' | '-' | '/' | 'f' | 't' | 'r' => 0.325,
            'm' | 'w' | 'M' | 'W' | '%' | 'ш' | 'щ' | 'ж' | 'ю' | 'ы' | 'Ш' | 'Щ' | 'Ж' | 'Ю' | 'М' | 'м' | 'ф' => 0.87,
            c if c.is_uppercase() => 0.71,
            _ => 0.59,
        })
        .sum()
}

/// Texts that are available in English only so far.
#[cfg(test)]
pub(crate) const LATER: &[&str] = &[
    "The bar pulses like a heart while your health is below this: the lower it is, the faster. In a vehicle it stops as soon as you recover.",
    "The pink heart: Jason and Lucia grow closer. The colour slowly lights up. Up a whole level: three times. Off: nothing is shown.",
    "The broken heart: Jason and Lucia drift apart. The colour goes out slowly. Down a whole level: three times. Off: nothing is shown.",
    "very hard",
    // Colours.
    "coral", "amber", "lemon", "turquoise", "royal blue", "indigo", "hot pink", "crimson", "warm white", "ice blue", "slate",
    "custom 1", "custom 2", "custom 3", "custom 4",
    "Own colours", "Custom 1 to custom 4, the last ones of every list of colours. The bar shows them live.",
    "Own colour", "The one that the rows below change.", "Hue", "0 is red, 120 is green, 240 is blue.",
    "Saturation", "100% is the pure colour, 0% is white.", "How bright it is. For a dark bar there is \"off\".",
    "Hold hands: light bar", "Two hearts beat softly while they hold hands: one in Jason's colour, then one in Lucia's, as set for \"Switch to\". Whatever else the bar has to show comes first.", "Hold hands: brightness",
    "Classic rumble", "The game's old buzz, as on any controller with two motors, played under the haptics. Off: haptics only.",
    "Only with this feel of the haptics: {}", "Does nothing until the first row of the previous page is set to: {}",
    "Berserk", "The options of the mod Berserk.", "Clear is recommended: single, crisp contacts instead of a hum, and most effects of this mod are only there with it. The others are the older ones, from the softest to the game's own.", "clear",
    "Playing in place of your launcher's own.", "Playing, straight to the controller.",
    "Playing, but a little late: headphones are connected to the controller.", "Playing, but a little late: the controller is Windows' default sound output.",
    "Playing, but a little late: other sound uses the controller.",
    "Straight to the controller", "Bypasses the Windows mixer, so that all haptics are felt sooner. No other sound, voice chat included, can play on the controller meanwhile; with headphones connected to it, the mixer is used automatically.",
    "The rest of a fight: the swing of an arm, a grab, clothes, and the wind in a free fall. What you hit and what hits you have their own options.",
    "Bumping into things", "A faint knock as your body hits a person, a wall or a thing. Work in progress. Off: nothing at all.",
    "Engine: camera at the exhaust", "The engine as it idles, while you stand and the camera is right behind the exhaust pipe, low above the ground. The closer it is, the stronger.",
    // Names of pages, and the help texts of the rows that open them.
    "Haptics", "On foot", "Weapons and fights", "Vehicles", "Hands and activities", "Weather, water and air", "Phone and the rest",
    "What you hold or use, holding hands, animals, gym, fishing.",
    "Each step you take on level ground, left and right.", "Each step of a fast walk on level ground, left and right.", "Each step as you run on level ground, left and right.",
    "Steps: stairs", "Each step up or down a staircase: up on the edge of the stair, down with your weight. Whatever is set for level ground.",
    "Slides and sharp turns", "The ground under your outer shoe as you turn sharply at a run, and stones, sand or snow giving way as you slide down a slope.",
    "Ground under the wheels", "All the time as you roll: gravel, grass, sand, planks or snow under each front wheel, and a street's murmur. Bumps and kerbs do not need it.",
    "Drifts and skids", "The moment your tyres let go, in a drift or with locked wheels. For more than that moment, set the row below to long.",
    "ABS", "The brakes' own pulse while the ABS works, in one hand after the other.",
    "Damaged engine: jerks", "Each cough of a damaged engine jerks the car, in time with R2. It needs \"Damaged engine: R2 coughs\".",
    "Engine: felt up to", "You feel the engine of a car, a truck or a motorcycle as you rev it while you hold the handbrake or the brake. Faster than this, that is gone. Its start and the bangs of its exhaust stay.",
    "2 km/h", "4 km/h", "6 km/h", "8 km/h", "10 km/h", "15 km/h", "20 km/h", "30 km/h", "50 km/h",
    "Gear changes", "The gearbox as you hear it: one dry knock in your right hand. In a boat one dull knock as you go ahead or astern.",
    "Engine under load", "The engine's strokes as you step on the gas. They fade as it only runs on.",
    "Swimming, wading, your steps in puddles, and the paddle of a kayak.",
    "Boats: waves", "The water along the hull of a boat or a jet ski, nearly all the time as you go.",
    "Boats: jumps, sharp turns", "One slam as the hull drops back onto the water. In a turn with the handbrake the water rushes up as the stern breaks away, and along the hull while it slides.",
    "Air runs out", "Under water the bar dims in your last 15 seconds of air and flashes light blue, faster and faster. Red: there is none left.",
    "Boats: single waves", "Now and then the water of a wave rushes along the hull. The bigger the wave, the stronger, and the sooner the next. Calm water: nothing.",
    "Jason's boat: deck lights", "In the dark, blue lamps light up on the deck of Jason's own boat: the bar shines in their blue instead of the default colour.",
    "Others flash their headlights", "Drivers in front of you flash at you: the bar flashes warm white with their headlights. The nearer they are, the brighter. On foot: those who face you.", "on foot only", "vehicles only",
    // Trigger effects.
    "By weapon: pistols, rifles and shotguns each feel different. At the shot: that too, and R2 gives way just as the gun fires. Unchanged: as the game has it.",
    "The shaking of R2 while an automatic weapon fires. A kick per shot: one push for each round, of single shots too.",
    "By weapon: heavier weapons are felt earlier in the pull. Into the sights: L2 gives way once as you bring a heavier one up, the stock clicks against your shoulder, and L2 is free while you aim.",
    "by car", "By car: sports cars, old ones, trucks and electric ones each have their own. From half: the first half of R2 free. Feather: half of light. Pulling away: only until the car is moving fast. Unchanged: as the game has it (requested by YFTX04).",
    "By car: sports cars, old ones, trucks and electric ones each have their own. All grow the further you press, like a real brake. Feather: about half of light.",
    "by motorcycle", "By motorcycle: choppers, sports motorcycles and scooters each have their own. All grow the further you press, like a real brake. Feather: about half of light.",
    "How far L2 moves before the brake pushes back. 50%: the first half free. Vehicles with a brake of their own keep theirs.",
    "Trucks, buses, construction, fire and army vehicles brake heavier on L2. Not with the brake by car: there they have their own.",
    "When you brake so hard that a wheel is about to lock, L2 pulses, as with ABS. On the brake: the pedal stays firm and knocks back.",
    "The spring of the throttle grip, jet skis too. By motorcycle: choppers, sports motorcycles and scooters each have their own. From half: the first half of R2 free. Feather: half of light. Unchanged: as the game has it (requested by YFTX04).",
    "Crash or explosion: L2 and R2 jolt",
    "A jolt in L2 and R2 as you crash, or as something blows up near you, on foot too: as hard as the game has it. Explosions need the haptic feedback.",
    "Reloading: L2 and R2 clicks",
    "The magazine clicks on L2 and the bolt on R2, just as the haptics have them; a shotgun's pump or a sniper rifle's bolt on L2 after the shot.",
    "Rod: pull and cast", "R2 is light as you pull the rod back, and is pushed back as you let go for the cast. L2 stays free.",
    "Weapon specials",
    "Pistols: slide and reset",
    "R2 gives way with the shot, kicks, and clicks where you have let it out far enough to fire again: from there the next pull is short. Semi-automatic rifles too. Strong: stiff until the gun fires.",
    "Shotguns: pump and barrels",
    "A long, heavy pull that gives way with the shot, a hard kick, and the pump goes back and forth in L2. With two barrels, each has a pull of its own. Strong: stiff until the gun fires.",
    "Sniper rifles: glass and bolt",
    "A light pull up to a thin wall where your finger rests, and that breaks with the shot. Then the bolt works in L2, and a tick says that the gun is ready. Strong: stiff until it fires.",
    "Heartbeat in the scope",
    "Your heart beats in L2 while you look through a scope: fast at first, then calmer and fainter until it is gone. A shot brings it back.",
    "Automatic weapons: every round",
    "R2 gives way with the first round and is knocked back by each, none like the one before; a machine gun hammers in R2 and L2 in turn. A click ends a burst. Strong: stiff until the gun fires.",
    "Launchers: shove and rumble",
    "The longest, heaviest pull; for a moment nothing, then a shove in R2 and L2 that rumbles away. A grenade launcher thumps, and the speargun is a band that snaps.",
    "End of a magazine",
    "Over the last rounds the pull gets lighter and automatic fire rattles; with the last one the slide stays back and R2 is loose. The first pull after a reload is heavier. All guns but revolvers.",
    "Silencer: softer shots",
    "With a silencer a shot throws R2 back only half as hard, and what you feel most is the slide.",
    "Hits: felt in L2",
    "As you aim, L2 ticks when your shot hits somebody, harder the more it hurts, and beats twice as he falls; a shot to the head cracks. All guns but revolvers.",
    "Flashbang: weak hands",
    "For a second after one goes off near you L2 and R2 have no walls and tremble, fainter and fainter. Your own shots are felt as ever.",
    "Handbrake turn: L2 clicks",
    "Three quick clicks in L2 as you pull the handbrake while you drive. The lever in the grips has its own option: Haptics > Vehicles > Handbrake.",
    "at the shot",
    "a kick per shot",
    "into the sights",
    "feather",
    "feather, from half",
    "on the brake",
    "The click of its switch as it goes on, and a lower one as you switch it off or put it away. Nothing else of it is felt.",
    "Flashbang",
    "After the bang nothing at all for a moment. Then your ears ring over a few heartbeats, and all else comes back weak and dull before it is sharp again: the closer it was, the longer.",
    "Flashbang: colour",
    "The bar has this colour at once, and fades back while your ears ring. Off: nothing is shown.",
    "Ringtones and messages",
    "Your phone buzzes in the rhythm of its ringtone, also as you choose one on the phone. A message is two dry clicks, with the two notes of its tone.",
    "Throwing",
    "A flick as it leaves your hand, a knock where a knife sticks, a click as you pick it up. Glass that breaks near you, and what falls out of somebody's hand because of you.",
    "Exhaust bangs", "Dry cracks from behind as you let go of the gas or the gear changes.",
    "Engine start", "Crisp instead of a rumble: the starter grinds, and the engine catches with a dry kick. Off: just as the game has it.",
    "Passing vehicles: on foot", "The swish of a vehicle that drives by you: the closer and the faster, the stronger; the larger, the deeper and longer.",
    "Passing vehicles: in a standing car", "Fast and close ones, softly through your car. Engine off: only while your own engine is off.", "engine off",
    "Driving past closely", "The wind of another vehicle as it passes yours closely, on that side: the strongest if it comes towards you. A lorry or a bus is felt from further away. A post or a wall: a short one.",
    "Melee: fists and weapons",
    "A weapon, or somebody you ram into a car or a wall, pushes back in both hands. A fist or a kick is felt on its own side: a head is hard, a body dull, metal rings, wood is hollow, glass cracks.",
    "Tall grass and bushes",
    "The blades along your hands and legs as you hurry through it in a crouch, nothing at a slow pace. In a vehicle: bushes, and fields of tall plants.",
    "Cutscenes", "One short click for what happens in a cutscene, as you hear it: a bottle, a hand on a door, a blow, a shot.",
    "Music in clubs",
    "Its bass in both hands: one round push for each beat, longer for a long deep note, stronger near the loudspeakers and on their side. Nothing between the beats, and nothing of a car's radio.",
    "Near and far. With the feel \"clear\" only the sharp claps, as a dry crack, and nothing of those that roll.",
    "Lighter and cigarettes",
    "The wheel's scratch, the spark and the lid as your character lights a cigarette, a joint or a molotov, and the flick of the finger that throws the butt away.",
    "Heartbeat as you die", "Your character's last heartbeats in both hands: four pairs, each weaker, in step with the light bar's.",
    "Your character's last heartbeats, each pair fainter and later than the one before. Off: nothing is shown.",
    "Petting and feeding animals",
    "A cat purrs in both hands while you pet it. As it eats from your hand: its licks, and a purr between them. A dog: each pat and rub in the hand that does it, and its tail against your leg.",
    // Aircraft and boats (craft.rs).
    "Helicopter: rotor and take-off",
    "Each beat of the rotor as it comes up to speed. R2 gets heavier until the ground lets go, and is light again as you fly ahead.",
    "Helicopter: cushion and skids",
    "Just above the ground the air under the rotor pushes back in L2. Then a tap for each skid, as hard as you come down.",
    "Helicopter: into forward flight",
    "L2 and R2 shake for a moment as you go from hovering to flying ahead, as real helicopters do.",
    "Plane: stick shaker",
    "As in an airliner before it stalls: too slow with the nose too high, both rattle, closer and closer together. Nose down, and it is over.",
    "Setting off: R2 gives way",
    "R2 gets heavier as the bow comes up, and gives way as the boat gets on top of its own wave.",
    "Ahead and astern: the gear",
    "From ahead to astern L2 is stiff until the engine is slow enough, and gives way as the gear goes in; back again R2. Out of neutral both click.",
    "Helicopter: shot down",
    "The engine dies in the air: one hard knock, then R2 is slack and L2 stiff. Without the tail rotor they push back in turn as you spin.",
    "Plane: runway, touchdown, gear",
    "Each joint of the runway, the nose wheel in R2 and the main ones in L2, and nothing at all once you fly. Each knocks as it touches down, and the gear as it locks.",
    "Weight in tight turns and dives",
    "The harder you pull out of a dive or into a turn, the heavier R2 gets. Over the top of a loop it weighs nothing. In a plane L2 is the air: the faster you dive, the stiffer it gets.",
    "Plane: engine that needs time",
    "Press R2 faster than the engine speeds up and you meet a wall that moves away as it comes after you.",
    "Aground: stiff levers",
    "On a beach or a sandbank L2 and R2 are dead and hard until the boat floats again.",
    // Pedal effects (pedals.rs).
    "Edge of the grip: brake", "L2 gets firmer from where the wheels of this car begin to lock on this ground: just before it brakes hardest.",
    "Edge of the grip: gas", "R2 has a wall just where the wheels begin to spin, in this gear and on this ground. Where they never do there is none.",
    "Engine off: dead pedals", "R2 is empty, and L2 turns to stone after one push. As the engine catches, R2 knocks and is alive again.",
    "Trucks and buses: air brakes", "The air goes out of the brakes as you let go of L2: a short flutter that dies away.",
    "Engine off: dead throttle", "R2 is empty. As the engine catches, it knocks once and is alive again.",
    "Kerbs and potholes", "What the wheels hit goes through your fingers: the front ones in L2, then the rear ones in R2. Motorcycles too.",
    "Flat tyre", "It flops once for each turn of its wheel, a front one in L2, a rear one in R2. Motorcycles too.",
    "Wheelies: wheels up and down", "R2 is light while the front wheel is up, and L2 knocks as it comes down. R2 knocks as the rear wheel comes down.",
    "Choppers: engine idling", "Two uneven beats in R2 while a chopper stands and runs, and your finger rests on it.",
    "Recoil in the grips",
    "Each of your shots is a blow in both of your hands, heavier for a bigger gun, and the sound of your gun rings in them after it. With \"a kick per shot\" R2 kicks at the same moment. Off: the game's own shots.",
    "Recoil: a burst", "steady", "climbing",
    "Getting in and out: clothes and seat",
    "What you feel of your character on the way into a vehicle, over to the other seat and out again, and sitting down on a motorcycle. Off: only the doors.",
    "Rain and snow: felt while", "standing", "walking if you look up", "slowly walking too", "walking too", "jogging too",
    "Always while you stand. Walking if you look up: as you walk, only while the camera looks above the horizon. Always between your steps, never on one. Never while you run or fight.",
    "Rain and snow: only looking up", "a little up", "high up", "Drops and flakes are felt only while the camera looks above the horizon, or well above it. In a vehicle this makes no difference.",
    "Boot and bonnet", "A lid falls into its seal and locks. You feel it as you shut one, and softer as somebody beside you does.",
    "Windows and roof", "The switch of a window, and the pane as it lands. Of a convertible's roof the latches, the joints and the lid. Nothing in between.",
    "Scraping along", "The side of your car along a wall, a rail or another car: a dry, rough grinding in that hand for as long as they touch. Rougher with speed, sharper on metal.",
    "Binoculars, camera and scopes",
    "Two soft touches as you lift them to your eyes, a fine tick for each step of the zoom, a firm stop where it ends. The zoom of your phone's camera and of a gun's scope, too.",
    "Taking off, and each hand and foot that gets hold as you climb: a fence rattles, a ladder clanks, a wall is dull, wood is hollow.",
    "An impact as a weight comes down or is put away: a bar and its plates, a machine's stack, a kettlebell. Nothing while it is lifted or held. A light step on the treadmill, a soft push for each pedal on the bike. Off: just as the game has it.",
    "Metal detector", "A soft, low pulse with each tone while you search: the closer the find, the faster. The older feels play the game's own pulse, at a lower level.",
    "Metal detector lamp", "as its lamp", "no fast flashes",
    "While you aim it the bar is off and shows its lamp: red, or green with each tone. No fast flashes: fewer than 3 a second. As its lamp: up to 7 a second near a find.",
    "Things in your hands",
    "One short moment for each: a bag of chips, a bottle or a can as you open it and as it lands in a bin, each bite into an apple, pills, a vial, a tattoo needle, a fuel nozzle, a switch, a lock you break open, cash. Nothing else while you eat or drink.",
    "Flat tyres and rims",
    "A flat tyre flops once for each turn of its wheel, on its side, fewer and softer the faster you go. Without a tyre, the bare rim clatters over the road. One bang as a tyre bursts.",
    "Hits you take",
    "One impact for each bullet, blow or blade, stronger in the hand on the side it came from: soft on the body, hard and dry on armour. A stun gun: short stings that change between your hands.",
    "Every shot, also from a vehicle's own guns. A stun gun crackles in your right hand, for as long as it stuns somebody.",
    "The rod as it unfolds and folds, the cast, the splash, a light tap as a fish tries the bait, two firm tugs as it bites. Then a click for each step of the reel, the fish's pull on its side, and a splash if you throw it back. Off: just as the game has it.",
    "Engine in R2", "1st gear and reverse", "only 1st gear", "2nd gear too", "every gear",
    "Close to the redline the engine beats against your finger, in these gears. At the redline the pedal gives way, and short bursts hammer back. In reverse on L2, on motorcycles too.",
    "Engine in R2: strength",
    "How hard the engine beats against your finger close to the redline.",
    "Nitro", "Nitro: R2 push",
    "A blast as it ignites, then the flame at the exhaust, as they sound, weaker towards the end.",
    "R2 is pushed back once as it kicks in, and is heavier for as long as it lasts. Motorcycles too.",
    // Presets, the overall strength, and all trigger specials at once (presets.rs).
    "Preset", "balanced", "minimal", "immersive", "action", "driver", "your own",
    "The default: what happens is felt, and little of what goes on all the time.",
    "Only what matters: shots, blows, crashes, falls, police and health. Triggers with their resistance, but without extras.",
    "Nearly everything there is: your steps, your clothes and the seat, thunder, and rain while you walk too.",
    "Weapons and fights in full, vehicles lighter, the world around you quiet.",
    "Vehicles in full, weapons lighter, on foot only what matters.",
    "As you have set it in the other sections.",
    "Your own values are kept: they are the last choice here.",
    "This mod's haptics are off. To turn them on: Haptics > Haptic feedback.",
    "Overall strength", "gentle",
    "How strong all of it is at once. Gentle: softer haptics, light triggers and a dimmer light bar, for the night and long sessions. Strong: firmer than set in the other sections.",
    "Effects shown", "all",
    "Minimal: police, stars and health. Action: also your hits, Focus, adrenaline, flashbangs and molotovs. Driver: also everything about driving. The presets set this too.",
    "Not among the effects shown now. Light bar > {}: {}",
    "Trigger specials: all", "mixed",
    "The special effects of guns, vehicles and aircraft in L2 and R2, all at once. Each also has a row of its own, most of them under More options.",
    "Pedals: rest while held", "The resistance fades while you hold a pedal still, and is back as you press again. The brake is light at first and firm at the end.",
    "Bicycle: bell and freewheel", "The bell under your left thumb, one ring for each press of L3. And while you roll without pedalling, the clicks of the hub, fewer and fewer as you slow down.",
    "Bicycle: strokes of the pedals", "Your feet push back in R2, stroke by stroke: harder as you set off, uphill and at a sprint. R2 is free while you coast, and the chain catches with a click.",
    "Kayak: strokes of the paddle", "The trigger you hold gets firm each time a blade is pulled through the water, and lets go as it comes out. The first strokes are the heaviest.",
    "Inflatables: air in R2",
    "R2 is soft at first and firmer at the end, like air in rubber. It fills a little with each stroke of your hands, gives way as a wave drops you, and bounces once as you run into something. Not together with the buzz.",
    "extra firm", "as your launcher",
    "Where the notch is in R2's pull. 70%: as on the PS5. If your launcher has a speed limiter, its limit ends at the notch, wherever you put it.",
    "Your launcher has a speed limiter: the notch is at 70% now.",
    // The light bar while driving, the small lights, and what is new for low health, adrenaline and hot brakes.
    "Small lights",
    "Braking: light bar", "dims", "dims + ABS flashes",
    "The engine speed's colour gets darker the harder you brake. With ABS it goes dark at once and flashes. No shift light while you brake.",
    "Braking: darker from", "How far L2 has to be pressed before the bar gets darker. It is darkest with L2 all the way down.",
    "Braking: darkest", "How bright the bar still is with L2 all the way down.",
    "Handbrake: colour",
    "While you stand with the handbrake pulled, in place of the colour for low revs. Once the engine speeds up, its colours take over. Off: nothing is shown.",
    "Fuel: small lights", "getting in and low",
    "The five small lights under the touchpad are the fuel gauge, a fifth of the tank each. Under 10% the last one blinks. Getting in and low: for a moment as you get in, and under 20%.",
    "Refuelling: small lights", "The five small lights fill up one by one for as long as the fuel flows.",
    "Engine start: gauge check",
    "As the engine starts, the bar runs through its colours to the redline and back. The five small lights join in if they show the fuel.",
    "Gear change: light bar", "The bar goes dark for an instant with each gear change on the gas.",
    "Hot brakes: L2 gets softer",
    "Hard stops from speed heat the brakes. After a few of them L2 goes further before it pushes back, and is lighter. They cool down again while you do not brake.",
    "Hot brakes: judder", "A weak knock with each turn of the wheels while the ABS works and the brakes are very hot. It needs the ABS in L2 and \"Hot brakes: L2 gets softer\".",
    "Underwater: darker with depth", "darkest at 20 m", "darkest at 40 m", "darkest at 60 m", "The bar turns blue as you dive, and then darker the deeper you are.",
    "focus", "Focus: colour", "Shown while Focus is on (L3 + R3): the less of it is left, the darker. Off: nothing is shown.", "15th place",
    "Car the police know: warning", "The police's two colours, three times in quick turn, as you get into a car that the police would recognize.",
    "Search: brightness at the edge",
    "While the police search for you, the bar blinks slower and darker the further you are from the middle of the area. Off: the same everywhere.",
    "Low health: heartbeat", "While you aim with low health, your heart beats in your left hand, in time with the light bar: the lower your health, the faster.",
    "Low health: trembling hand", "While you aim with low health, your right hand trembles for a moment every few seconds. It stops with each shot.",
    "Adrenaline: lighter triggers",
    "While an adrenaline shot, cocaine or a joint works, the guns' triggers are as light as with the resistance strength \"weak\".",
    "Electric shock: colour", "The bar crackles in this colour while a stun gun has you. Off: nothing is shown.",
    "Slow motion while the menu is open", "75% speed", "50% speed", "25% speed", "10% speed",
    "slow motion", "Slow motion: on.", "Slow motion: off.", "How fast the game goes on behind this menu. Triangle (Y, or the key S) switches it on and off on every page.",
    "Hazard lights: light bar",
    "The bar lights up amber in time with your hazard lights while you stand still.",
    "Each kind of gun on its own",
    "Each kind has its own strength below, times that of all gunshots. It applies to the recoil in the grips as well.",
    "Pistols", "Revolvers", "Submachine guns", "Rifles", "Machine guns", "Shotguns", "Sniper rifles", "Launchers",
    "Their shots, and their recoil in the grips. Off: you feel none of them.",
    "Recoil: punch",
    "How much of your gun rings on after the blow: its metal and its echo. More than 100% makes the blow itself longer and heavier too. Off: only the blow.",
    "High revs: engine's roar", "A roar in both hands that grows until the gear changes, and one at the limiter. Nothing in the highest gear, nor without gears. On its own, or together with \"Engine in R2\". Turns off \"High revs: beats in the grips\".",
    "High revs: beats in the grips", "Each beat of \"Engine in R2\", an option of the triggers, as a thump in the grips too. Turns off \"High revs: engine's roar\".",
    "Handbrake", "The clicks of the lever and its stop as you pull the handbrake of a car or a truck, and a knock as you let it go.",
    "Handbrake: when", "only at a standstill", "Only at a standstill: a handbrake turn while you drive stays silent, only the tyres are felt.",
    "Explosions: distance", "only close by", "any distance", "Only close by: you feel an explosion up to about 17 metres away, which is where it can hurt you, and weaker towards that distance.",
    "Refuelling: R2",
    "At the pump, R2 is the lever of the nozzle: loose at first, then it pushes back for as long as you hold it. With a full tank it snaps against your finger and lets go.",
    "Refuelling: the fuel", "The fuel gurgles in your right hand for as long as it flows, and the valve of the nozzle knocks as it shuts off.",
    "molotov", "Molotov: light bar",
    "A small flame glows on the bar from the moment your character lights the rag until the bottle is thrown. It needs the haptic feedback, which hears the lighter.",
    "Molotov: colour", "The colour of the flame, at about a third of the bar's brightness.", "14th place",
    "Drift: from which angle", "How far sideways a car or a motorcycle has to slide before you feel it. With 3 or 5 degrees you also feel fast curves in which the tyres still hold.",
    "3 degrees", "5 degrees", "8 degrees", "10 degrees", "12 degrees", "15 degrees", "20 degrees", "25 degrees", "30 degrees",
    "Heartbeat in Focus", "through a scope", "with every gun", "whenever it is on",
    "A slow, soft heartbeat in both hands while Focus slows down the time (L3 + R3). It pauses for every shot and reload.",
    "At full gas or full brake the light bar blinks, each in its own colour. Light: it dims in between. Strong: it goes dark. Turns off \"Engine speed: light bar\".",
    // Profiles, and the question about the defaults of a new version.
    "Profiles", "All your settings as files: save, load and share them.",
    "Loads all settings of this profile: effects, colours, keys. What you have now is saved first, if it is not a profile yet.",
    "Save my settings as a profile",
    "Saves all your settings to a file in the folder \"EnhancedTriggers profiles\". Rename, copy or share it.",
    "press again to load", "press again to delete", "load", "delete", "in use", "nothing changed", "not saved",
    "This file is gone or cannot be read.", "This file cannot be deleted. It may be write-protected, or in use by another program.",
    "Your settings could not be saved first, so nothing was changed. The folder \"{}\" is not writable.",
    "The folder \"{}\" is not writable.", "There can be {} profiles. Delete one first.",
    "Loaded.", "Loaded. Your settings from before are kept as the profile \"{}\".", "Loaded. {}", "Saved as \"{}\".", "Deleted: {}",
    "New default settings", "This version was retuned, and the new default settings are made for it.",
    "Your own settings are kept in any case, as the profile \"{}\".",
    "Use the new defaults (recommended)", "Every effect gets its new default. Haptic feedback stays on or off as it is now, and the menu settings do not change.",
    "Keep my settings", "Nothing changes. New options and new defaults are marked in the menu.",
    "The new defaults are in use. Your settings from before are in Settings, Presets, Profiles.",
    "Your settings stay as they are. There is a copy of them in Settings, Presets, Profiles.", "Your settings stay as they are.",
    // The panel of the menu.
    "Presets", "One choice for all of it: what you feel and see, how strong, and your own settings as files.",
    "Settings", "Presets, profiles, this menu, its keys, the touchpad, updates, reset.", "Picture", "The picture at the left of this menu.",
    "Look", "The letters, the size, the place and the picture of this menu.",
    "Font", "round", "poster", "art deco", "The letters of this menu, in the languages with Latin letters. It needs ViceHook 0.15 or newer.",
    "open", "reset", "section", "work in progress", "No DualSense found yet", "{} released", "pressed",
    "Only with \"{}\" in the first row of: {}",
    // A sinking car, repeats, loading, and the touchpad for the own colours.
    "Sinking car", "Your car goes under and its engine drowns: the bar turns to the colour of the water, flickers twice and is dark until you are out.",
    "Sinking car: loose pedals", "Once the engine has drowned, L2 and R2 have no resistance any more.",
    "Loading: running light", "While the game loads, one light runs over the five small ones.",
    "Mix with the touchpad", "Slide a finger over the touchpad here: across for the hue, up and down for the saturation.",
    "Map: move it with a finger", "slow", "fast", "Your launcher reads the controller where this mod cannot move its sticks.",
    "On the large map a finger on the touchpad moves the cursor like a mouse, and you feel each tick of the map. Your launcher has to read the DualSense by itself.",
    "Recoil: each gun's own weight", "Every gun that fires one shot at a time kicks as hard as its calibre, and each gun rings with its own sound. Off: all pistols feel alike, and so do all shotguns.",
    "Skids: as the tyres squeal", "You feel the tyres whenever you hear them squeal, and as strongly: in a fast curve, as you brake hard, as you set off. In snow only drifts; on grass, earth, gravel and sand the ground that they tear up. Off: only the moment they let go.",
    "The pump of a shotgun, the bolt of a sniper rifle, reloading, the slide as you load a gun or check its chamber, the pin of a grenade.",
    "One flash for each deed while the criminal profile is this one, three as it becomes this one. Off: nothing is shown.",
    "Each profile has a colour of its own: one flash as the profile goes up or down, three as it becomes another one. Irredeemable appears once and slowly goes out. Turns off \"Up and down\".",
    "It appears and slowly goes out: as the criminal profile becomes this one, and for each deed while it is. Off: nothing is shown.",
    "Weapon handling: reloading", "The magazine that snaps in and the bolt that you pull, one light click each. Nothing else of it is felt.",
    "Water: the splash itself", "What you hear of the water around your feet runs through your hands, in puddles and as you wade. Off: single drops and pushes.",
    "Crashes: the sound itself", "When your car hits another one or a wall, the crash that you hear runs through your hands. Off: a knock and single pieces.",
    "Map: zoom with two fingers", "Two fingers apart: closer. Together: further away. You feel each tick here too.",
    "Map: glide on", "After a quick flick the map goes on for a moment and slows down. A touch stops it.",
    "Feel each swipe", "As soon as a swipe counts, it runs from hand to hand in its direction and ends in a click. Too short: you feel nothing.",
    "Phone: use it with a finger", "on, reversed",
    "In your phone the selection follows your finger. Press the touchpad to choose, at its left edge to go back. Your launcher has to read the DualSense by itself.",
    "Skids: the squeal itself", "What you hear as a squeal sings in your hands, only much lower, with every swell of it. Off: the tyres judder.",
    "Balance", "When a lot happens within a few seconds, the small things step back: steps, clicks, the road, the weather. Blows, shots and crashes keep their full strength.",
    "Wheelspin as you set off", "The tyres in a burnout, or as they spin when you set off, beside the engine. Off: only the engine is felt then, and the tyres once the car really slides.",
    "Aiming: the barrel climbs", "While you aim, L2 holds the barrel. In a burst it pushes back harder with each round, and settles as you stop. A gun that fires single shots gives one short push for each. Not together with Focus on L2.",
    "Aiming: a hit jerks L2", "When a bullet or a blow hits you while you aim, the barrel is knocked aside: one short hard push in L2. Not together with Focus on L2.",
    "Aiming: Focus on L2", "L2 gets a second stage: up to its wall you aim, push through it for Focus, ease it and Focus ends while the gun stays up. The less Focus is left, the harder L2 pushes back. It presses L3 + R3 for you. While this is on, \"A hit jerks L2\" and \"The barrel climbs\" do nothing.",
    "Focus on L2: wall at", "How far you pull L2 until you meet the wall. Before it you aim, behind it is Focus.",
    "Focus on L2: wall", "How hard you have to push to get through, and how hard L2 pushes back as Focus runs out.",
    "Does nothing while this is on: {}",
    "A car's as you rev it on the spot, with the handbrake or the brake held, not while you drive. Boats and aircraft: as you hear them.",
    "What the wheels hit, one dry knock each: raised reflectors, joints, kerbs, potholes, rails.",
    "Your steps where snow lies, in place of the strengths for walking and running.",
    "How heavy the weights and the kettlebell feel. Off: no resistance, only buzzes and jolts.",
    "A gear change on the gas: R2 lets go, snaps back and buzzes, like a gear clicking in. Not below the notch of the speed limiter.",
    "Shift light: a blink near the redline, while there is a gear to shift up to. Colours: the three below, by the revs. Both: together. Turns off \"Full gas or brake: light bar blinks\".",
    "Engine speed, speed: in the colours for low, middle and high revs, under Cars and motorcycles. Throttle: the further you pull, the brighter. Off: the default colour.",
    "Engine speed, speed: in the colours for low, middle and high revs, under Cars and motorcycles. Throttle: the further you pull, the brighter. Beacon: a flash a second.",
    "Speed: in the colours for low, middle and high revs, under Cars and motorcycles. Throttle: the further you pull, the brighter. Beacon: a flash a second.",
    "One flash as the profile goes up or down, three as it becomes another one. Turns off the separate colours.",
    "Fights: swings and grabs",
    // The pages of the menu, and the groups on the pages with the further options.
    "What L2 and R2 do as you fire, drive, fly, lift weights or fish.", "How R2 pulls, breaks and kicks with each gun, and what L2 does while you aim.",
    "The pedals: gas on R2, brake on L2, the speed limiter, gears and kerbs.", "The throttle on R2, the brake on L2, and the pedals of a bicycle.",
    "Motorboats, kayaks and inflatables.", "The levers of a plane or a helicopter, and the lines of a parachute.", "Gym, fishing, holding hands",
    "Weights, the fishing rod, and a hand in yours.", "What you feel in the grips: shots, engines, crashes, steps, rain, your phone.",
    "What the light bar shows: engine speed, police, health, Focus, weather.", "Shots and their recoil, blows that you land or take, explosions, your heart.",
    "Engine and gears, the road, skids, crashes, doors, the handbrake.", "Your steps, jumps, landings and falls.",
    "Rain, snow, thunder, water, boats on waves, the parachute.", "Phone, menus, cutscenes, music in clubs, and the classic rumble.", "Several at once",
    "Output", "More options", "Cars and motorcycles", "Engine speed, brakes, gears and the handbrake.", "Engine speed, speed, throttle or a beacon.",
    "Red and blue while you are chased, your own siren, the wanted stars.", "Low health, healing, adrenaline, drugs, a flashbang, a stun gun, death.",
    "Hits, story, Focus", "Somebody downed or killed, relationships, the criminal profile, Jason and Lucia, Focus.", "Flashlight, fire, water, weather",
    "The flashlight, a Molotov, diving, holding hands, lightning and storms.", "Colours",
    "What a swipe over the touchpad presses, and the phone and the map under your finger.", "Each kind of gun", "While you aim", "Magazine and silencer",
    "Hits and your state", "Grenades, weapon wheel", "How R2 pushes back, and the notch of the speed limiter.", "How L2 pushes back, and the pulse of the ABS.",
    "Grip of the tyres", "Pedals", "Jumps, crashes, water", "On the road", "Motorboats", "Both", "Planes", "Helicopters", "Fishing, holding hands", "Gunshots, by kind",
    "Recoil", "Reloading, throwing, explosions", "Your state", "Engine", "Road and tyres", "Skids and brakes", "Crashes and traffic", "Doors, switches, fuel", "Bicycle",
    "Ground", "People and traffic", "Rain and snow", "Water and boats", "Brakes", "A flash as your criminal profile rises or falls.", "{} changed",
    "Recoil: style", "A: dry", "B: deep", "C: deepest", "A: dry and hard, quick knocks and the ring of metal. B: deeper, one round thump with more bass that goes into your palms. C: the deepest and strongest, the same thump, longer and heavier. You feel a shot as you choose.",
    "Motorboats, jet skis, kayaks and inflatables.",
    "The engine, the road, skids, the ABS, crashes, passing vehicles, doors.",
    "Low health, healing, adrenaline, drugs, a flashbang, a stun gun, no air, death.",
    "Grenades and bombs",
    "Tyres and crashes",
    "Jumps: propeller and landing",
    "After a jump R2 falls into nothing until the boat is back in the water. One bang in L2 and R2 as it lands, as hard as it falls. Of many jumps in a row each is weaker. Waves and small hops: nothing.",
    "Recoil, fights, explosions",
    "Heartbeat: health, adrenaline, death",
    "While you aim with low health, your heart beats in your left hand, faster and faster, and your right hand trembles now and then. One strong beat as adrenaline, cocaine or a joint begins to work. And the last beats as you die, each weaker.",
    "Seat, crashes, fuel, bicycle",
    "Passing vehicles",
    "The wind of a vehicle that passes you closely, on its side: as you drive, in your car while it stands, and on foot. The closer and the faster, the stronger; the larger, the deeper and longer. As you drive, a post or a wall is a short one.",
    "Doors and parts of a car",
    "Getting in and out, and the doors that you open on foot. Boot, bonnet, windows and roof, the switches of the lights and the tick of the indicators. In the tuning shop each part as it goes on.",
    "Engine and signals",
    "Edge of the grip",
    "Just before the wheels of this car lock on this ground, L2 gets firmer. Just where they begin to spin in this gear, R2 has a wall. Motorcycles: only R2, also where the front wheel comes up.",
    "Wheelspin: R2 buzz",
    "R2 shakes while the wheels spin, in place or as you drive on snow, mud or a wet road, the harder the further it is pulled. It knocks once as they grip again. Motorcycles too.",
    "A roar in both hands that grows until the gear changes, and one at the limiter. Nothing in the highest gear, nor without gears. On its own, or together with \"Engine in R2\".",
    "Repeats get weaker",
    "Small knocks in a row, such as raised reflectors, joints and rails: three as they are, then each one a little weaker, but never gone. After a few seconds without them they are back. So are skids, and the waves and jumps of a boat. Potholes, kerbs and speed bumps never get weaker.",
    "Gravel, grass and sand under each front wheel, for as long as you roll over them. Nothing on a road or in snow. Bumps and kerbs do not need it.",
    "When L2 drives backwards it feels like the gas, not the brake. It has the notch of the speed limiter if you have set a strength for that.",
    "A notch in R2's pull for your finger to rest on, in cars and on motorcycles. Light: as on the PS5. As your launcher: light while its limiter is on. Below the notch R2 has no other effects, not even gear changes, so that your finger does not slip past it. Requested by Negpa.",
    "On: the game's own haptics and those of this mod. It needs the USB cable. Turn the vibration in the game's settings and the haptics of your launcher off, or you may feel things twice. Launcher's: this mod plays none.",
    "Drift: length", "Short: only the moment your tyres let go. Long: after it you feel them scrape for as long as the car slides sideways, the harder the wider the angle.",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_text() {
        assert_eq!((CODES.len(), NAMES.len(), TEXTS.len()), (18, 18, 16));
        let keys: Vec<&str> = TEXTS[0].lines().map(|l| l.split_once(" = ").unwrap().0).collect();
        for (i, text) in TEXTS.iter().enumerate() {
            let code = CODES[i + 2];
            let lines: Vec<_> = text.lines().map(|l| l.split_once(" = ").unwrap()).collect();
            assert_eq!(lines.iter().map(|l| l.0).filter(|k| !LATER.contains(k)).collect::<Vec<_>>(), keys, "{code}");
            let more = table(i + 2).unwrap().len() - keys.len();
            assert!(more <= if code == "pl" { LATER.len() } else { 0 }, "{code}: {more} too many");
            for (en, to) in lines {
                assert!(!to.trim().is_empty() && to.trim() == to, "{code}: {en}");
                for mark in ["{}", "|"] {
                    assert_eq!(en.matches(mark).count(), to.matches(mark).count(), "{code}: {en}");
                }
            }
        }
        assert!(table(0).is_none() && table(1).is_none());
    }

    #[test]
    fn windows_languages_are_known() {
        for (id, code) in [(0x040C, "fr"), (0x0C0A, "es"), (0x0416, "pt-BR"), (0x0407, "de"), (0x0410, "it"), (0x0415, "pl"), (0x0409, "en"), (0x0419, "ru"), (0x0422, "uk"), (0x0401, "ar"), (0x0804, "zh-CN"), (0x0411, "ja"), (0x0412, "ko"), (0x0439, "hi"), (0x041D, "en")] {
            assert_eq!(CODES[from_id(id)], code);
        }
    }
}
