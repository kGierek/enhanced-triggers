//! State of the title's item interaction, such as drinking from a can or a bottle or taking pills, read from the script
//! each frame on foot. Of food and drinks only the moment is felt in which they are opened: haptics/opening.rs looks for it after the
//! title has replaced the model of the item.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::haptics::{items, measure, opening};
use crate::vh::Api;

/// GET_ITEM_INTERACTION_STATE (ped) -> hash of the state's name, 0: no interaction; GET_ITEM_INTERACTION_ITEM_ID (ped,
/// 0) -> hash; _GET_ITEM_INTERACTION_PROP_ENTITY (ped, 0) -> entity; GET_ENTITY_MODEL (entity) -> hash.
const STATE: u64 = 0x390A_1492_955C_235D;
const ITEM: u64 = 0x442F_F77C_7FBB_DA3B;
const PROP: u64 = 0x58EB_2497_FA5F_EFF1;
const MODEL: u64 = 0x6DEF_2C9A_2589_560C;

/// Maximum number of log lines.
const LINES: u32 = 200;

struct States {
    state: u32,
    /// Start of the current state (ms).
    since: u64,
    /// Model of the item; 0: not known.
    model: u64,
    lines: u32,
}

impl States {
    const NEW: Self = Self { state: 0, since: 0, model: 0, lines: 0 };

    /// Processes a frame at `at` (ms). If the state has changed, returns the previous one and its length (ms).
    fn step(&mut self, at: u64, state: u32) -> Option<(u32, u64)> {
        if state == self.state {
            return None;
        }
        let was = (self.state, at.saturating_sub(self.since));
        (self.state, self.since) = (state, at);
        Some(was)
    }

    /// The model of the item in this frame (0: not known, or no interaction). Whether another one has replaced it during the
    /// interaction, as when a can or a bottle is opened.
    fn opens(&mut self, state: u32, model: u64) -> bool {
        if state == 0 {
            self.model = 0;
            return false;
        }
        if model == 0 {
            return false;
        }
        let was = std::mem::replace(&mut self.model, model);
        was != 0 && was != model
    }
}

/// Whether an interaction with an item was running in the last frame.
static RUNS: AtomicBool = AtomicBool::new(false);

pub(crate) fn runs() -> bool {
    RUNS.load(Relaxed)
}

/// Called by small.rs each frame on foot.
pub(crate) fn poll(api: &Api, ped: [u64; 2]) {
    static STATES: Mutex<States> = Mutex::new(States::NEW);
    if !api.has(STATE) {
        return;
    }
    let mut states = STATES.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a plain query.
    let at = unsafe { GetTickCount64() };
    let state = api.ask(STATE, &ped)[0] as u32;
    RUNS.store(state != 0, Relaxed);
    let model = if state != 0 && api.has(PROP) && api.has(MODEL) {
        let prop = api.ask(PROP, &[ped[0], ped[1], 0]);
        if prop == [0; 2] { 0 } else { api.ask(MODEL, &prop)[0] }
    } else {
        0
    };
    if states.opens(state, model) {
        opening::opened();
        if measure::ON && states.lines <= LINES {
            tracing::info!("items: another model in the state {state:08X}, {:.2} s after its start: {model:#x}", at.saturating_sub(states.since) as f32 / 1000.0);
        }
    }
    let Some((was, lasted)) = states.step(at, state) else { return };
    items::state(states.state);
    states.lines += 1;
    if measure::ON && states.lines <= LINES {
        let ask = |id: u64, cells: &[u64]| if api.has(id) { api.ask(id, cells) } else { [0; 2] };
        let prop = ask(PROP, &[ped[0], ped[1], 0]);
        let model = if prop == [0; 2] { 0 } else { ask(MODEL, &prop)[0] };
        tracing::info!("items: state {:08X} after {was:08X}, which was {:.2} s; item {:08X}, model {model:#x}", states.state, lasted as f32 / 1000.0, ask(ITEM, &[ped[0], ped[1], 0])[0] as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOLD: u32 = 0x11;
    const DRINK: u32 = 0x22;

    #[test]
    fn a_state_is_reported_once_with_its_length() {
        let mut states = States::NEW;
        assert_eq!([(0, HOLD), (500, HOLD), (2000, DRINK), (5000, 0), (5100, 0)].map(|(at, state)| states.step(at, state)), [Some((0, 0)), None, Some((HOLD, 2000)), Some((DRINK, 3000)), None]);
    }

    #[test]
    fn an_item_is_opened_as_its_model_is_replaced() {
        let mut states = States::NEW;
        // Taken, held, not known for a moment, opened, put away; then another one, which is open already.
        let frames = [(HOLD, 5), (HOLD, 5), (DRINK, 0), (DRINK, 5), (DRINK, 6), (HOLD, 6), (0, 0), (HOLD, 6), (HOLD, 6)];
        assert_eq!(frames.map(|(state, model)| states.opens(state, model)), [false, false, false, false, true, false, false, false, false]);
    }
}
