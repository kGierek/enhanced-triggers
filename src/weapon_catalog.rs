//! The game's firing mode for every gun in its item catalog (build 1.0.2.1),
//! taken from Kerosene's `weapons_catalog.inc` (MIT, see THIRD-PARTY.txt).
//! The catalog's firing mode is more exact than the title's weapon group: a
//! Marksman Rifle and a Combat Rifle are in the rifle group but are semi-auto,
//! and the K17 MCD is the one full-auto pistol.

use crate::trigger::group;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FireMode {
    FullAuto,
    SemiAuto,
    /// Three rounds for one pull.
    Burst,
    /// Bolt, pump, break action or single shot.
    Manual,
}

impl FireMode {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::FullAuto => "full-auto",
            Self::SemiAuto => "semi-auto",
            Self::Burst => "3-round burst",
            Self::Manual => "manual",
        }
    }

    /// Only a full-auto weapon has a fire rate of its own to measure; the
    /// others follow the player's trigger.
    pub(crate) fn automatic(self) -> bool {
        self == Self::FullAuto
    }
}

/// `(weapon hash, name, firing mode)` from the game's weapon catalog.
static GUNS: &[(u32, &str, FireMode)] = &[
    (0x01B42DD9, "Kozlov Hind", FireMode::FullAuto),
    (0x13A8DC79, "Fortune & Son Laird 350", FireMode::Manual),
    (0x1CDD313E, "Hillinger Heathen", FireMode::Burst),
    (0x1FEF3CBD, "Hauners H-AT", FireMode::Manual),
    (0x218CBD7D, "Girardi Verro", FireMode::SemiAuto),
    (0x241C85A2, "Wortham W-10", FireMode::FullAuto),
    (0x298D4E30, "Duke 556", FireMode::FullAuto),
    (0x29EB8AE0, "Fairview Kalinga .50", FireMode::SemiAuto),
    (0x2E40179C, "Girardi AZ1200", FireMode::SemiAuto),
    (0x2F824957, "Fairview FF-SR", FireMode::Manual),
    (0x362C337E, "Girardi ES9", FireMode::SemiAuto),
    (0x3A7F4DE1, "Shrewsbury Drifter", FireMode::Manual),
    (0x3B209582, "Deever Tech DSG", FireMode::Burst),
    (0x3DB03763, "Shrewsbury SM-69", FireMode::Manual),
    (0x40C2BFB8, "Wortham WCR1", FireMode::SemiAuto),
    (0x42A2194A, "Schlamm DW-9", FireMode::FullAuto),
    (0x5694B416, "Wortham W-22", FireMode::SemiAuto),
    (0x5875B5DC, "Klose K17", FireMode::SemiAuto),
    (0x58A6DAA2, "Klose K17 MCD", FireMode::FullAuto),
    (0x5DD5E66D, "Kozlov KZ-59", FireMode::FullAuto),
    (0x5DDF8E20, "Hauners H-AT (Story Version)", FireMode::Manual),
    (0x5EA6E528, "BZI Vatra", FireMode::FullAuto),
    (0x62315124, "Kozlov KVGA-12", FireMode::FullAuto),
    (0x63701876, "Duke 1922", FireMode::SemiAuto),
    (0x63900E61, "Duke Mustang .357", FireMode::SemiAuto),
    (0x6EE185AC, "Mason & Keen Longshot", FireMode::Manual),
    (0x7115D13A, "Deever Tech GLR40", FireMode::SemiAuto),
    (0x73C0E6BD, "Fortune & Son Gorse 425", FireMode::Manual),
    (0x77080F3E, "Wortham W-14", FireMode::SemiAuto),
    (0x78F78BAD, "AdB PD-90", FireMode::FullAuto),
    (0x796A1F2A, "Hawk & Little Morgan", FireMode::SemiAuto),
    (0x817F229B, "Zhang Wu Type 9", FireMode::FullAuto),
    (0x8A47693C, "Goodwin Comshot 12", FireMode::SemiAuto),
    (0x9A605B86, "Hillinger Boomer", FireMode::Manual),
    (0x9B877501, "Vom Feuer VF5", FireMode::FullAuto),
    (0x9C7767FE, "Arras Bullhead", FireMode::Manual),
    (0x9FCAD864, "Schlamm DRX", FireMode::SemiAuto),
    (0xA0F6D6A7, "Scorpio Nipper .38", FireMode::SemiAuto),
    (0xA4C51AAE, "Girardi Super400", FireMode::SemiAuto),
    (0xA96D4140, "Scorpio Akulus", FireMode::SemiAuto),
    (0xACBF3E81, "Hillinger M306", FireMode::SemiAuto),
    (0xB0942FB7, "Hawk & Little .38", FireMode::SemiAuto),
    (0xB371B958, "Vom Feuer VF-G1", FireMode::FullAuto),
    (0xB46F4EFE, "Girardi ES18", FireMode::Burst),
    (0xC4E9D4ED, "Shrewsbury SMS-01", FireMode::Manual),
    (0xCECD88AB, "Arras Flasher", FireMode::Manual),
    (0xCF339C0D, "Hillinger M306 TMR", FireMode::SemiAuto),
    (0xD1882243, "AdB M350", FireMode::FullAuto),
    (0xD20C3144, "AdB FRA", FireMode::FullAuto),
    (0xDD26FA33, "Mason & Keen Shortstraw", FireMode::Manual),
    (0xE685E32F, "Hawk & Little Mediator", FireMode::SemiAuto),
    (0xEDDA1BF8, "Vom Feuer VF5C", FireMode::FullAuto),
    (0xF238661C, "Fortune & Son Moreland 850", FireMode::Manual),
    (0xF2FB85F4, "Goodwin LMG 6", FireMode::FullAuto),
    (0xF591E1D5, "Coil Shocker", FireMode::Manual),
    (0xF6A49C8C, "Shrewsbury Hobo", FireMode::Manual),
    (0xF6F083A9, "Fairview FF-50", FireMode::SemiAuto),
];

/// A gun's catalog name and firing mode.
pub(crate) fn of(hash: u32) -> Option<(&'static str, FireMode)> {
    GUNS.binary_search_by_key(&hash, |&(h, _, _)| h).ok().map(|i| (GUNS[i].1, GUNS[i].2))
}

/// The firing mode of the gun in hand. A gun the catalog does not name (a
/// variant or a story weapon with its own hash) falls back on its group: only
/// SMGs, machine guns and heavy weapons are taken as full-auto.
pub(crate) fn mode_of(hash: u32, weapon_group: u32) -> Option<FireMode> {
    if let Some((_, mode)) = of(hash) {
        return Some(mode);
    }
    match weapon_group {
        group::SMG | group::MG | group::HEAVY => Some(FireMode::FullAuto),
        group::PISTOL | group::REVOLVER | group::RIFLE | group::REPEATER | group::SHOTGUN | group::SNIPER => Some(FireMode::SemiAuto),
        group::LAUNCHER => Some(FireMode::Manual),
        _ => None,
    }
}

/// The measured preset buzz frequency (Hz) of each full-auto weapon, from the
/// 1.0.2.1 test log (2026-12-22). Used when the dynamic measurement is off or
/// has not measured yet, if the per-weapon preset option is on.
pub(crate) fn full_auto_hz(hash: u32) -> Option<u8> {
    Some(match hash {
        0x58A6_DAA2 => 15, // Klose K17 MCD (877 rpm)
        0x241C_85A2 => 16, // Wortham W-10 (930 rpm)
        0x78F7_8BAD => 12, // AdB PD-90 (705 rpm)
        0x5EA6_E528 => 15, // BZI Vatra (922 rpm)
        0x42A2_194A => 15, // Schlamm DW-9 (922 rpm)
        0x817F_229B => 14, // Zhang Wu Type 9 (814 rpm)
        0x6231_5124 => 5,  // Kozlov KVGA-12 (222 rpm, pad minimum 5 Hz)
        0x298D_4E30 => 10, // Duke 556 (589 rpm)
        0x01B4_2DD9 => 10, // Kozlov Hind (610 rpm)
        0x5DD5_E66D => 10, // Kozlov KZ-59 (600 rpm)
        0xD20C_3144 => 10, // AdB FRA (606 rpm)
        0xB371_B958 => 10, // Vom Feuer VF-G1 (603 rpm)
        0x9B87_7501 => 10, // Vom Feuer VF5 (595 rpm)
        0xEDDA_1BF8 => 11, // Vom Feuer VF5C (637 rpm)
        0xD188_2243 => 10, // AdB M350 (606 rpm)
        0xF2FB_85F4 => 10, // Goodwin LMG 6 (611 rpm)
        _ => return None,
    })
}

/// A gun's name for the log: the catalog's, else its hash.
pub(crate) fn label(hash: u32) -> String {
    match of(hash) {
        Some((name, _)) => name.to_owned(),
        None => format!("weapon {hash:#010x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_modes() {
        assert_eq!(of(0x58A6_DAA2), Some(("Klose K17 MCD", FireMode::FullAuto)));
        assert_eq!(of(0x5875_B5DC), Some(("Klose K17", FireMode::SemiAuto)));
        assert_eq!(of(0xACBF_3E81).unwrap().1, FireMode::SemiAuto, "marksman rifle is semi-auto");
        assert_eq!(of(0x3B20_9582).unwrap().1, FireMode::Burst);
        assert_eq!(of(0x73C0_E6BD).unwrap().1, FireMode::Manual);
        assert_eq!(of(0x1234_5678), None);
        assert_eq!(mode_of(0x58A6_DAA2, group::PISTOL), Some(FireMode::FullAuto));
        assert_eq!(mode_of(0x1234_5678, group::SMG), Some(FireMode::FullAuto));
        assert_eq!(mode_of(0x1234_5678, group::RIFLE), Some(FireMode::SemiAuto));
        assert_eq!(mode_of(0x1234_5678, group::MELEE), None);
        assert!(GUNS.windows(2).all(|w| w[0].0 < w[1].0), "table sorted for binary search");
        assert_eq!(GUNS.iter().filter(|g| g.2 == FireMode::FullAuto).count(), 16);
        assert_eq!(GUNS.iter().filter(|g| g.2 == FireMode::SemiAuto).count(), 22);
        assert_eq!(GUNS.iter().filter(|g| g.2 == FireMode::Burst).count(), 3);
        assert_eq!(GUNS.iter().filter(|g| g.2 == FireMode::Manual).count(), 16);
        assert_eq!(full_auto_hz(0x58A6_DAA2), Some(15));
        assert_eq!(full_auto_hz(0x241C_85A2), Some(16));
        assert_eq!(full_auto_hz(0x6231_5124), Some(5));
        assert_eq!(full_auto_hz(0x5875_B5DC), None, "semi-auto has no full-auto preset");
        assert!(GUNS.iter().filter(|g| g.2 == FireMode::FullAuto).all(|g| full_auto_hz(g.0).is_some()), "every full-auto gun has a preset");
    }
}
