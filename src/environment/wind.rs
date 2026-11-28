use bevy::prelude::*;

#[derive(Resource, Clone, Copy, Debug)]
pub struct WindField {
    pub prevailing_direction: Vec3,
    pub mean_speed_m_s: f32,
    pub gust_amplitude_m_s: f32,
    pub turbulence_amplitude_m_s: f32,
    pub vertical_draft_amplitude_m_s: f32,
}

impl Default for WindField {
    fn default() -> Self {
        Self {
            prevailing_direction: Vec3::new(1.0, 0.0, 0.25).normalize(),
            mean_speed_m_s: 5.0,
            gust_amplitude_m_s: 2.0,
            turbulence_amplitude_m_s: 0.8,
            vertical_draft_amplitude_m_s: 0.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindSample {
    pub velocity_m_s: Vec3,
}

impl WindField {
    pub fn sample(&self, world_position_m: Vec3, simulation_seconds: f64) -> WindSample {
        if !world_position_m.is_finite()
            || !self.prevailing_direction.is_finite()
            || !self.mean_speed_m_s.is_finite()
            || !self.gust_amplitude_m_s.is_finite()
            || !self.turbulence_amplitude_m_s.is_finite()
            || !self.vertical_draft_amplitude_m_s.is_finite()
        {
            return WindSample {
                velocity_m_s: Vec3::ZERO,
            };
        }

        // Keep temporal phase in f64. Wrapping this to an arbitrary one-hour period
        // caused a discontinuity because the component frequencies were not periodic
        // at that boundary.
        let time = if simulation_seconds.is_finite() {
            simulation_seconds
        } else {
            0.0
        };
        let p = world_position_m * 0.001;
        let gust = temporal_sine(time, 0.17, p.x * 0.7 + p.z * 0.4);
        let turbulence_x = temporal_sine(time, 1.31, p.z * 3.7);
        let turbulence_z = temporal_cosine(time, 1.07, p.x * 4.1);
        let vertical = temporal_sine(time, 0.31, p.x * 0.9 - p.z * 0.6);

        let horizontal_speed =
            (self.mean_speed_m_s + gust * self.gust_amplitude_m_s).max(0.0);
        let horizontal = self.prevailing_direction * horizontal_speed;
        let turbulence =
            Vec3::new(turbulence_x, 0.0, turbulence_z) * self.turbulence_amplitude_m_s;
        let draft = Vec3::Y * vertical * self.vertical_draft_amplitude_m_s;
        let velocity_m_s = horizontal + turbulence + draft;

        WindSample {
            velocity_m_s: if velocity_m_s.is_finite() {
                velocity_m_s
            } else {
                Vec3::ZERO
            },
        }
    }
}

fn temporal_sine(time: f64, frequency: f64, spatial_phase: f32) -> f32 {
    time.mul_add(frequency, f64::from(spatial_phase)).sin() as f32
}

fn temporal_cosine(time: f64, frequency: f64, spatial_phase: f32) -> f32 {
    time.mul_add(frequency, f64::from(spatial_phase)).cos() as f32
}

/// Aerodynamic drag force for a body moving through a sampled air velocity field.
/// Relative air velocity is wind velocity minus body velocity.
pub fn aerodynamic_drag_force(
    relative_air_velocity_m_s: Vec3,
    air_density_kg_m3: f32,
    drag_coefficient: f32,
    exposed_area_m2: f32,
    maximum_force_n: f32,
) -> Vec3 {
    if !relative_air_velocity_m_s.is_finite()
        || !air_density_kg_m3.is_finite()
        || !drag_coefficient.is_finite()
        || !exposed_area_m2.is_finite()
        || !maximum_force_n.is_finite()
        || air_density_kg_m3 < 0.0
        || drag_coefficient < 0.0
        || exposed_area_m2 < 0.0
        || maximum_force_n <= 0.0
    {
        return Vec3::ZERO;
    }

    let speed = relative_air_velocity_m_s.length();
    if speed <= f32::EPSILON {
        return Vec3::ZERO;
    }

    let magnitude = 0.5 * air_density_kg_m3 * drag_coefficient * exposed_area_m2 * speed * speed;
    if !magnitude.is_finite() {
        return Vec3::ZERO;
    }

    (relative_air_velocity_m_s / speed * magnitude).clamp_length_max(maximum_force_n)
}

#[cfg(test)]
mod tests {
    use super::{WindField, aerodynamic_drag_force};
    use bevy::prelude::Vec3;

    #[test]
    fn wind_samples_are_finite_and_spatially_varying() {
        let field = WindField::default();
        let a = field.sample(Vec3::ZERO, 12.0).velocity_m_s;
        let b = field
            .sample(Vec3::new(500.0, 0.0, 250.0), 12.0)
            .velocity_m_s;
        assert!(a.is_finite() && b.is_finite());
        assert_ne!(a, b);
    }

    #[test]
    fn wind_is_continuous_across_the_old_hour_boundary() {
        let field = WindField::default();
        let before = field.sample(Vec3::new(120.0, 40.0, -80.0), 3_599.999);
        let after = field.sample(Vec3::new(120.0, 40.0, -80.0), 3_600.001);
        assert!((before.velocity_m_s - after.velocity_m_s).length() < 0.01);
    }

    #[test]
    fn invalid_wind_inputs_return_a_finite_zero_sample() {
        let field = WindField::default();
        assert_eq!(
            field
                .sample(Vec3::splat(f32::NAN), 0.0)
                .velocity_m_s,
            Vec3::ZERO
        );
        assert_eq!(
            field.sample(Vec3::ZERO, f64::INFINITY).velocity_m_s,
            field.sample(Vec3::ZERO, 0.0).velocity_m_s
        );
    }

    #[test]
    fn aerodynamic_drag_points_with_relative_airflow_and_is_bounded() {
        let force = aerodynamic_drag_force(Vec3::X * 10.0, 1.225, 1.0, 2.0, 100.0);
        assert!(force.x > 0.0);
        assert_eq!(force.y, 0.0);
        assert_eq!(force.z, 0.0);
        assert!(force.length() <= 100.0);
    }

    #[test]
    fn aerodynamic_drag_rejects_invalid_parameters() {
        assert_eq!(
            aerodynamic_drag_force(Vec3::X, f32::NAN, 1.0, 1.0, 100.0),
            Vec3::ZERO
        );
        assert_eq!(
            aerodynamic_drag_force(Vec3::ZERO, 1.225, 1.0, 1.0, 100.0),
            Vec3::ZERO
        );
    }
}
