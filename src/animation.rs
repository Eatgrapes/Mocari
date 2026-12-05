//! Optional procedural controllers and a complete model update sequence.

use crate::{ExpressionManager, ModelRuntime, MotionManager};

#[derive(Debug, Clone)]
pub struct EyeBlink {
    elapsed: f32,
    interval: f32,
    closing: f32,
    closed: f32,
    opening: f32,
}

impl Default for EyeBlink {
    fn default() -> Self {
        Self::new(4.0, 0.1, 0.05, 0.15)
    }
}

impl EyeBlink {
    pub fn new(interval: f32, closing: f32, closed: f32, opening: f32) -> Self {
        Self {
            elapsed: 0.0,
            interval: positive(interval, 4.0),
            closing: positive(closing, 0.1),
            closed: positive(closed, 0.05),
            opening: positive(opening, 0.15),
        }
    }

    pub fn trigger(&mut self) {
        self.elapsed = self.interval;
    }

    pub fn update(&mut self, runtime: &mut ModelRuntime, motions: &MotionManager, delta: f32) {
        let duration = self.interval + self.closing + self.closed + self.opening;
        self.elapsed = (self.elapsed + valid_delta(delta)) % duration;
        let time = self.elapsed - self.interval;
        let value = if time <= 0.0 {
            1.0
        } else if time < self.closing {
            1.0 - time / self.closing
        } else if time < self.closing + self.closed {
            0.0
        } else {
            (time - self.closing - self.closed) / self.opening
        };
        for position in 0..runtime.parameter_group_indices("EyeBlink").len() {
            let index = runtime.parameter_group_indices("EyeBlink")[position];
            if !motions.affects_parameter(runtime, index) {
                runtime.set_parameter_by_index(index, value);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct BreathParameter {
    id: String,
    offset: f32,
    amplitude: f32,
    period: f32,
    weight: f32,
}

impl BreathParameter {
    pub fn new(
        id: impl Into<String>,
        offset: f32,
        amplitude: f32,
        period: f32,
        weight: f32,
    ) -> Self {
        Self {
            id: id.into(),
            offset: finite(offset),
            amplitude: finite(amplitude),
            period: positive(period, 3.0),
            weight: finite(weight).clamp(0.0, 1.0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Breath {
    elapsed: f64,
    parameters: Vec<BreathParameter>,
}

impl Default for Breath {
    fn default() -> Self {
        Self::new(vec![BreathParameter::new(
            "ParamBreath",
            0.5,
            0.5,
            3.0,
            1.0,
        )])
    }
}

impl Breath {
    pub fn new(parameters: Vec<BreathParameter>) -> Self {
        Self {
            elapsed: 0.0,
            parameters,
        }
    }

    pub fn update(&mut self, runtime: &mut ModelRuntime, delta: f32) {
        self.elapsed += f64::from(valid_delta(delta));
        for parameter in &self.parameters {
            let phase =
                (self.elapsed / f64::from(parameter.period)).fract() * std::f64::consts::TAU;
            let value = parameter.offset + parameter.amplitude * phase.sin() as f32;
            if let Some(current) = runtime.parameter_value(&parameter.id) {
                runtime.set_parameter(&parameter.id, current + value * parameter.weight);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct LookAt {
    target: [f32; 2],
    position: [f32; 2],
    response: f32,
    bindings: Vec<(String, [f32; 2])>,
}

impl Default for LookAt {
    fn default() -> Self {
        Self {
            target: [0.0; 2],
            position: [0.0; 2],
            response: 12.0,
            bindings: vec![
                ("ParamAngleX".into(), [30.0, 0.0]),
                ("ParamAngleY".into(), [0.0, 30.0]),
                ("ParamEyeBallX".into(), [1.0, 0.0]),
                ("ParamEyeBallY".into(), [0.0, 1.0]),
            ],
        }
    }
}

impl LookAt {
    /// Supplies a normalized target, with positive Y pointing upward.
    pub fn set_target(&mut self, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            self.target = [x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)];
        }
    }

    pub fn set_response(&mut self, response: f32) {
        self.response = positive(response, 12.0);
    }

    pub fn set_bindings(&mut self, bindings: Vec<(String, [f32; 2])>) {
        self.bindings = bindings
            .into_iter()
            .filter(|(_, scale)| scale.iter().all(|v| v.is_finite()))
            .collect();
    }

    pub fn update(&mut self, runtime: &mut ModelRuntime, delta: f32) {
        let amount = 1.0 - (-self.response * valid_delta(delta)).exp();
        for axis in 0..2 {
            self.position[axis] += (self.target[axis] - self.position[axis]) * amount;
        }
        for (id, scale) in &self.bindings {
            if let Some(current) = runtime.parameter_value(id) {
                runtime.set_parameter(
                    id,
                    current + self.position[0] * scale[0] + self.position[1] * scale[1],
                );
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LipSync {
    level: f32,
}

impl LipSync {
    /// Accepts normalized amplitude from the application's audio input.
    pub fn set_level(&mut self, level: f32) {
        if level.is_finite() {
            self.level = level.clamp(0.0, 1.0);
        }
    }

    pub fn apply(&self, runtime: &mut ModelRuntime) {
        for position in 0..runtime.parameter_group_indices("LipSync").len() {
            let index = runtime.parameter_group_indices("LipSync")[position];
            runtime.set_parameter_by_index(index, runtime.parameter_values()[index] + self.level);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ModelAnimator {
    pub motions: MotionManager,
    pub expressions: ExpressionManager,
    pub eye_blink: Option<EyeBlink>,
    pub breath: Option<Breath>,
    pub look_at: Option<LookAt>,
    pub lip_sync: Option<LipSync>,
}

impl ModelAnimator {
    pub fn is_active(&self) -> bool {
        !self.motions.is_empty()
            || !self.expressions.is_empty()
            || self.eye_blink.is_some()
            || self.breath.is_some()
            || self.look_at.is_some()
            || self.lip_sync.is_some()
    }
    /// Resets base values, evaluates animation/controllers, then updates physics, pose and meshes.
    /// Controllers are opt-in. Parameter overrides are applied before physics, matching the viewer.
    pub fn update(&mut self, runtime: &mut ModelRuntime, delta_seconds: f32) -> Option<()> {
        let delta = valid_delta(delta_seconds);
        runtime.reset_parameters();
        runtime.reset_part_opacities();
        runtime.set_opacity(1.0);
        self.motions.tick(delta);
        self.motions.apply(runtime);
        if let Some(blink) = &mut self.eye_blink {
            blink.update(runtime, &self.motions, delta);
        }
        self.expressions.tick(delta);
        self.expressions.apply(runtime);
        if let Some(breath) = &mut self.breath {
            breath.update(runtime, delta);
        }
        if let Some(look_at) = &mut self.look_at {
            look_at.update(runtime, delta);
        }
        if let Some(lip_sync) = &self.lip_sync {
            lip_sync.apply(runtime);
        }
        runtime.apply_parameter_overrides();
        runtime.apply_physics(delta);
        runtime.apply_pose(delta);
        runtime.update_meshes()
    }
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}
fn positive(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}
fn valid_delta(delta: f32) -> f32 {
    finite(delta).max(0.0)
}
