use crate::actions::{self, ACTION_MAP};
use crate::managers::audio::AudioRecordingManager;
use crate::settings::{ShortcutActivation, ENTER_BINDING};
use crate::take_queue::{EnterAfter, TAKES};
use log::{debug, error, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

const DEBOUNCE: Duration = Duration::from_millis(30);
const RELEASE_GRACE: Duration = Duration::from_millis(50);
/// The Enter shortcut let go sooner than this was a tap, as on the phone.
const ENTER_TAP: Duration = Duration::from_millis(300);

/// Recording phase events for windows that follow along (onboarding's Try it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum RecordingPhase {
    /// Recording began.
    Started,
    /// The key came up before the hold threshold (or the binding toggles):
    /// recording stays on until the next press.
    Locked,
    /// Recording ended; transcription follows.
    Stopped,
    /// The session was cancelled.
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct RecordingStateEvent {
    pub phase: RecordingPhase,
}

fn emit_recording_phase(app: &AppHandle, phase: RecordingPhase) {
    if let Err(e) = (RecordingStateEvent { phase }).emit(app) {
        warn!("Failed to emit recording state {phase:?}: {e}");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PttAction {
    Passthrough,
    DeferRelease,
    CancelRelease,
}

/// A key-up deferred by `RELEASE_GRACE` so a synthesized X11 auto-repeat
/// press can cancel it (#1539). When the grace elapses the hold is resolved
/// by [`CoordinatorState::finish_hold`].
struct PendingRelease {
    binding_id: String,
    hotkey_string: String,
    deadline: Instant,
    /// When the key actually went up. The hold duration is measured to this
    /// instant, not to the grace expiry.
    released_at: Instant,
    /// Holds at least this long stop recording; shorter ones lock it on.
    /// Push-to-talk passes zero so every release stops.
    hold_threshold: Duration,
}

/// Bookkeeping for the key press that started the current recording.
struct Hold {
    pressed_at: Instant,
    /// Recording outlives the key: the next press stops it, releases are
    /// ignored. Always set for toggle; set for hold-or-toggle once a release
    /// has been classified as a tap.
    locked: bool,
}

/// The microphone's lifecycle. Takes already recorded are worked on beside it
/// (see `take_queue.rs`), so the next one can start at any time.
#[derive(Debug, PartialEq, Eq)]
enum Stage {
    Idle,
    Recording(String), // binding_id
}

/// A keyboard/signal edge for a transcribe binding.
struct InputEvent {
    binding_id: String,
    hotkey_string: String,
    is_pressed: bool,
    mode: ShortcutActivation,
    /// Hold-or-toggle: minimum press duration that counts as a hold.
    hold_threshold: Duration,
    /// External triggers (SIGUSR2, CLI flags) rather than physical keys.
    /// They fire on every edge by design and must never be debounced —
    /// dropping one desyncs toggle parity and wedges recording on.
    external: bool,
    /// When the sender observed the edge, not when the coordinator thread
    /// dequeues it. The coordinator executes `Effect::Start` inline, and the
    /// first activation after startup spends hundreds of milliseconds
    /// initializing the microphone; a release queued behind that block must
    /// still be measured from the real key-up, or a short tap classifies as
    /// a hold and the just-started recording stops with zero samples
    /// (#2089). The loop passes this as the `now` of `on_input`.
    received_at: Instant,
}

impl InputEvent {
    /// The hold duration at or above which a release stops recording.
    fn effective_hold_threshold(&self) -> Duration {
        match self.mode {
            ShortcutActivation::HoldOrToggle => self.hold_threshold,
            // Every release stops; toggle never defers releases at all.
            ShortcutActivation::PushToTalk | ShortcutActivation::Toggle => Duration::ZERO,
        }
    }
}

/// A side effect decided by [`CoordinatorState`]; the coordinator thread is
/// the only executor. Keeping decisions pure lets tests drive the exact
/// production transitions without a Tauri `AppHandle` or real timers.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Start {
        binding_id: String,
        hotkey_string: String,
    },
    Stop {
        binding_id: String,
        hotkey_string: String,
    },
}

/// Commands processed sequentially by the coordinator thread.
enum Command {
    Input(InputEvent),
    /// The Enter shortcut's key went down or up.
    Enter {
        is_pressed: bool,
        at: Instant,
    },
    Cancel {
        recording_was_active: bool,
    },
    /// A take has been worked out. `enter`: Enter is still to follow it.
    ProcessingFinished {
        enter: bool,
    },
}

/// Decide whether a key-up should be deferred (so auto-repeat can cancel it)
/// or a key-down cancels a deferred release. `hold_to_talk` is whether a
/// release currently ends the session: true for push-to-talk and for an
/// unlocked hold-or-toggle session, false for toggle and a locked session.
/// `held_binding` is the binding whose key we believe is down: the one
/// recording.
fn classify_ptt_event(
    pending_release_binding: Option<&str>,
    is_pressed: bool,
    hold_to_talk: bool,
    binding_id: &str,
    held_binding: Option<&str>,
) -> PttAction {
    if !hold_to_talk {
        return PttAction::Passthrough;
    }

    if is_pressed {
        if pending_release_binding == Some(binding_id) {
            PttAction::CancelRelease
        } else {
            PttAction::Passthrough
        }
    } else if held_binding == Some(binding_id) && pending_release_binding.is_none() {
        PttAction::DeferRelease
    } else {
        PttAction::Passthrough
    }
}

/// Pure lifecycle state machine: owns every transition decision (release
/// grace, hold-vs-tap classification, debounce, cancel). Produces [`Effect`]s instead of touching
/// the app, so unit tests exercise the real production logic.
///
/// All three activation modes run through one machine. A recording starts on
/// key-down in every mode; what differs is how it ends:
///
/// * push-to-talk — every release stops (hold threshold of zero)
/// * toggle — releases are ignored, the next press stops (locked from the start)
/// * hold-or-toggle — a release after a long hold stops; a release after a
///   short tap locks the session, and the next press stops
struct CoordinatorState {
    stage: Stage,
    hold: Option<Hold>,
    last_press: Option<Instant>,
    pending_release: Option<PendingRelease>,
    /// Takes recorded and not worked out yet.
    working: usize,
    /// Enter ended the recording while this binding's key was still down. Its
    /// repeats start nothing until it has gone up; when it last did.
    still_down: Option<(String, Option<Instant>)>,
    /// When the Enter shortcut's key last went up, to tell a held key's
    /// repeats from new presses.
    enter_released: Option<Instant>,
    enter_hold: Option<EnterHold>,
}

/// The Enter shortcut's key, down while nothing else was recorded. It records
/// from the first moment, but shows it only once it can't be a tap any more.
struct EnterHold {
    pressed_at: Instant,
    /// Its recording runs.
    recording: bool,
    /// Held long enough to be no tap.
    shown: bool,
    released_at: Option<Instant>,
}

/// What the user lets the Enter shortcut do besides pressing the key.
#[derive(Clone, Copy, Debug)]
struct EnterOptions {
    /// Holding it talks.
    hold: bool,
    /// Pressed while a tapped recording runs, the next one starts.
    keep_listening: bool,
}

/// What the Enter shortcut leads to. It works as volume down does on the phone.
#[derive(Debug, PartialEq, Eq)]
enum EnterAction {
    /// The key went down: records, without a sign of it yet.
    Listen,
    /// Held: shows that it records.
    Show,
    /// Held, but the recording couldn't begin: tries again, and says why not.
    ListenAloud,
    /// A tap: only the key, after the words still worked out.
    Tap,
    /// Held and let go: ends the recording; Enter follows its words, if any.
    Send(Effect),
    /// Ends the talk shortcut's recording; Enter follows its words. With
    /// `go_on` a new recording for that binding listens until the next press.
    Finish {
        effect: Effect,
        go_on: Option<String>,
    },
    /// Nothing to do.
    None,
}

impl CoordinatorState {
    fn new() -> Self {
        Self {
            stage: Stage::Idle,
            hold: None,
            last_press: None,
            pending_release: None,
            working: 0,
            still_down: None,
            enter_released: None,
            enter_hold: None,
        }
    }

    fn on_enter(&mut self, is_pressed: bool, now: Instant, options: EnterOptions) -> EnterAction {
        if !is_pressed {
            self.enter_released = Some(now);
            if let Some(hold) = &mut self.enter_hold {
                hold.released_at.get_or_insert(now);
            }
            return EnterAction::None;
        }
        // X11 repeats a held key as a release and a press right behind it.
        if let Some(hold) = &mut self.enter_hold {
            hold.released_at = None;
            return EnterAction::None;
        }
        if self
            .enter_released
            .is_some_and(|t| now.saturating_duration_since(t) < RELEASE_GRACE)
        {
            return EnterAction::None;
        }
        match &self.stage {
            Stage::Idle if !options.hold => EnterAction::Tap,
            Stage::Idle => {
                self.enter_hold = Some(EnterHold {
                    pressed_at: now,
                    recording: true,
                    shown: false,
                    released_at: None,
                });
                self.record_for_enter(now);
                EnterAction::Listen
            }
            Stage::Recording(id) => {
                let id = id.clone();
                let go_on = (options.keep_listening && self.is_locked()).then(|| id.clone());
                if self.pending_release.take().is_none() && !self.is_locked() {
                    self.still_down = Some((id.clone(), None));
                }
                EnterAction::Finish {
                    effect: self.begin_processing(id, "enter".to_string()),
                    go_on,
                }
            }
        }
    }

    fn record_for_enter(&mut self, pressed_at: Instant) {
        self.stage = Stage::Recording(ENTER_BINDING.to_string());
        self.hold = Some(Hold {
            pressed_at,
            locked: false,
        });
    }

    fn is_recording_for_enter(&self) -> bool {
        matches!(&self.stage, Stage::Recording(id) if id == ENTER_BINDING)
    }

    /// When the Enter key's hold is to be looked at again.
    fn enter_deadline(&self) -> Option<Instant> {
        let hold = self.enter_hold.as_ref()?;
        match hold.released_at {
            Some(at) => Some(at + RELEASE_GRACE),
            None if !hold.shown => Some(hold.pressed_at + ENTER_TAP),
            None => None,
        }
    }

    /// [`Self::enter_deadline`] has come.
    fn on_enter_deadline(&mut self) -> EnterAction {
        let Some(hold) = &mut self.enter_hold else {
            return EnterAction::None;
        };
        let Some(released_at) = hold.released_at else {
            hold.shown = true;
            if hold.recording {
                return EnterAction::Show;
            }
            if self.stage != Stage::Idle {
                return EnterAction::None; // the talk shortcut records meanwhile
            }
            hold.recording = true;
            let pressed_at = hold.pressed_at;
            self.record_for_enter(pressed_at);
            return EnterAction::ListenAloud;
        };
        let tap = released_at.saturating_duration_since(hold.pressed_at) < ENTER_TAP;
        self.enter_hold = None;
        let recording = self.is_recording_for_enter();
        if recording && !tap {
            return EnterAction::Send(
                self.begin_processing("transcribe".to_string(), "enter".to_string()),
            );
        }
        if recording {
            self.stage = Stage::Idle;
            self.hold = None;
        }
        if tap {
            EnterAction::Tap
        } else {
            EnterAction::None
        }
    }

    /// Whether the Enter key's recording actually began.
    fn on_enter_start_result(&mut self, started: bool) {
        if started {
            return;
        }
        if let Some(hold) = &mut self.enter_hold {
            hold.recording = false;
        }
        if self.is_recording_for_enter() {
            self.stage = Stage::Idle;
            self.hold = None;
        }
    }

    /// Deadline of the deferred release, if any — drives `recv_timeout`.
    fn grace_deadline(&self) -> Option<Instant> {
        self.pending_release.as_ref().map(|p| p.deadline)
    }

    /// Whether the recording outlives the key, so releases are ignored and the
    /// next press ends it.
    fn is_locked(&self) -> bool {
        self.hold.as_ref().is_some_and(|h| h.locked)
    }

    /// Whether a recording is running for as long as its key is down.
    fn is_held(&self) -> bool {
        matches!(self.stage, Stage::Recording(_)) && !self.is_locked()
    }

    /// Whether this is the key Enter ended a recording under, still down: X11
    /// repeats it as a release and a press right behind it.
    fn is_still_down(&mut self, input: &InputEvent, now: Instant) -> bool {
        let Some((id, released)) = &mut self.still_down else {
            return false;
        };
        if input.external || *id != input.binding_id {
            return false;
        }
        if !input.is_pressed {
            *released = Some(now);
            return true;
        }
        if released.is_none_or(|t| now.saturating_duration_since(t) < RELEASE_GRACE) {
            *released = None;
            return true;
        }
        self.still_down = None;
        false
    }

    /// A recording is running and outlives its key (a tap, or toggle mode).
    fn is_recording_locked(&self) -> bool {
        matches!(self.stage, Stage::Recording(_)) && self.hold.as_ref().is_some_and(|h| h.locked)
    }

    fn on_input(&mut self, input: InputEvent, now: Instant) -> Option<Effect> {
        if self.is_still_down(&input, now) {
            return None;
        }
        let pending_release_binding = self
            .pending_release
            .as_ref()
            .map(|pending| pending.binding_id.as_str());
        let held_binding = match &self.stage {
            Stage::Recording(id) => Some(id.as_str()),
            Stage::Idle => None,
        };
        let hold_to_talk = input.mode != ShortcutActivation::Toggle && !self.is_locked();

        match classify_ptt_event(
            pending_release_binding,
            input.is_pressed,
            hold_to_talk,
            &input.binding_id,
            held_binding,
        ) {
            PttAction::CancelRelease => {
                self.pending_release = None;
                return None;
            }
            PttAction::DeferRelease => {
                self.pending_release = Some(PendingRelease {
                    hold_threshold: input.effective_hold_threshold(),
                    binding_id: input.binding_id,
                    hotkey_string: input.hotkey_string,
                    deadline: now + RELEASE_GRACE,
                    released_at: now,
                });
                return None;
            }
            PttAction::Passthrough => {}
        }

        // Debounce rapid-fire press events (key repeat / double-tap).
        // Releases in the hold modes are deferred above to absorb X11 auto-repeat.
        // External triggers are exempt: each one is a deliberate edge from the
        // user's own integration, and dropping it desyncs toggle parity.
        if input.is_pressed && !input.external {
            if self
                .last_press
                .is_some_and(|t| now.duration_since(t) < DEBOUNCE)
            {
                debug!("Debounced press for '{}'", input.binding_id);
                return None;
            }
            self.last_press = Some(now);
        }

        if input.is_pressed {
            match &self.stage {
                Stage::Idle => {
                    // Toggle never ends on a release: locked from the start.
                    let locked = input.mode == ShortcutActivation::Toggle;
                    return Some(self.begin_recording(
                        input.binding_id,
                        input.hotkey_string,
                        now,
                        locked,
                    ));
                }
                Stage::Recording(id) if id == &input.binding_id => {
                    // A locked session ends on the next press. In toggle mode
                    // every press ends it, even if the recording began under a
                    // hold mode (the setting changed mid-recording) — otherwise
                    // nothing but Escape could stop it.
                    if self.is_locked() || input.mode == ShortcutActivation::Toggle {
                        return Some(self.begin_processing(input.binding_id, input.hotkey_string));
                    }
                    // The key is still held (its release will end this
                    // recording), so a repeated press means nothing.
                    debug!("Ignoring press for '{}': key is held", input.binding_id);
                }
                _ => debug!(
                    "Ignoring press for '{}': another binding is recording",
                    input.binding_id
                ),
            }
        } else if hold_to_talk
            && matches!(&self.stage, Stage::Recording(id) if id == &input.binding_id)
        {
            // A release that was not deferred (one is already pending for this
            // binding): resolve it immediately rather than dropping it.
            let threshold = input.effective_hold_threshold();
            return self.finish_hold(input.binding_id, input.hotkey_string, now, threshold);
        }
        None
    }

    /// The `RELEASE_GRACE` window elapsed with no cancelling press arriving:
    /// resolve the deferred release against the live recording.
    fn on_grace_expired(&mut self) -> Option<Effect> {
        let pending = self.pending_release.take()?;
        match &self.stage {
            Stage::Recording(id) if *id == pending.binding_id => self.finish_hold(
                pending.binding_id,
                pending.hotkey_string,
                pending.released_at,
                pending.hold_threshold,
            ),
            _ => None,
        }
    }

    /// The key that started the current recording has been released for real.
    /// A hold at least `threshold` long stops recording; anything shorter was a
    /// tap, which locks the session on until the next press.
    fn finish_hold(
        &mut self,
        binding_id: String,
        hotkey_string: String,
        released_at: Instant,
        threshold: Duration,
    ) -> Option<Effect> {
        let held = self
            .hold
            .as_ref()
            .map(|h| released_at.saturating_duration_since(h.pressed_at))
            // No hold bookkeeping means we cannot tell a tap from a hold;
            // stopping is the safe reading (it is what push-to-talk always did).
            .unwrap_or(Duration::MAX);
        if held >= threshold {
            return Some(self.begin_processing(binding_id, hotkey_string));
        }
        if let Some(hold) = &mut self.hold {
            debug!("Tap ({held:?}) for '{binding_id}': recording locked on until the next press");
            hold.locked = true;
        }
        None
    }

    fn on_cancel(&mut self, recording_was_active: bool) {
        self.pending_release = None;
        // Takes already recorded report back themselves.
        if recording_was_active || matches!(self.stage, Stage::Recording(_)) {
            if self.is_recording_for_enter() {
                self.enter_hold = None;
            }
            self.stage = Stage::Idle;
            self.hold = None;
        }
    }

    fn on_processing_finished(&mut self) {
        self.working = self.working.saturating_sub(1);
    }

    /// Reconcile the optimistic `Stage::Recording` after the executor reports
    /// whether recording actually began (microphone access can be denied).
    fn on_start_result(&mut self, binding_id: &str, started: bool) {
        if !started && matches!(&self.stage, Stage::Recording(id) if id == binding_id) {
            self.stage = Stage::Idle;
            self.hold = None;
        }
    }

    /// Optimistic transition to `Recording`; rolled back via
    /// [`CoordinatorState::on_start_result`] if the effect fails to start
    /// recording for real.
    fn begin_recording(
        &mut self,
        binding_id: String,
        hotkey_string: String,
        pressed_at: Instant,
        locked: bool,
    ) -> Effect {
        self.stage = Stage::Recording(binding_id.clone());
        self.hold = Some(Hold { pressed_at, locked });
        Effect::Start {
            binding_id,
            hotkey_string,
        }
    }

    fn begin_processing(&mut self, binding_id: String, hotkey_string: String) -> Effect {
        self.stage = Stage::Idle;
        self.hold = None;
        self.working += 1;
        Effect::Stop {
            binding_id,
            hotkey_string,
        }
    }
}

/// Serialises all transcription lifecycle events through a single thread
/// to eliminate race conditions between keyboard shortcuts, signals, and
/// the async transcribe-paste pipeline. The thread is a thin shell: it
/// transports commands to the pure [`CoordinatorState`] and executes the
/// returned [`Effect`]s.
pub struct TranscriptionCoordinator {
    tx: Sender<Command>,
}

pub fn is_transcribe_binding(id: &str) -> bool {
    id == "transcribe" || id == "transcribe_with_post_process"
}

impl TranscriptionCoordinator {
    pub fn new(app: AppHandle) -> Self {
        let (tx, rx) = mpsc::channel();

        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut state = CoordinatorState::new();

                loop {
                    TALK_KEY_HELD.store(state.is_held(), Ordering::SeqCst);
                    let next = [state.grace_deadline(), state.enter_deadline()]
                        .into_iter()
                        .flatten()
                        .min();
                    let cmd = if let Some(deadline) = next {
                        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                            Ok(cmd) => cmd,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if state.enter_deadline() == Some(deadline) {
                                    let action = state.on_enter_deadline();
                                    run_enter(&app, &mut state, action, deadline);
                                    continue;
                                }
                                let was_locked = state.is_recording_locked();
                                if let Some(effect) = state.on_grace_expired() {
                                    run_effect(&app, &mut state, effect);
                                }
                                if !was_locked && state.is_recording_locked() {
                                    emit_recording_phase(&app, RecordingPhase::Locked);
                                }
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match rx.recv() {
                            Ok(cmd) => cmd,
                            Err(_) => break,
                        }
                    };

                    // A key pressed after the Enter key's time was up, but
                    // read only now (starting the microphone takes a while).
                    let pressed = match &cmd {
                        Command::Input(input) if input.is_pressed => Some(input.received_at),
                        Command::Enter { at, .. } => Some(*at),
                        _ => None,
                    };
                    while let Some((at, due)) = pressed.zip(state.enter_deadline()) {
                        if due > at {
                            break;
                        }
                        let action = state.on_enter_deadline();
                        run_enter(&app, &mut state, action, due);
                    }

                    let was_locked = state.is_recording_locked();
                    match cmd {
                        Command::Input(input) => {
                            // Hold durations are measured edge-to-edge via the
                            // sender's stamp, so time spent blocked in a prior
                            // effect (first-activation mic init) cannot turn a
                            // tap into a hold (#2089).
                            let now = input.received_at;
                            if let Some(effect) = state.on_input(input, now) {
                                run_effect(&app, &mut state, effect);
                            }
                        }
                        Command::Enter { is_pressed, at } => {
                            let action = state.on_enter(is_pressed, at, enter_options(&app));
                            run_enter(&app, &mut state, action, at);
                        }
                        Command::Cancel {
                            recording_was_active,
                        } => {
                            // A cancel while transcribing ends the take too.
                            let busy = recording_was_active || state.working > 0;
                            state.on_cancel(recording_was_active);
                            if busy {
                                emit_recording_phase(&app, RecordingPhase::Cancelled);
                            }
                        }
                        Command::ProcessingFinished { enter } => {
                            // Not taken along with the words: nothing was
                            // said, or it came just after they were sent off.
                            if enter {
                                press_enter(&app);
                            }
                            state.on_processing_finished();
                        }
                    }
                    if !was_locked && state.is_recording_locked() {
                        emit_recording_phase(&app, RecordingPhase::Locked);
                    }
                }
                debug!("Transcription coordinator exited");
            }));
            if let Err(e) = result {
                error!("Transcription coordinator panicked: {e:?}");
            }
        });

        Self { tx }
    }

    /// Send a keyboard input event for a transcribe binding. `hold_threshold`
    /// only matters for [`ShortcutActivation::HoldOrToggle`].
    pub fn send_input(
        &self,
        binding_id: &str,
        hotkey_string: &str,
        is_pressed: bool,
        mode: ShortcutActivation,
        hold_threshold: Duration,
    ) {
        self.send(
            binding_id,
            hotkey_string,
            is_pressed,
            mode,
            hold_threshold,
            false,
        );
    }

    /// The Enter shortcut's key went down or up.
    pub fn send_enter(&self, is_pressed: bool) {
        let at = Instant::now();
        if self.tx.send(Command::Enter { is_pressed, at }).is_err() {
            warn!("Transcription coordinator channel closed");
        }
    }

    /// The shortcuts are being let go: a key still down won't be seen going up,
    /// so it counts as released now. Nothing where releases don't matter.
    pub fn release_held_keys(&self, settings: &crate::settings::AppSettings) {
        for id in ["transcribe", "transcribe_with_post_process"] {
            self.send_input(
                id,
                "released",
                false,
                settings.shortcut_activation,
                Duration::from_millis(settings.hold_threshold_ms),
            );
        }
        self.send_enter(false);
    }

    /// Send an external trigger (SIGUSR2, CLI flag). Always a toggle press,
    /// always exempt from debounce — see [`InputEvent::external`].
    pub fn send_external_input(&self, binding_id: &str, source: &str) {
        self.send(
            binding_id,
            source,
            true,
            ShortcutActivation::Toggle,
            Duration::ZERO,
            true,
        );
    }

    fn send(
        &self,
        binding_id: &str,
        hotkey_string: &str,
        is_pressed: bool,
        mode: ShortcutActivation,
        hold_threshold: Duration,
        external: bool,
    ) {
        if self
            .tx
            .send(Command::Input(InputEvent {
                binding_id: binding_id.to_string(),
                hotkey_string: hotkey_string.to_string(),
                is_pressed,
                mode,
                hold_threshold,
                external,
                received_at: Instant::now(),
            }))
            .is_err()
        {
            warn!("Transcription coordinator channel closed");
        }
    }

    pub fn notify_cancel(&self, recording_was_active: bool) {
        if self
            .tx
            .send(Command::Cancel {
                recording_was_active,
            })
            .is_err()
        {
            warn!("Transcription coordinator channel closed");
        }
    }

    pub fn notify_processing_finished(&self, enter: bool) {
        if self.tx.send(Command::ProcessingFinished { enter }).is_err() {
            warn!("Transcription coordinator channel closed");
        }
    }
}

/// Whether Enter is to follow the words of the recording now being stopped.
static ENTER_ENDS_TAKE: Mutex<EnterAfter> = Mutex::new(EnterAfter::No);

fn enter_ends_take(enter: EnterAfter) {
    *ENTER_ENDS_TAKE.lock().unwrap_or_else(|e| e.into_inner()) = enter;
}

/// Whether Enter is to follow the words of the recording now being stopped;
/// asked once per take.
pub fn enter_ended_take() -> EnterAfter {
    std::mem::take(&mut *ENTER_ENDS_TAKE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A recording runs for as long as its key is down.
static TALK_KEY_HELD: AtomicBool = AtomicBool::new(false);

/// Whether keys pressed while this shortcut is down would mix with it.
fn has_modifier(shortcut: &str) -> bool {
    shortcut.split('+').any(|key| {
        let key = key.trim().to_lowercase();
        [
            "ctrl", "control", "alt", "option", "shift", "super", "meta", "win", "cmd", "command",
            "fn",
        ]
        .iter()
        .any(|name| key == *name || key.starts_with(&format!("{name}_")))
            || key.ends_with("_left")
            || key.ends_with("_right")
    })
}

/// Waits while the talk shortcut is held down for the next take, if keys sent
/// meanwhile would mix with its own (Ctrl+Space held makes a paste's
/// Shift+Insert a Ctrl+Shift+Insert).
pub fn wait_for_talk_keys(app: &AppHandle, cancelled: impl Fn() -> bool) {
    let mixes = crate::settings::get_settings(app)
        .bindings
        .iter()
        .any(|(id, binding)| {
            (is_transcribe_binding(id) || id == ENTER_BINDING)
                && has_modifier(&binding.current_binding)
        });
    while mixes && TALK_KEY_HELD.load(Ordering::SeqCst) && !cancelled() {
        thread::sleep(Duration::from_millis(20));
    }
}

/// Presses Enter in the focused window, after a paste still going on.
fn press_enter(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || {
        // A paste just handed to its own thread takes its turn first.
        thread::sleep(Duration::from_millis(30));
        match crate::clipboard::press_enter(app.clone()) {
            Ok(()) => crate::clipboard::play_sent_sound(&app, true),
            Err(e) => warn!("Enter shortcut: {e}"),
        }
    });
}

fn enter_options(app: &AppHandle) -> EnterOptions {
    let settings = crate::settings::get_settings(app);
    EnterOptions {
        hold: settings.enter_hold,
        keep_listening: settings.enter_keeps_listening,
    }
}

/// Carries out what the Enter shortcut led to at `at`.
fn run_enter(app: &AppHandle, state: &mut CoordinatorState, action: EnterAction, at: Instant) {
    match action {
        EnterAction::Listen => {
            TALK_KEY_HELD.store(true, Ordering::SeqCst);
            actions::start_quietly();
            let started = start(app, "transcribe", "enter");
            if !started {
                actions::quiet_start_failed();
            }
            state.on_enter_start_result(started);
        }
        EnterAction::Show => {
            actions::reveal_quiet_take(app);
            emit_recording_phase(app, RecordingPhase::Started);
        }
        EnterAction::ListenAloud => {
            TALK_KEY_HELD.store(true, Ordering::SeqCst);
            let started = start(app, "transcribe", "enter");
            state.on_enter_start_result(started);
            if started {
                emit_recording_phase(app, RecordingPhase::Started);
            }
        }
        EnterAction::Tap => {
            // It belongs after the words being worked out, if there are any.
            if state.working == 0 || !TAKES.enter_after_latest() {
                press_enter(app);
            }
            // After the key, which needn't wait for the microphone to close.
            actions::drop_quiet_take(app);
        }
        EnterAction::Send(effect) => {
            actions::reveal_quiet_take(app); // if there was no time to yet
            enter_ends_take(EnterAfter::Words);
            run_effect(app, state, effect);
        }
        EnterAction::Finish { effect, go_on } => {
            enter_ends_take(EnterAfter::Always);
            run_effect(app, state, effect);
            if let Some(binding_id) = go_on {
                let effect = state.begin_recording(binding_id, "enter".to_string(), at, true);
                run_effect(app, state, effect);
            }
        }
        EnterAction::None => {}
    }
}

fn run_effect(app: &AppHandle, state: &mut CoordinatorState, effect: Effect) {
    match effect {
        Effect::Start {
            binding_id,
            hotkey_string,
        } => {
            // Until the state says better: a paste must not slip in meanwhile.
            TALK_KEY_HELD.store(true, Ordering::SeqCst);
            let started = start(app, &binding_id, &hotkey_string);
            state.on_start_result(&binding_id, started);
            if started {
                emit_recording_phase(app, RecordingPhase::Started);
            }
        }
        Effect::Stop {
            binding_id,
            hotkey_string,
        } => {
            stop(app, &binding_id, &hotkey_string);
            emit_recording_phase(app, RecordingPhase::Stopped);
        }
    }
}

/// Execute a start effect; returns whether recording actually began, so the
/// state machine can roll back its optimistic transition on failure.
fn start(app: &AppHandle, binding_id: &str, hotkey_string: &str) -> bool {
    let Some(action) = ACTION_MAP.get(binding_id) else {
        warn!("No action in ACTION_MAP for '{binding_id}'");
        return false;
    };
    action.start(app, binding_id, hotkey_string);
    let recording = app
        .try_state::<Arc<AudioRecordingManager>>()
        .is_some_and(|a| a.is_recording());
    if !recording {
        debug!("Start for '{binding_id}' did not begin recording; staying idle");
    }
    recording
}

fn stop(app: &AppHandle, binding_id: &str, hotkey_string: &str) {
    let Some(action) = ACTION_MAP.get(binding_id) else {
        warn!("No action in ACTION_MAP for '{binding_id}'");
        return;
    };
    action.stop(app, binding_id, hotkey_string);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_release_while_recording_defers_release() {
        assert_eq!(
            classify_ptt_event(None, false, true, "transcribe", Some("transcribe")),
            PttAction::DeferRelease
        );
    }

    #[test]
    fn push_to_talk_press_matching_pending_release_cancels_release() {
        assert_eq!(
            classify_ptt_event(
                Some("transcribe"),
                true,
                true,
                "transcribe",
                Some("transcribe")
            ),
            PttAction::CancelRelease
        );
    }

    const PHONE: EnterOptions = EnterOptions {
        hold: true,
        keep_listening: true,
    };

    fn enter(state: &mut CoordinatorState, is_pressed: bool, at: Instant) -> EnterAction {
        state.on_enter(is_pressed, at, PHONE)
    }

    fn after(now: Instant, ms: u64) -> Instant {
        now + Duration::from_millis(ms)
    }

    #[test]
    fn enter_ends_a_held_recording_and_waits_for_its_words() {
        let mut state = CoordinatorState::new();
        let now = Instant::now();
        state.on_input(ptt_input(true), now);
        assert!(matches!(
            enter(&mut state, true, now),
            EnterAction::Finish {
                effect: Effect::Stop { .. },
                go_on: None
            }
        ));
        assert_eq!((&state.stage, state.working), (&Stage::Idle, 1));
        // The talk key, still down, repeats and then comes up: nothing new.
        for i in 1..5 {
            let at = after(now, 500 + i * 30);
            assert!(state.on_input(ptt_input(false), at).is_none());
            assert!(state.on_input(ptt_input(true), at).is_none());
        }
        let up = after(now, 1000);
        assert!(state.on_input(ptt_input(false), up).is_none());
        assert_eq!((&state.stage, state.working), (&Stage::Idle, 1));
        // Its own key coming up neither.
        assert_eq!(enter(&mut state, false, now), EnterAction::None);
        // The next real press talks again.
        assert!(matches!(
            state.on_input(ptt_input(true), after(up, 200)),
            Some(Effect::Start { .. })
        ));
    }

    #[test]
    fn enter_while_a_tapped_recording_runs_goes_on_listening() {
        for keep_listening in [true, false] {
            let mut state = CoordinatorState::new();
            let now = Instant::now();
            state.begin_recording("transcribe".into(), String::new(), now, true);
            let options = EnterOptions {
                hold: true,
                keep_listening,
            };
            let EnterAction::Finish { go_on, .. } = state.on_enter(true, now, options) else {
                panic!("it ends the recording");
            };
            assert_eq!(go_on.is_some(), keep_listening);
        }
    }

    #[test]
    fn a_short_press_of_enter_is_only_the_key() {
        let mut state = CoordinatorState::new();
        let now = Instant::now();
        assert_eq!(enter(&mut state, true, now), EnterAction::Listen);
        state.on_enter_start_result(true);
        assert_eq!(enter(&mut state, false, after(now, 100)), EnterAction::None);
        assert_eq!(state.enter_deadline(), Some(after(now, 150)));
        assert_eq!(state.on_enter_deadline(), EnterAction::Tap);
        assert_eq!((&state.stage, state.working), (&Stage::Idle, 0));
        assert_eq!(state.enter_deadline(), None);
    }

    #[test]
    fn holding_enter_talks_and_sends() {
        let mut state = CoordinatorState::new();
        let now = Instant::now();
        enter(&mut state, true, now);
        state.on_enter_start_result(true);
        assert_eq!(state.enter_deadline(), Some(after(now, 300)));
        assert_eq!(state.on_enter_deadline(), EnterAction::Show);
        assert_eq!(state.enter_deadline(), None);
        // X11 repeats a held key as releases and presses.
        for i in 0..5 {
            let at = after(now, 500 + i * 30);
            assert_eq!(enter(&mut state, false, at), EnterAction::None);
            assert_eq!(enter(&mut state, true, at), EnterAction::None);
        }
        enter(&mut state, false, after(now, 2000));
        assert!(matches!(
            state.on_enter_deadline(),
            EnterAction::Send(Effect::Stop { .. })
        ));
        assert_eq!((&state.stage, state.working), (&Stage::Idle, 1));
    }

    #[test]
    fn enter_is_still_the_key_when_nothing_can_be_recorded() {
        let mut state = CoordinatorState::new();
        let now = Instant::now();
        enter(&mut state, true, now);
        state.on_enter_start_result(false);
        assert_eq!(state.stage, Stage::Idle);
        enter(&mut state, false, after(now, 100));
        assert_eq!(state.on_enter_deadline(), EnterAction::Tap);
        // Held, it tries again so that the user hears why not.
        let now = after(now, 1000);
        enter(&mut state, true, now);
        state.on_enter_start_result(false);
        assert_eq!(state.on_enter_deadline(), EnterAction::ListenAloud);
        state.on_enter_start_result(false);
        enter(&mut state, false, after(now, 900));
        assert_eq!(state.on_enter_deadline(), EnterAction::None);
        assert_eq!(state.stage, Stage::Idle);
    }

    #[test]
    fn enter_that_may_not_be_held_presses_at_once() {
        let mut state = CoordinatorState::new();
        let now = Instant::now();
        let options = EnterOptions {
            hold: false,
            keep_listening: true,
        };
        assert_eq!(state.on_enter(true, now, options), EnterAction::Tap);
        assert_eq!(state.stage, Stage::Idle);
        assert_eq!(state.enter_deadline(), None);
    }

    #[test]
    fn toggle_mode_press_and_release_pass_through() {
        assert_eq!(
            classify_ptt_event(
                Some("transcribe"),
                true,
                false,
                "transcribe",
                Some("transcribe")
            ),
            PttAction::Passthrough
        );
        assert_eq!(
            classify_ptt_event(None, false, false, "transcribe", Some("transcribe")),
            PttAction::Passthrough
        );
    }

    #[test]
    fn press_for_different_binding_than_pending_release_passes_through() {
        assert_eq!(
            classify_ptt_event(
                Some("transcribe"),
                true,
                true,
                "transcribe_with_post_process",
                Some("transcribe")
            ),
            PttAction::Passthrough
        );
    }

    #[test]
    fn press_matching_pending_release_cancels_without_recording_state() {
        assert_eq!(
            classify_ptt_event(Some("transcribe"), true, true, "transcribe", None),
            PttAction::CancelRelease
        );
    }

    // ---------------------------------------------------------------------
    // Sequence-level regression coverage for issue #1539.
    //
    // Under X11 key auto-repeat, holding a push-to-talk key does not emit one
    // long press. It emits the initial press followed by a stream of
    // synthesized release/press pairs, then a single genuine release on key-up.
    // Before the fix, every synthesized release passed straight through and
    // stopped recording, so holding the key "rapidly toggled" recording on and
    // off. The fix defers each release for a short grace window and cancels it
    // when the matching auto-repeat press arrives.
    //
    // The unit tests above assert the classifiers in isolation. The harness
    // below drives the real `CoordinatorState` through whole event sequences
    // — the same `on_input` / `on_grace_expired` handlers the coordinator
    // thread runs — so a burst can be exercised deterministically without a
    // Tauri AppHandle or real timers, and the tests can never drift from the
    // production transitions.
    // ---------------------------------------------------------------------

    const BINDING: &str = "transcribe";

    #[derive(Clone, Copy)]
    enum Ev {
        /// A key-down event (real initial press or a synthesized auto-repeat press).
        Press,
        /// A key-up event (synthesized auto-repeat release or the genuine key-up).
        Release,
        /// The `RELEASE_GRACE` window elapsed with no cancelling press arriving.
        Grace,
    }

    struct DriveResult {
        starts: u32,
        stops: u32,
        stage: Stage,
    }

    fn ptt_input(is_pressed: bool) -> InputEvent {
        InputEvent {
            binding_id: BINDING.to_string(),
            hotkey_string: BINDING.to_string(),
            is_pressed,
            mode: ShortcutActivation::PushToTalk,
            hold_threshold: Duration::ZERO,
            external: false,
            received_at: Instant::now(),
        }
    }

    /// Feeds an event sequence to a real [`CoordinatorState`] the way the
    /// coordinator thread would; effects are counted instead of executed.
    fn drive(events: &[Ev]) -> DriveResult {
        let mut state = CoordinatorState::new();
        let mut clock = Instant::now();
        let mut starts = 0u32;
        let mut stops = 0u32;

        for ev in events {
            // Auto-repeat events arrive a few ms apart, well inside DEBOUNCE.
            clock += Duration::from_millis(5);

            let effect = match ev {
                Ev::Grace => state.on_grace_expired(),
                Ev::Press | Ev::Release => {
                    state.on_input(ptt_input(matches!(ev, Ev::Press)), clock)
                }
            };
            match effect {
                Some(Effect::Start { .. }) => starts += 1,
                Some(Effect::Stop { .. }) => stops += 1,
                None => {}
            }
        }

        DriveResult {
            starts,
            stops,
            stage: state.stage,
        }
    }

    /// Initial press plus several synthesized release/press pairs, as X11 emits
    /// while a push-to-talk key is held down.
    fn autorepeat_burst() -> Vec<Ev> {
        let mut events = vec![Ev::Press];
        for _ in 0..6 {
            events.push(Ev::Release);
            events.push(Ev::Press);
        }
        events
    }

    /// Regression for #1539: a burst of X11 auto-repeat release/press pairs must
    /// not stop recording. Before the fix the first synthesized release stopped
    /// recording immediately (stops == 1, stage left Recording), which produced
    /// the rapid on/off toggling. With the fix the releases are coalesced and
    /// recording stays continuously active for the whole burst.
    #[test]
    fn x11_autorepeat_burst_does_not_toggle_recording() {
        let result = drive(&autorepeat_burst());
        assert_eq!(result.starts, 1, "recording should start exactly once");
        assert_eq!(
            result.stops, 0,
            "synthesized auto-repeat releases must not stop recording mid-burst"
        );
        assert_eq!(
            result.stage,
            Stage::Recording(BINDING.to_string()),
            "recording must remain active across the entire auto-repeat burst"
        );
    }

    /// Complements the burst test: once the key is genuinely released and the
    /// grace window elapses with no re-press, recording stops exactly once. This
    /// proves the debounce only coalesces synthesized releases and does not wedge
    /// the coordinator or swallow the real key-up.
    #[test]
    fn genuine_release_after_grace_stops_recording_once() {
        let mut events = autorepeat_burst();
        events.push(Ev::Release); // genuine key-up
        events.push(Ev::Grace); // grace window elapses, no cancelling press
        let result = drive(&events);
        assert_eq!(result.starts, 1, "recording should start exactly once");
        assert_eq!(
            result.stops, 1,
            "a genuine release should stop recording exactly once"
        );
        assert_eq!(result.stage, Stage::Idle);
    }

    fn toggle_input(external: bool) -> InputEvent {
        toggle_input_for(BINDING, external)
    }

    fn toggle_input_for(binding_id: &str, external: bool) -> InputEvent {
        InputEvent {
            binding_id: binding_id.to_string(),
            hotkey_string: binding_id.to_string(),
            is_pressed: true,
            mode: ShortcutActivation::Toggle,
            hold_threshold: Duration::ZERO,
            external,
            received_at: Instant::now(),
        }
    }

    /// External triggers fire on every edge by design (e.g. SIGUSR2 sent on
    /// both key press and release). Two edges inside the debounce window must
    /// both be honoured, or the parity desyncs and recording wedges on.
    #[test]
    fn external_edges_inside_debounce_window_are_not_dropped() {
        let mut state = CoordinatorState::new();
        let now = Instant::now();

        let effect = state.on_input(toggle_input(true), now);
        assert!(matches!(effect, Some(Effect::Start { .. })));

        let effect = state.on_input(toggle_input(true), now + Duration::from_millis(5));
        assert!(
            matches!(effect, Some(Effect::Stop { .. })),
            "second external edge inside DEBOUNCE must stop the recording"
        );
        assert_eq!((&state.stage, state.working), (&Stage::Idle, 1));
    }

    /// Physical keyboard presses keep the debounce: a repeat inside the window
    /// is still dropped and recording stays active.
    #[test]
    fn keyboard_press_inside_debounce_window_is_still_dropped() {
        let mut state = CoordinatorState::new();
        let now = Instant::now();

        let effect = state.on_input(toggle_input(false), now);
        assert!(matches!(effect, Some(Effect::Start { .. })));

        let effect = state.on_input(toggle_input(false), now + Duration::from_millis(5));
        assert!(
            effect.is_none(),
            "keyboard repeat inside DEBOUNCE must be debounced"
        );
        assert_eq!(state.stage, Stage::Recording(BINDING.to_string()));
    }

    /// If the start effect fails to begin recording (e.g. microphone access
    /// denied), the optimistic transition rolls back to idle.
    #[test]
    fn failed_start_rolls_back_to_idle() {
        let mut state = CoordinatorState::new();

        let effect = state.on_input(ptt_input(true), Instant::now());
        assert!(matches!(effect, Some(Effect::Start { .. })));

        state.on_start_result(BINDING, false);
        assert_eq!(state.stage, Stage::Idle);
    }

    // ---------------------------------------------------------------------
    // Hold-or-toggle (the combined mode from #147) and the two legacy modes,
    // driven through the real machine on a synthetic clock. Recording starts
    // on key-down in every mode; the tests pin how each mode ends it.
    // ---------------------------------------------------------------------

    const HOLD_THRESHOLD: Duration = Duration::from_millis(300);

    fn input(mode: ShortcutActivation, is_pressed: bool) -> InputEvent {
        InputEvent {
            binding_id: BINDING.to_string(),
            hotkey_string: BINDING.to_string(),
            is_pressed,
            mode,
            hold_threshold: HOLD_THRESHOLD,
            external: false,
            received_at: Instant::now(),
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Hold-or-toggle: a key held past the threshold is push-to-talk — the
    /// (deferred) release stops recording.
    #[test]
    fn hold_or_toggle_long_hold_stops_on_release() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        assert!(matches!(
            state.on_input(input(mode, true), t0),
            Some(Effect::Start { .. })
        ));
        assert!(state.on_input(input(mode, false), t0 + ms(800)).is_none());
        assert!(
            matches!(state.on_grace_expired(), Some(Effect::Stop { .. })),
            "an 800ms hold must stop when its release grace elapses"
        );
        assert_eq!((&state.stage, state.working), (&Stage::Idle, 1));
    }

    /// Hold-or-toggle: a tap keeps recording (locked on); the next press stops.
    #[test]
    fn hold_or_toggle_tap_locks_recording_until_next_press() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        assert!(matches!(
            state.on_input(input(mode, true), t0),
            Some(Effect::Start { .. })
        ));
        assert!(state.on_input(input(mode, false), t0 + ms(120)).is_none());
        assert!(
            state.on_grace_expired().is_none(),
            "a 120ms tap must not stop recording"
        );
        assert_eq!(state.stage, Stage::Recording(BINDING.to_string()));
        assert!(state.is_locked());

        // Seconds later the user presses again to finish.
        assert!(matches!(
            state.on_input(input(mode, true), t0 + ms(5000)),
            Some(Effect::Stop { .. })
        ));
        assert_eq!((&state.stage, state.working), (&Stage::Idle, 1));
        // The release of that stopping press starts nothing.
        assert!(state.on_input(input(mode, false), t0 + ms(5080)).is_none());
        assert_eq!(state.stage, Stage::Idle);
    }

    /// Regression for #2089: the first activation after startup blocks the
    /// coordinator thread in `Effect::Start` while the microphone initializes
    /// (~400ms in the report). A short tap whose release is queued behind
    /// that block must still classify as a tap. The loop therefore measures
    /// the hold from the sender's `received_at` stamps (edge-to-edge), never
    /// from its own dequeue time; this drives the machine with exactly those
    /// stamps. Before the fix the release was stamped at dequeue — after the
    /// init — so a 150ms tap measured past the 300ms threshold, the
    /// just-started recording stopped on the spot, and the transcription
    /// came back empty.
    #[test]
    fn auto_mode_tap_survives_first_activation_start_latency() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        let mut press = input(mode, true);
        press.received_at = t0;
        assert!(matches!(
            state.on_input(press, t0),
            Some(Effect::Start { .. })
        ));

        // The user taps: the key really goes up 150ms in, while the
        // coordinator is still blocked initializing the microphone. The
        // release carries the edge time, not the much later dequeue time.
        let mut release = input(mode, false);
        release.received_at = t0 + ms(150);
        assert!(state.on_input(release, t0 + ms(150)).is_none());
        assert!(
            state.on_grace_expired().is_none(),
            "a 150ms tap measured edge-to-edge must not stop the recording"
        );
        assert_eq!(state.stage, Stage::Recording(BINDING.to_string()));
        assert!(state.is_locked(), "the tap must lock the session on");

        // The next press — long after the drain of that empty start — is what
        // ends the session, per tap semantics.
        let mut stop_press = input(mode, true);
        stop_press.received_at = t0 + ms(5000);
        assert!(matches!(
            state.on_input(stop_press, t0 + ms(5000)),
            Some(Effect::Stop { .. })
        ));
    }

    /// Hold-or-toggle: a locked session ignores stray releases — only a press
    /// ends it.
    #[test]
    fn hold_or_toggle_locked_session_ignores_release() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        state.on_input(input(mode, true), t0);
        state.on_input(input(mode, false), t0 + ms(100));
        assert!(state.on_grace_expired().is_none());
        assert!(state.is_locked());

        assert!(state.on_input(input(mode, false), t0 + ms(900)).is_none());
        assert!(
            state.grace_deadline().is_none(),
            "no release may be deferred once locked"
        );
        assert_eq!(state.stage, Stage::Recording(BINDING.to_string()));
    }

    /// Hold-or-toggle: while the key is genuinely held, extra presses do not
    /// stop the recording (that is the release's job).
    #[test]
    fn hold_or_toggle_press_while_held_is_ignored() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        state.on_input(input(mode, true), t0);
        assert!(state.on_input(input(mode, true), t0 + ms(400)).is_none());
        assert_eq!(state.stage, Stage::Recording(BINDING.to_string()));
        assert!(!state.is_locked());
    }

    /// Hold-or-toggle under X11 auto-repeat: the synthesized release/press
    /// pairs must not be misread as taps. The hold is measured from the
    /// original key-down to the genuine key-up.
    #[test]
    fn hold_or_toggle_autorepeat_burst_is_one_long_hold() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();
        let mut clock = t0;

        assert!(matches!(
            state.on_input(input(mode, true), clock),
            Some(Effect::Start { .. })
        ));
        // ~600ms of auto-repeat pairs a few ms apart.
        for _ in 0..60 {
            clock += ms(5);
            assert!(state.on_input(input(mode, false), clock).is_none());
            clock += ms(5);
            assert!(state.on_input(input(mode, true), clock).is_none());
            assert!(
                state.grace_deadline().is_none(),
                "auto-repeat press must cancel the deferred release"
            );
        }
        assert!(!state.is_locked(), "no tap may be classified mid-burst");

        clock += ms(5);
        assert!(state.on_input(input(mode, false), clock).is_none());
        assert!(
            matches!(state.on_grace_expired(), Some(Effect::Stop { .. })),
            "the genuine release after a ~600ms hold must stop recording"
        );
    }

    /// Toggle: releases never stop, the next press does. (Toggle is the
    /// combined machine with the session locked from the start.)
    #[test]
    fn toggle_mode_ignores_release_and_stops_on_next_press() {
        let mode = ShortcutActivation::Toggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        assert!(matches!(
            state.on_input(input(mode, true), t0),
            Some(Effect::Start { .. })
        ));
        assert!(state.is_locked());
        assert!(state.on_input(input(mode, false), t0 + ms(100)).is_none());
        assert!(
            state.grace_deadline().is_none(),
            "toggle never defers releases"
        );
        assert!(state.on_input(input(mode, false), t0 + ms(3000)).is_none());
        assert!(matches!(
            state.on_input(input(mode, true), t0 + ms(4000)),
            Some(Effect::Stop { .. })
        ));
    }

    /// Push-to-talk: even a very short press stops on release — there is no
    /// tap-to-lock in this mode (hold threshold of zero).
    #[test]
    fn push_to_talk_short_press_still_stops_on_release() {
        let mode = ShortcutActivation::PushToTalk;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        assert!(matches!(
            state.on_input(input(mode, true), t0),
            Some(Effect::Start { .. })
        ));
        assert!(state.on_input(input(mode, false), t0 + ms(40)).is_none());
        assert!(matches!(
            state.on_grace_expired(),
            Some(Effect::Stop { .. })
        ));
    }

    /// Cancel (Escape) during a locked hold-or-toggle session resets cleanly so
    /// the next press starts a fresh recording rather than stopping a dead one.
    #[test]
    fn hold_or_toggle_cancel_clears_locked_session() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        state.on_input(input(mode, true), t0);
        state.on_input(input(mode, false), t0 + ms(100));
        assert!(state.on_grace_expired().is_none());
        assert!(state.is_locked());

        state.on_cancel(true);
        assert_eq!(state.stage, Stage::Idle);
        assert!(!state.is_locked());
        assert!(matches!(
            state.on_input(input(mode, true), t0 + ms(2000)),
            Some(Effect::Start { .. })
        ));
    }

    /// Switching to toggle while an unlocked hold recording is running must not
    /// strand it: in toggle mode a press always stops.
    #[test]
    fn toggle_press_stops_recording_started_as_hold() {
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();

        state.on_input(input(ShortcutActivation::HoldOrToggle, true), t0);
        assert!(!state.is_locked());
        assert!(matches!(
            state.on_input(input(ShortcutActivation::Toggle, true), t0 + ms(2000)),
            Some(Effect::Stop { .. })
        ));
    }

    // ---------------------------------------------------------------------
    // The next take while earlier ones are still worked on.
    // ---------------------------------------------------------------------

    fn speak(state: &mut CoordinatorState, from: Instant) {
        let mode = ShortcutActivation::HoldOrToggle;
        assert!(
            matches!(
                state.on_input(input(mode, true), from),
                Some(Effect::Start { .. })
            ),
            "a press must record at once, whatever is still worked on"
        );
        assert!(state.on_input(input(mode, false), from + ms(800)).is_none());
        assert!(matches!(
            state.on_grace_expired(),
            Some(Effect::Stop { .. })
        ));
    }

    #[test]
    fn takes_said_one_after_another_all_record() {
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();
        speak(&mut state, t0);
        speak(&mut state, t0 + ms(1000));
        speak(&mut state, t0 + ms(2000));
        assert_eq!(state.working, 3);
        assert_eq!(state.stage, Stage::Idle);
    }

    #[test]
    fn an_earlier_take_finishing_leaves_the_recording_alone() {
        let mode = ShortcutActivation::HoldOrToggle;
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();
        speak(&mut state, t0);
        state.on_input(input(mode, true), t0 + ms(1000));
        state.on_processing_finished();
        assert_eq!(state.stage, Stage::Recording(BINDING.to_string()));
        assert!(state.on_input(input(mode, false), t0 + ms(1800)).is_none());
        assert!(matches!(
            state.on_grace_expired(),
            Some(Effect::Stop { .. })
        ));
        assert_eq!(state.working, 1);
    }

    #[test]
    fn cancelling_a_recording_leaves_earlier_takes_working() {
        let mut state = CoordinatorState::new();
        let t0 = Instant::now();
        speak(&mut state, t0);
        state.on_input(ptt_input(true), t0 + ms(1000));
        state.on_cancel(true);
        assert_eq!(state.stage, Stage::Idle);
        assert_eq!(state.working, 1);
        state.on_processing_finished();
        assert_eq!(state.working, 0);
    }

    #[test]
    fn shortcuts_with_modifiers_are_told_apart() {
        for shortcut in ["ctrl+space", "alt_right", "Super", "option_left+a"] {
            assert!(has_modifier(shortcut), "{shortcut}");
        }
        for shortcut in ["Pause", "f9", "space"] {
            assert!(!has_modifier(shortcut), "{shortcut}");
        }
    }
}
