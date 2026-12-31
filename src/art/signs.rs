//! The neon signs on the wall at the left of the menu, one for each section: a pistol with its trigger, a flamingo, a glass at the bar, and
//! the arrow of a motel, which points at the settings.
//!
//! A sign consists of glass tubes that are bent into lines. They are drawn at the size that is needed, so the signs are sharp in every window.

/// The colours of a tube: its light, the light around it, and its middle.
pub(super) struct Gas {
    pub tube: [f32; 3],
    pub around: [f32; 3],
    pub core: [f32; 3],
}

const PINK: Gas = Gas { tube: [255.0, 79.0, 166.0], around: [255.0, 45.0, 149.0], core: [255.0, 230.0, 243.0] };
const TURQUOISE: Gas = Gas { tube: [56.0, 220.0, 234.0], around: [34.0, 211.0, 230.0], core: [234.0, 255.0, 255.0] };
const ORANGE: Gas = Gas { tube: [255.0, 176.0, 77.0], around: [255.0, 138.0, 31.0], core: [255.0, 243.0, 223.0] };
const GREEN: Gas = Gas { tube: [125.0, 255.0, 154.0], around: [53.0, 224.0, 106.0], core: [239.0, 255.0, 242.0] };
const YELLOW: Gas = Gas { tube: [255.0, 224.0, 77.0], around: [255.0, 194.0, 31.0], core: [255.0, 251.0, 224.0] };

/// A tube: its gas, its width, and its line, as in the paths of SVG with the commands M, L and C. A point is a bulb.
pub(super) type Tube = (&'static Gas, f32, &'static str);

/// The middle of a sign on the wall, in units of the panel, and the units of one of its own.
pub(super) const MIDDLE: [f32; 2] = [152.0, 500.0];
pub(super) const SIZE: f32 = 1.19;

const TRIGGERS: &[Tube] = &[
    (&TURQUOISE, 6.0, "M44 132L176 132C180 132 182 134 182 138L182 160L112 160"),
    (&TURQUOISE, 6.0, "M44 132L38 122L52 122L58 132"),
    (&TURQUOISE, 6.0, "M44 132C36 136 36 146 44 152C52 158 52 164 48 176L34 226C32 234 36 238 42 238L70 238C76 238 78 236 80 230L92 186"),
    (&TURQUOISE, 6.0, "M92 186L118 186C126 186 130 180 130 172L130 160"),
    (&PINK, 5.0, "M108 160C112 168 110 176 104 182"),
    (&TURQUOISE, 4.0, "M62 144L104 144"),
    (&TURQUOISE, 4.0, "M160 132L160 122L170 122L170 132"),
    (&ORANGE, 5.0, "M196 146L206 146M192 128L200 118M192 164L200 174"),
];
const HAPTICS: &[Tube] = &[
    (&PINK, 6.0, "M50 74C46 62 50 48 62 42C80 33 98 46 95 68C92 92 58 100 56 132C54 160 84 178 118 172C150 166 172 142 184 110C164 122 146 114 126 116C108 118 96 128 92 142"),
    (&PINK, 6.0, "M104 146C120 134 142 136 162 134"),
    (&PINK, 6.0, "M116 173L116 276"),
    (&PINK, 6.0, "M134 169L146 214L118 236"),
    (&PINK, 4.0, "M72 60L72 60"),
    (&ORANGE, 5.0, "M50 74C52 84 48 92 42 98C40 88 42 80 50 74"),
    (&TURQUOISE, 5.0, "M58 282C72 274 84 290 98 282C112 274 124 290 138 282C152 274 164 290 176 282"),
    (&TURQUOISE, 5.0, "M84 300C96 293 106 307 118 300C130 293 140 307 150 300"),
];
const LIGHT_BAR: &[Tube] = &[
    (&TURQUOISE, 6.0, "M30 78L178 78L104 176L30 78"),
    (&TURQUOISE, 6.0, "M104 176L104 280"),
    (&TURQUOISE, 6.0, "M66 284C80 279 128 279 142 284"),
    (&PINK, 5.0, "M53 108L155 108"),
    (&GREEN, 5.0, "M109 130C109 136.1 104.1 141 98 141C91.9 141 87 136.1 87 130C87 123.9 91.9 119 98 119C104.1 119 109 123.9 109 130"),
    (&ORANGE, 5.0, "M108 122L152 46"),
    (&PINK, 5.0, "M126 52C136 34 160 34 176 58C160 52 142 48 126 52"),
    (&PINK, 3.5, "M66 126L66 126M80 140L80 140M118 142L118 142"),
];
const SETTINGS: &[Tube] = &[
    (&PINK, 6.0, "M150 56C70 50 34 84 34 134C34 184 74 212 128 208L128 236L190 186L128 136L128 164C98 166 80 154 80 134C80 112 104 100 150 104L150 56"),
    (&YELLOW, 9.0, "M130 79L130 79M106 80L106 80M84 87L84 87M66 101L66 101M57 121L57 121M57 145L57 145M66 166L66 166M84 180L84 180M106 186L106 186M130 187L130 187M152 187L152 187"),
    (&TURQUOISE, 5.0, "M40 262L184 262"),
    (&TURQUOISE, 5.0, "M62 278L162 278"),
];

/// The signs by the names of the scenes.
pub(super) const SIGNS: [(&str, &[Tube]); 4] = [("triggers", TRIGGERS), ("haptics", HAPTICS), ("lightbar", LIGHT_BAR), ("settings", SETTINGS)];

/// The lines of a path as straight pieces, each from one point to another.
pub(super) fn lines(path: &str) -> Vec<[f32; 4]> {
    const PARTS: u8 = 16;
    let (mut out, mut at) = (Vec::new(), [0.0f32; 2]);
    for step in path.split_inclusive(|c: char| c.is_ascii_alphabetic()).collect::<Vec<_>>().windows(2) {
        let command = step[0].chars().last().unwrap_or(' ');
        let numbers: Vec<f32> = step[1].trim_end_matches(|c: char| c.is_ascii_alphabetic()).split_ascii_whitespace().filter_map(|n| n.parse().ok()).collect();
        for part in numbers.chunks_exact(if command == 'C' { 6 } else { 2 }) {
            let to = [part[part.len() - 2], part[part.len() - 1]];
            match command {
                'L' => out.push([at[0], at[1], to[0], to[1]]),
                'C' => {
                    let from = at;
                    for i in 1..=PARTS {
                        let t = f32::from(i) / f32::from(PARTS);
                        let u = 1.0 - t;
                        let next: [f32; 2] = std::array::from_fn(|k| u * u * u * from[k] + 3.0 * t * u * u * part[k] + 3.0 * t * t * u * part[2 + k] + t * t * t * to[k]);
                        out.push([at[0], at[1], next[0], next[1]]);
                        at = next;
                    }
                }
                _ => {}
            }
            at = to;
        }
    }
    out
}
