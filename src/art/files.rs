//! The small drawings, by their names.

macro_rules! files {
    ($($name:literal),* $(,)?) => { &[$(($name, include_bytes!(concat!($name, ".png")))),*] };
}

pub(super) const FILES: &[(&str, &[u8])] = files![
    "left", "right", "open-pink", "open-cyan", "open-white", "star-pink", "star-cyan", "star-white", "cross", "square", "ring", "triangle", "disc",
];
