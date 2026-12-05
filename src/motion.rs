//! Motion playback, transitions, priorities, and timeline events.

use crate::{
    json::{
        Motion3, MotionCurve, MotionReference, MotionUserData, apply_motion_fade,
        motion_fade_in_weight, motion_fade_out_weight, parameter_curve_fade_weight,
    },
    runtime::ModelRuntime,
};
use std::{fs, path::Path, sync::Arc};

#[derive(Debug, Clone)]
pub struct MotionPlayer {
    motion: Arc<Motion3>,
    time: f32,
    elapsed: f64,
    weight: f32,
    looping: bool,
    loop_fade_in: bool,
    finished: bool,
    fade_in: f32,
    fade_out: f32,
    stop_at: Option<f64>,
    events: Vec<MotionUserData>,
    started: bool,
    sound: Option<String>,
}

impl MotionPlayer {
    pub fn new(motion: Motion3) -> Self {
        Self::from_shared(Arc::new(motion))
    }

    /// Shares immutable motion curves between players.
    pub fn from_shared(motion: Arc<Motion3>) -> Self {
        Self {
            looping: motion.meta().is_looping(),
            loop_fade_in: true,
            fade_in: motion.fade_in_time(),
            fade_out: motion.fade_out_time(),
            motion,
            time: 0.0,
            elapsed: 0.0,
            weight: 1.0,
            finished: false,
            stop_at: None,
            events: Vec::new(),
            started: false,
            sound: None,
        }
    }

    pub fn new_once(motion: Motion3) -> Self {
        Self::with_looping(motion, false)
    }

    pub fn with_looping(motion: Motion3, looping: bool) -> Self {
        let mut player = Self::new(motion);
        player.looping = looping;
        player
    }

    /// Applies model3 fade overrides; the host can play the referenced sound.
    pub fn apply_reference(&mut self, reference: &MotionReference) {
        self.fade_in = reference
            .fade_in_time()
            .unwrap_or(self.motion.fade_in_time());
        self.fade_out = reference
            .fade_out_time()
            .unwrap_or(self.motion.fade_out_time());
        self.sound = reference.sound().map(str::to_owned);
    }

    pub fn motion(&self) -> &Motion3 {
        &self.motion
    }
    pub fn time(&self) -> f32 {
        self.time
    }
    pub fn weight(&self) -> f32 {
        self.weight
    }
    pub fn is_looping(&self) -> bool {
        self.looping
    }

    /// Controls whether each loop fades in again, enabled by default like Cubism.
    pub fn set_loop_fade_in(&mut self, enabled: bool) {
        self.loop_fade_in = enabled;
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    pub fn sound(&self) -> Option<&str> {
        self.sound.as_deref()
    }

    pub fn set_weight(&mut self, weight: f32) {
        if weight.is_finite() {
            self.weight = weight.clamp(0.0, 1.0);
        }
    }

    pub fn set_fade_times(&mut self, fade_in: f32, fade_out: f32) {
        if fade_in.is_finite() && fade_in >= 0.0 {
            self.fade_in = fade_in;
        }
        if fade_out.is_finite() && fade_out >= 0.0 {
            self.fade_out = fade_out;
        }
    }

    pub fn restart(&mut self) {
        self.time = 0.0;
        self.elapsed = 0.0;
        self.finished = false;
        self.stop_at = None;
        self.events.clear();
        self.started = false;
    }

    pub fn start_fade_out(&mut self) {
        if self.stop_at.is_none() {
            self.stop_at = Some(self.elapsed + f64::from(self.fade_out));
            self.finished |= self.fade_out == 0.0;
        }
    }

    /// Drains crossed timeline events, including events across loop boundaries.
    pub fn drain_events(&mut self) -> impl Iterator<Item = MotionUserData> + '_ {
        self.events.drain(..)
    }

    pub fn tick(&mut self, delta_seconds: f32) {
        if self.finished || !delta_seconds.is_finite() || delta_seconds < 0.0 {
            return;
        }
        let duration = f64::from(self.motion.meta().duration());
        let previous = self.elapsed;
        let end = self.end_time();
        self.elapsed = (self.elapsed + f64::from(delta_seconds)).min(end.unwrap_or(f64::MAX));
        if self.looping && duration > 0.0 {
            let first_cycle = (previous / duration).floor() as u64;
            let last_cycle = (self.elapsed / duration).floor() as u64;
            if !self.motion.events().is_empty() {
                for cycle in first_cycle..=last_cycle {
                    self.collect_events(previous, cycle as f64 * duration);
                }
            }
            self.time = (self.elapsed % duration) as f32;
        } else {
            self.collect_events(previous, 0.0);
            self.time = self.elapsed.min(duration) as f32;
        }
        self.started = true;
        self.finished = end.is_some_and(|end| self.elapsed >= end);
    }

    fn collect_events(&mut self, previous: f64, cycle_start: f64) {
        for event in self.motion.events() {
            let time = cycle_start + f64::from(event.time());
            if (time > previous || (!self.started && time == 0.0)) && time <= self.elapsed {
                self.events.push(event.clone());
            }
        }
    }

    fn end_time(&self) -> Option<f64> {
        let natural_end = (!self.looping || self.motion.meta().duration() <= 0.0)
            .then_some(f64::from(self.motion.meta().duration()));
        match (natural_end, self.stop_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn fade_weight(&self) -> f32 {
        let (fade_in, fade_out) = self.fade_weights();
        self.weight * fade_in * fade_out
    }

    fn fade_weights(&self) -> (f32, f32) {
        let elapsed = self.elapsed as f32;
        (
            motion_fade_in_weight(elapsed, self.fade_start_time(), self.fade_in),
            motion_fade_out_weight(
                elapsed,
                self.end_time().map_or(-1.0, |v| v as f32),
                self.fade_out,
            ),
        )
    }

    fn fade_start_time(&self) -> f32 {
        if self.looping && self.loop_fade_in {
            (self.elapsed - f64::from(self.time)) as f32
        } else {
            0.0
        }
    }

    fn curve_weight(&self, curve: &MotionCurve) -> f32 {
        let fade_in = curve.fade_in_time().filter(|v| *v >= 0.0);
        let fade_out = curve.fade_out_time().filter(|v| *v >= 0.0);
        if fade_in.is_none() && fade_out.is_none() {
            return self.fade_weight();
        }
        let (fin, fout) = self.fade_weights();
        parameter_curve_fade_weight(
            self.weight,
            fin,
            fout,
            fade_in,
            fade_out,
            self.elapsed as f32,
            self.fade_start_time(),
            self.end_time().map_or(-1.0, |v| v as f32),
        )
    }

    fn model_curve(&self, id: &str) -> Option<f32> {
        self.motion
            .curves()
            .iter()
            .find(|curve| curve.target() == "Model" && curve.id() == id)
            .and_then(|curve| curve.sample(self.time))
    }

    pub fn affects_parameter(&self, runtime: &ModelRuntime, index: usize) -> bool {
        let Some(id) = runtime.parameter_ids().get(index) else {
            return false;
        };
        self.motion.curves().iter().any(|curve| {
            (curve.target() == "Parameter" && curve.id() == id)
                || (curve.target() == "Model"
                    && runtime.parameter_group_indices(curve.id()).contains(&index))
        })
    }

    pub fn apply(&self, runtime: &mut ModelRuntime) {
        if self.stop_at.is_some() && self.finished {
            return;
        }
        let eye_blink = self.model_curve("EyeBlink");
        let lip_sync = self.model_curve("LipSync");
        if let Some(opacity) = self.model_curve("Opacity") {
            runtime.set_opacity(apply_motion_fade(
                runtime.opacity(),
                opacity,
                self.fade_weight(),
            ));
        }
        for curve in self.motion.curves() {
            let Some(mut sampled) = curve.sample(self.time) else {
                continue;
            };
            match curve.target() {
                "Parameter" => {
                    let Some(index) = runtime.parameter_index(curve.id()) else {
                        continue;
                    };
                    if runtime.parameter_group_indices("EyeBlink").contains(&index) {
                        sampled *= eye_blink.unwrap_or(1.0);
                    }
                    if runtime.parameter_group_indices("LipSync").contains(&index) {
                        sampled += lip_sync.unwrap_or(0.0);
                    }
                    if runtime.parameter_repeats_by_index(index) == Some(true) {
                        sampled = runtime.resolve_parameter_value(index, sampled);
                    }
                    let current = runtime.parameter_values()[index];
                    runtime.set_parameter_by_index(
                        index,
                        apply_motion_fade(current, sampled, self.curve_weight(curve)),
                    );
                }
                "PartOpacity" => {
                    let Some(index) = runtime.part_index(curve.id()) else {
                        continue;
                    };
                    let current = runtime.part_opacity_by_index(index).unwrap_or(1.0);
                    runtime.set_part_opacity_by_index(
                        index,
                        apply_motion_fade(current, sampled, self.curve_weight(curve)),
                    );
                }
                _ => {}
            }
        }
        for (group, value) in [("EyeBlink", eye_blink), ("LipSync", lip_sync)] {
            let Some(value) = value else {
                continue;
            };
            for position in 0..runtime.parameter_group_indices(group).len() {
                let index = runtime.parameter_group_indices(group)[position];
                let id = &runtime.parameter_ids()[index];
                if self
                    .motion
                    .curves()
                    .iter()
                    .any(|curve| curve.target() == "Parameter" && curve.id() == id)
                {
                    continue;
                }
                let current = runtime.parameter_values()[index];
                runtime.set_parameter_by_index(
                    index,
                    apply_motion_fade(current, value, self.fade_weight()),
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MotionPriority {
    Idle,
    Normal,
    Force,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MotionHandle(u64);

#[derive(Debug, Clone, PartialEq)]
pub enum MotionEvent {
    Started {
        handle: MotionHandle,
        sound: Option<String>,
    },
    UserData {
        handle: MotionHandle,
        event: MotionUserData,
    },
    Finished {
        handle: MotionHandle,
        interrupted: bool,
    },
}

#[derive(Debug, Clone)]
struct ActiveMotion {
    handle: MotionHandle,
    priority: MotionPriority,
    player: MotionPlayer,
    interrupted: bool,
    finished_reported: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MotionManager {
    active: Vec<ActiveMotion>,
    events: Vec<MotionEvent>,
    next_handle: u64,
}

impl MotionManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a motion unless a higher priority is active. Accepted motions crossfade.
    pub fn play(&mut self, player: MotionPlayer, priority: MotionPriority) -> Option<MotionHandle> {
        if self.active.iter().any(|motion| {
            !motion.interrupted && !motion.player.is_finished() && motion.priority > priority
        }) {
            return None;
        }
        self.stop_all();
        let handle = MotionHandle(self.next_handle);
        self.next_handle = self.next_handle.wrapping_add(1);
        self.events.push(MotionEvent::Started {
            handle,
            sound: player.sound.clone(),
        });
        self.active.push(ActiveMotion {
            handle,
            priority,
            player,
            interrupted: false,
            finished_reported: false,
        });
        Some(handle)
    }

    pub fn stop_all(&mut self) {
        for motion in &mut self.active {
            if !motion.player.is_finished() {
                motion.interrupted = true;
                motion.player.start_fade_out();
            }
        }
    }

    pub fn tick(&mut self, delta_seconds: f32) {
        self.active.retain(|motion| !motion.finished_reported);
        for motion in &mut self.active {
            motion.player.tick(delta_seconds);
            self.events.extend(
                motion
                    .player
                    .drain_events()
                    .map(|event| MotionEvent::UserData {
                        handle: motion.handle,
                        event,
                    }),
            );
            if motion.player.is_finished() {
                self.events.push(MotionEvent::Finished {
                    handle: motion.handle,
                    interrupted: motion.interrupted,
                });
                motion.finished_reported = true;
            }
        }
    }

    pub fn apply(&self, runtime: &mut ModelRuntime) {
        for motion in &self.active {
            motion.player.apply(runtime);
        }
    }

    pub fn affects_parameter(&self, runtime: &ModelRuntime, index: usize) -> bool {
        self.active.iter().any(|motion| {
            !motion.player.is_finished() && motion.player.affects_parameter(runtime, index)
        })
    }

    pub fn is_empty(&self) -> bool {
        self.active.iter().all(|motion| motion.player.is_finished())
    }

    pub fn drain_events(&mut self) -> impl Iterator<Item = MotionEvent> + '_ {
        self.events.drain(..)
    }
}

pub fn load_motion_player(
    model_dir: impl AsRef<Path>,
    reference: &MotionReference,
) -> Result<MotionPlayer, MotionLoadError> {
    let mut player = MotionPlayer::new(load_motion(model_dir.as_ref().join(reference.file()))?);
    player.apply_reference(reference);
    Ok(player)
}

pub fn load_motion(path: impl AsRef<Path>) -> Result<Motion3, MotionLoadError> {
    let path = path.as_ref();
    let source = fs::read_to_string(path).map_err(|source| MotionLoadError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Motion3::from_json_str(&source).map_err(MotionLoadError::Parse)
}

#[derive(Debug, thiserror::Error)]
pub enum MotionLoadError {
    #[error("failed to read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse motion3: {0}")]
    Parse(#[source] crate::Error),
}
