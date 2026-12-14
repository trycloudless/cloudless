//! Choosing which slot to overwrite and which to read.
//!
//! Each storage has three slots written round-robin. A failed or torn write
//! damages at most the slot being written, so two good snapshots remain. Slots
//! are ordered by the server's `generated_at` in the root, never by the device
//! clock or storage timestamps.

use chrono::{DateTime, Utc};

use super::names::Slot;

/// What a writer or reader found when it read one slot's root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    /// No root object.
    Missing,
    /// A root exists but does not decode (damaged, foreign key, unknown version).
    Invalid,
    /// A root decoded and authenticated.
    Valid { generated_at: DateTime<Utc> },
}

/// The slot a writer should overwrite: the first missing or invalid slot, else
/// the valid slot with the oldest `generated_at` (lowest index on a tie).
///
/// `states[i]` is the state of `Slot::ALL[i]`.
pub fn choose_slot_to_write(states: &[SlotState; 3]) -> Slot {
    let mut oldest: Option<(Slot, DateTime<Utc>)> = None;
    for (slot, state) in Slot::ALL.into_iter().zip(states) {
        match state {
            SlotState::Missing | SlotState::Invalid => return slot,
            SlotState::Valid { generated_at } => {
                if oldest.is_none_or(|(_, t)| *generated_at < t) {
                    oldest = Some((slot, *generated_at));
                }
            }
        }
    }
    oldest.map_or(Slot::ALL[0], |(slot, _)| slot)
}

/// Valid slots, newest `generated_at` first (lowest index on a tie). A reader
/// tries them in this order and falls back when a slot's parts do not match.
pub fn read_order(states: &[SlotState; 3]) -> Vec<Slot> {
    let mut valid: Vec<(Slot, DateTime<Utc>)> = Slot::ALL
        .into_iter()
        .zip(states)
        .filter_map(|(slot, state)| match state {
            SlotState::Valid { generated_at } => Some((slot, *generated_at)),
            SlotState::Missing | SlotState::Invalid => None,
        })
        .collect();
    valid.sort_by(|(a_slot, a_t), (b_slot, b_t)| b_t.cmp(a_t).then(a_slot.cmp(b_slot)));
    valid.into_iter().map(|(slot, _)| slot).collect()
}

/// The newest valid slot, or `None` when no slot has a valid root.
pub fn choose_slot_to_read(states: &[SlotState; 3]) -> Option<Slot> {
    read_order(states).into_iter().next()
}
