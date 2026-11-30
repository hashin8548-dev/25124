use bevy::prelude::*;

/// Mean environmental flow used only to advect the visual cloud field.
/// It is deliberately not coupled to rigid-body forces or gameplay movement.
#[derive(Resource, Clone, Copy, Debug)]
pub struct WindField {
    pub prevailing_direction: Vec3,
    pub mean_speed_m_s: f32,
}

impl Default for WindField {
    fn default() -> Self {
        Self {
            prevailing_direction: Vec3::new(1.0, 0.0, 0.25).normalize(),
            mean_speed_m_s: 5.0,
        }
    }
}
