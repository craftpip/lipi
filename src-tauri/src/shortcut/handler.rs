//! Shared shortcut event handling logic
//!
//! This module contains the common logic for handling shortcut events,
//! used by both the Tauri and handy-keys implementations.

use log::warn;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager};

use crate::actions::ACTION_MAP;
use crate::managers::audio::AudioRecordingManager;
use crate::settings::{first_binding, get_settings, ENTER_BINDING};
use crate::transcription_coordinator::is_transcribe_binding;
use crate::TranscriptionCoordinator;

/// Of the shortcuts that do the same, the one pressed last, by the first one's
/// id.
#[derive(Default)]
struct PressedLast(HashMap<String, String>);

impl PressedLast {
    /// Whether this event counts. With both keys down, only the one pressed
    /// last ends what they do.
    fn counts(&mut self, id: &str, is_pressed: bool) -> bool {
        let first = first_binding(id);
        if is_pressed {
            self.0.insert(first.to_string(), id.to_string());
            return true;
        }
        self.0.get(first).is_none_or(|last| last == id)
    }
}

/// Handle a shortcut event from either implementation.
///
/// This function contains the shared logic for:
/// - Looking up the action in ACTION_MAP
/// - Handling the cancel binding (only fires when recording)
/// - Routing transcribe bindings to the coordinator, which applies the
///   configured activation mode (toggle / push-to-talk / hold-or-toggle)
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `binding_id` - The ID of the binding (e.g., "transcribe", "cancel")
/// * `hotkey_string` - The string representation of the hotkey
/// * `is_pressed` - Whether this is a key press (true) or release (false)
pub fn handle_shortcut_event(
    app: &AppHandle,
    binding_id: &str,
    hotkey_string: &str,
    is_pressed: bool,
) {
    static PRESSED_LAST: Mutex<Option<PressedLast>> = Mutex::new(None);
    let counts = PRESSED_LAST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .counts(binding_id, is_pressed);
    if !counts {
        return;
    }
    let binding_id = first_binding(binding_id);
    let settings = get_settings(app);

    // Transcribe bindings are handled by the coordinator.
    if is_transcribe_binding(binding_id) {
        if let Some(coordinator) = app.try_state::<TranscriptionCoordinator>() {
            coordinator.send_input(
                binding_id,
                hotkey_string,
                is_pressed,
                settings.shortcut_activation,
                std::time::Duration::from_millis(settings.hold_threshold_ms),
            );
        } else {
            warn!("TranscriptionCoordinator is not initialized");
        }
        return;
    }

    // Enter goes there too: it belongs after the words being worked on.
    if binding_id == ENTER_BINDING {
        if let Some(coordinator) = app.try_state::<TranscriptionCoordinator>() {
            coordinator.send_enter(is_pressed);
        }
        return;
    }

    let Some(action) = ACTION_MAP.get(binding_id) else {
        warn!(
            "No action defined in ACTION_MAP for shortcut ID '{}'. Shortcut: '{}', Pressed: {}",
            binding_id, hotkey_string, is_pressed
        );
        return;
    };

    // Cancel binding: only fires when recording and key is pressed
    if binding_id == "cancel" {
        let audio_manager = app.state::<Arc<AudioRecordingManager>>();
        if audio_manager.is_recording() && is_pressed {
            action.start(app, binding_id, hotkey_string);
        }
        return;
    }

    // Remaining bindings (e.g. "test") use simple start/stop on press/release.
    if is_pressed {
        action.start(app, binding_id, hotkey_string);
    } else {
        action.stop(app, binding_id, hotkey_string);
    }
}

#[cfg(test)]
mod tests {
    use super::PressedLast;

    #[test]
    fn with_both_keys_down_the_one_pressed_last_ends_it() {
        let mut keys = PressedLast::default();
        assert!(keys.counts("transcribe", true));
        assert!(keys.counts("transcribe_second", true));
        assert!(!keys.counts("transcribe", false));
        assert!(keys.counts("transcribe_second", false));
    }

    #[test]
    fn talk_and_enter_keys_do_not_mix() {
        let mut keys = PressedLast::default();
        assert!(keys.counts("transcribe", true));
        assert!(keys.counts("enter_second", true));
        assert!(keys.counts("transcribe", false));
        assert!(keys.counts("enter_second", false));
    }
}
