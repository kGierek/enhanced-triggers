//! Short descriptions keyed by the original INI setting and value, independent
//! of the order of native list entries and of the presentation language.
use crate::settings as s;

pub(super) fn selected(i: usize) -> Option<&'static str> {
    let c = &s::CHOICES[i];
    let value = c.choices.get(usize::from(s::value(i)))?;
    description(c.key, value)
}

fn description(key: &str, value: &str) -> Option<&'static str> {
    Some(match key {
        "haptics_recoil_style" => match value {
            "A: dry" => "Feel a sharp kick with a short metallic ring.",
            "B: deep" => "Feel one deep, rounded thump in your palms.",
            "C: deepest" => "Feel the heaviest kick, with a longer, deeper thump.",
            _ => return None,
        },
        "weapon_pull" => match value {
            "off" => "R2 adds no resistance when you fire.",
            "light" => "Feel a light pull on R2 with every gun.",
            "by weapon" => "R2 resistance changes with the type of gun.",
            "unchanged" => "Keep the game’s original R2 pull.",
            "at the shot" => "R2 matches the gun and gives way the instant it fires.",
            _ => return None,
        },
        "weapon_fire" => match value {
            "off" => "R2 stays still when you fire.",
            "light" => "R2 vibrates lightly during automatic fire.",
            "normal" => "R2 vibrates steadily during automatic fire.",
            "strong" => "R2 vibrates strongly during automatic fire.",
            "a kick per shot" => "R2 kicks once per round, even when firing single shots.",
            _ => return None,
        },
        "weapon_aim" => match value {
            "off" => "L2 adds no resistance when you aim.",
            "light" => "Feel a light pull on L2 as you aim.",
            "by weapon" => "With heavier guns, you feel resistance earlier in the L2 pull.",
            "into the sights" => "L2 gives way as you shoulder a heavy gun, then stays free while you aim.",
            _ => return None,
        },
        "overall_strength" => match value {
            "gentle" => {
                "Haptics run at 70% of your setting. Triggers feel lighter and the light bar is half as bright."
            }
            "normal" => "Use your chosen vibration, trigger and brightness levels as set.",
            "strong" => "Haptics run at 130% of your setting. Adjustable trigger effects feel firmer.",
            _ => return None,
        },
        "haptics_feel" => match value {
            "clear" => "Feel distinct taps instead of a hum. This mode enables the plugin’s extra effects.",
            "soft" => "Fine vibrations become soft pulses, with less high-frequency detail.",
            "smooth" => "Fine vibrations blend into rounded pulses while preserving more texture than Soft.",
            "detailed" => "Keep more of the game’s fine vibrations and soften only the highest frequencies.",
            "raw" => "Keep the game’s vibration waveform without filtering it here.",
            _ => return None,
        },
        "throttle" => match value {
            "off" => "The accelerator adds no resistance to R2.",
            "light" => "R2 pushes back lightly throughout the pull.",
            "light, from half" => "R2 moves freely halfway, then pushes back lightly.",
            "light, pulling away" => "R2 pushes back lightly as you pull away. The resistance stops at speed.",
            "unchanged" => "Keep the game’s original accelerator feel.",
            "feather, from half" => "R2 moves freely halfway, then pushes back at half the Light setting.",
            "by car" => "The accelerator feels different in sports cars, older cars, trucks and EVs.",
            _ => return None,
        },
        "speed_limiter" => match value {
            "off" => "R2 has no speed limiter notch.",
            "light" => "Rest your finger on a light notch like the one on PS5.",
            "medium" => "A medium notch gives your finger a clear stopping point on R2.",
            "firm" => "Push through a firm notch to press R2 further.",
            "extra firm" => "The strongest notch takes the most pressure to push through.",
            "as your launcher" => "A light R2 notch appears only while the launcher’s speed limiter is on.",
            _ => return None,
        },
        "rpm_light" => match value {
            "off" => "Engine revs no longer change the light bar.",
            "shift light" => "The bar flashes near redline when you can shift up. This disables pedal flashes.",
            "colours" => "The bar changes colour as revs rise. This disables pedal flashes.",
            "both" => "The bar follows revs and flashes when it’s time to shift up. This disables pedal flashes.",
            _ => return None,
        },
        "light_bar_shows" => match value {
            "all" => "All enabled light effects can appear.",
            "minimal" => "Keep essential alerts such as police, wanted level, health and low air.",
            "action" => "Keep essential alerts and add combat effects, including hits and Focus.",
            "driver" => "Keep essential alerts and add driving effects, including revs, braking and fuel.",
            _ => return None,
        },
        "light_bar" => match value {
            "on" => "The plugin controls the light bar using your selected effects.",
            "launcher's" => "Your launcher controls the light bar. The plugin leaves it alone.",
            "off" => "The light bar stays dark regardless of your effect settings.",
            _ => return None,
        },
        "haptics" => match value {
            "launcher's" => "The plugin sends no haptics. Your launcher handles vibration.",
            "on" => {
                "Use USB for game and plugin haptics. Disable game vibration and launcher haptics to avoid double feedback."
            }
            _ => return None,
        },
        "aim_focus" => match value {
            "off" => "L2 no longer activates Focus. Barrel climb and hit jolts can work again.",
            "on" => "Push past the L2 stop for Focus. Ease back to keep aiming. Barrel climb and hit jolts are paused.",
            _ => return None,
        },
        "rev_gears" => match value {
            "off" => "High revs add no pulses to the triggers.",
            "1st gear and reverse" => "Near redline, feel pulses in R2 in first gear and in L2 in reverse.",
            "only 1st gear" => "Feel R2 pulse near redline in first gear only.",
            "2nd gear too" => "Feel pulses near redline in first, second and reverse. Reverse uses L2.",
            "every gear" => "Feel pulses near redline in every gear. Reverse uses L2.",
            _ => return None,
        },
        "haptics_focus" => match value {
            "off" => "Focus adds no heartbeat to the grips.",
            "through a scope" => "Feel a slow heartbeat in Focus only when looking through a scope.",
            "with every gun" => "Feel a slow heartbeat while aiming any gun in Focus, even without a scope.",
            "whenever it is on" => "Feel a slow heartbeat whenever Focus is active. Shots and reloads pause it.",
            _ => return None,
        },
        "haptics_drift_length" => match value {
            "short" => "Feel a brief slip as the tyres lose grip.",
            "long" => "Feel the tyres scrape throughout the slide. Wider slides feel stronger.",
            _ => return None,
        },
        "haptics_weather_while" => match value {
            "standing" => "Feel rain and snow only while standing still.",
            "walking if you look up" => {
                "Feel precipitation while still. When walking, look above the horizon to feel it."
            }
            "slowly walking too" => "Feel rain and snow while still or walking slowly.",
            "walking too" => "Feel rain and snow up to walking pace, between footsteps.",
            "jogging too" => "Feel rain and snow even while jogging. Running or fighting stops the effect.",
            _ => return None,
        },
        "detector_light" => match value {
            "off" => "The light bar ignores the metal detector.",
            "as its lamp" => "The bar follows the detector lamp, flashing up to 7 times a second near a find.",
            "no fast flashes" => "The bar follows the detector lamp with fewer than 3 flashes per second.",
            _ => return None,
        },
        "triggers" => match value {
            "off" => "Both triggers stay free of resistance.",
            "unchanged" => "Keep the game or launcher’s original trigger response.",
            "enhanced" => "The plugin controls both triggers using your effect settings.",
            _ => return None,
        },
        "weapon_triggers" => match value {
            "unchanged" => "Your game or launcher handles guns. Vehicle triggers keep their own settings.",
            "enhanced" => "The plugin handles gun resistance and recoil using your weapon settings.",
            _ => return None,
        },
        "motorcycle_throttle" => match value {
            "off" => "R2 adds no throttle resistance.",
            "light" => "Feel light resistance throughout the throttle pull.",
            "medium" => "Feel moderate resistance throughout the throttle pull.",
            "strong" => "Feel strong resistance throughout the throttle pull.",
            "light, from half" => "The first half of R2 is free, followed by light resistance.",
            "unchanged" => "Keep the game’s original throttle response.",
            "feather, from half" => "The first half of R2 is free, followed by half the Light resistance.",
            "by motorcycle" => "The throttle feel changes between choppers, sports bikes and scooters.",
            _ => return None,
        },
        "abs_pulse" => match value {
            "off" => "L2 adds no ABS pulses when braking.",
            "light" => "L2 pulses lightly as a wheel starts to lock.",
            "normal" => "L2 pulses as a wheel starts to lock.",
            "strong" => "L2 pulses strongly as a wheel starts to lock.",
            "on the brake" => "The brake stays firm while L2 kicks back as a wheel starts to lock.",
            _ => return None,
        },
        "top_speed_buzz" => match value {
            "off" => "R2 stays quiet at top speed.",
            "short" => "R2 buzzes once at top speed. Release the accelerator to reset it.",
            "constant" => "R2 keeps buzzing while you hold full throttle at top speed.",
            _ => return None,
        },
        "inflatables" => match value {
            "off" => "Keep the game’s response on inflatables.",
            "light, from half" => "Both triggers move freely halfway, then resist lightly.",
            "light" => "Both triggers push back lightly as you paddle.",
            "medium" => "Both triggers give moderate resistance as you paddle.",
            "firm" => "Both triggers push back firmly as you paddle.",
            "buzz" => "R2 vibrates as you paddle.",
            "strong buzz" => "R2 vibrates strongly as you paddle.",
            _ => return None,
        },
        "haptics_balance" => match value {
            "off" => "Small effects keep their level when several events overlap.",
            "normal" => "Busy moments soften footsteps, road texture and weather. Hits and shots stay strong.",
            "strong" => "Busy moments reduce background sensations further so hits, shots and crashes stand out.",
            _ => return None,
        },
        "haptics_explosions_from" => match value {
            "only close by" => "Feel blasts within about 17 metres. The effect fades with distance.",
            "any distance" => "Distant explosions can also reach the grips.",
            _ => return None,
        },
        "haptics_handbrake_when" => match value {
            "always" => "Feel the handbrake whether the vehicle is moving or stopped.",
            "only at a standstill" => {
                "Feel the handbrake only while stopped. During a turn you can still feel the tyres slide."
            }
            _ => return None,
        },
        "haptics_weather_look" => match value {
            "off" => "This filter adds no camera angle requirement.",
            "a little up" => "On foot, look above the horizon to feel rain or snow.",
            "high up" => "On foot, tilt the camera well above the horizon to feel rain or snow.",
            _ => return None,
        },
        "haptics_rain_closed" => match value {
            "off" => "The grips stay quiet when rain hits the roof.",
            "until you drive off" => "Feel rain on the roof only while the car is stopped.",
            "always" => "Feel rain on the roof even while driving.",
            _ => return None,
        },
        "haptics_rain_open" => match value {
            "off" => "Rain and snow add no feedback in an open car.",
            "until you drive off" => "With the roof down, feel rain and snow only while stopped.",
            "always" => "With the roof down, feel rain and snow even while driving.",
            _ => return None,
        },
        "full_pedal_light" => match value {
            "off" => "Full throttle and full braking add no flashes.",
            "light" => "At full throttle or full braking, the bar dims between flashes. This disables rev lighting.",
            "strong" => {
                "At full throttle or full braking, the bar goes dark between flashes. This disables rev lighting."
            }
            _ => return None,
        },
        "light_brake" => match value {
            "off" => "Braking leaves the rev colour unchanged.",
            "dims" => "The harder you brake, the darker the rev colour gets.",
            "dims + ABS flashes" => "Braking dims the rev colour. When ABS kicks in, the bar goes dark and flashes.",
            _ => return None,
        },
        "plane_light" => match value {
            "off" => "Keep the default colour in planes.",
            "engine speed" => "The bar changes colour with engine revs.",
            "speed" => "The bar changes colour with the plane’s speed.",
            "throttle" => "The more throttle you apply, the brighter the bar gets.",
            "beacon" => "The bar flashes once a second like an aircraft beacon.",
            _ => return None,
        },
        "boat_light" => match value {
            "off" => "Keep the default colour in boats.",
            "engine speed" => "The bar changes colour with engine revs.",
            "speed" => "The bar changes colour with the boat’s speed.",
            "throttle" => "The more throttle you apply, the brighter the bar gets.",
            _ => return None,
        },
        "helicopter_light" => match value {
            "off" => "Keep the default colour in helicopters.",
            "speed" => "The bar changes colour with helicopter speed.",
            "throttle" => "The further you pull the throttle, the brighter the bar gets.",
            "beacon" => "The bar flashes once a second like a helicopter beacon.",
            _ => return None,
        },
        "siren_light" => match value {
            "off" => "Your own siren adds no light bar effect.",
            "for a moment" => "Switching on your siren briefly flashes both colours in turn.",
            "while it is on" => "The two colours alternate for as long as your siren is on.",
            _ => return None,
        },
        "phone_finger" => match value {
            "off" => "The touchpad does not move the phone selection.",
            "on" => "The selection follows your finger. Press to choose, or press the left edge to go back.",
            "on, reversed" => {
                "The selection moves opposite your finger. Press to choose, or press the left edge to go back."
            }
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::model::{Item, tabs};
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_contextual_descriptions_follow_the_selected_value() {
        s::reset();
        let mut keys = 0;
        let mut count = 0;
        let visible: HashSet<_> = tabs()
            .into_iter()
            .flat_map(|t| t.sections)
            .flat_map(|section| section.items)
            .filter_map(|item| if let Item::Choice(i) = item { Some(i) } else { None })
            .collect();
        for (i, c) in s::CHOICES.iter().enumerate() {
            if !c.choices.iter().any(|v| description(c.key, v).is_some()) {
                continue;
            }
            assert!(visible.contains(&i), "{}", c.key);
            keys += 1;
            let mut unique = HashSet::new();
            for (n, v) in c.choices.iter().enumerate() {
                let expected = description(c.key, v).unwrap_or_else(|| panic!("{}: {v}", c.key));
                assert!(unique.insert(expected) && !expected.trim().is_empty() && expected.len() <= 120);
                s::set(i, n as u8);
                assert_eq!(Item::Choice(i).help(), expected, "{}: {v}", c.key);
                count += 1;
            }
        }
        s::reset();
        assert_eq!((keys, count), (37, 141));
    }
}
