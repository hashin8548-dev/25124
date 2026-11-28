use avian3d::prelude::{Forces, ReadRigidBodyForces, WriteRigidBodyForces};
use bevy::prelude::*;

use crate::config::{AerodynamicsDefinition, ColliderShape};
use crate::environment::{
    EnvironmentClock, WeatherState, WindField, aerodynamic_drag_force, sample_cloud_density,
};
use crate::world::WorldOrigin;

const DEFAULT_MAX_AERODYNAMIC_FORCE_N: f32 = 50_000.0;
const MAX_CLOUD_UPDRAFT_M_S: f32 = 20.0;

fn cloud_convective_updraft_m_s(cloud_density: f32, storm_activity: f32) -> Vec3 {
    if !cloud_density.is_finite() || !storm_activity.is_finite() {
        return Vec3::ZERO;
    }

    let density = cloud_density.clamp(0.0, 1.0);
    let storm = storm_activity.clamp(0.0, 1.0);
    let speed = density * (1.5 + 18.5 * storm);
    Vec3::Y * speed.min(MAX_CLOUD_UPDRAFT_M_S)
}

#[derive(Clone, Copy, Debug)]
enum ProjectedShape {
    Cuboid {
        half_extents_m: Vec3,
    },
    Sphere {
        radius_m: f32,
    },
    Capsule {
        radius_m: f32,
        segment_length_m: f32,
    },
}

/// Collider-derived aerodynamic data. Per-body projected area is recalculated as the
/// body's orientation changes, with shape-appropriate default drag coefficients.
#[derive(Component, Clone, Copy, Debug)]
pub struct AerodynamicProperties {
    shape: ProjectedShape,
    pub drag_coefficient: f32,
    pub maximum_force_n: f32,
}

impl AerodynamicProperties {
    pub fn from_collider(
        collider: &ColliderShape,
        overrides: Option<&AerodynamicsDefinition>,
    ) -> Option<Self> {
        let (shape, drag_coefficient) = match collider {
            ColliderShape::Cuboid { half_extents } => {
                let half_extents_m = Vec3::from_array(*half_extents);
                if !half_extents_m.is_finite() || half_extents_m.min_element() <= 0.0 {
                    return None;
                }
                (ProjectedShape::Cuboid { half_extents_m }, 1.05)
            }
            ColliderShape::Sphere { radius } => {
                if !radius.is_finite() || *radius <= 0.0 {
                    return None;
                }
                (ProjectedShape::Sphere { radius_m: *radius }, 0.47)
            }
            ColliderShape::Capsule {
                radius,
                segment_length,
            } => {
                if !radius.is_finite()
                    || *radius <= 0.0
                    || !segment_length.is_finite()
                    || *segment_length < 0.0
                {
                    return None;
                }
                (
                    ProjectedShape::Capsule {
                        radius_m: *radius,
                        segment_length_m: *segment_length,
                    },
                    0.82,
                )
            }
        };

        let drag_coefficient = overrides
            .map(|settings| settings.drag_coefficient)
            .unwrap_or(drag_coefficient);
        let maximum_force_n = overrides
            .map(|settings| settings.maximum_force_n)
            .unwrap_or(DEFAULT_MAX_AERODYNAMIC_FORCE_N);
        if !drag_coefficient.is_finite()
            || !(0.01..=5.0).contains(&drag_coefficient)
            || !maximum_force_n.is_finite()
            || !(1.0..=1_000_000.0).contains(&maximum_force_n)
        {
            return None;
        }

        Some(Self {
            shape,
            drag_coefficient,
            maximum_force_n,
        })
    }

    pub fn projected_area_m2(&self, relative_air_velocity_m_s: Vec3, rotation: Quat) -> f32 {
        let flow_direction = relative_air_velocity_m_s.normalize_or_zero();
        if flow_direction == Vec3::ZERO || !flow_direction.is_finite() {
            return 0.0;
        }
        let local_direction = (rotation.inverse() * flow_direction).abs();

        let area = match self.shape {
            ProjectedShape::Cuboid { half_extents_m: h } => {
                4.0 * h.y * h.z * local_direction.x
                    + 4.0 * h.x * h.z * local_direction.y
                    + 4.0 * h.x * h.y * local_direction.z
            }
            ProjectedShape::Sphere { radius_m } => std::f32::consts::PI * radius_m * radius_m,
            ProjectedShape::Capsule {
                radius_m,
                segment_length_m,
            } => {
                let end_area = std::f32::consts::PI * radius_m * radius_m;
                let cylinder_projection = 2.0
                    * radius_m
                    * segment_length_m
                    * (1.0 - local_direction.y * local_direction.y).sqrt();
                end_area + cylinder_projection
            }
        };

        if area.is_finite() { area.max(0.0) } else { 0.0 }
    }
}

/// Apply wind drag immediately before broad-phase/solver work in each Avian physics step.
/// Absolute positions include WorldOrigin, so floating-origin rebases do not move the wind field.
pub(super) fn apply_wind_drag(
    clock: Res<EnvironmentClock>,
    weather: Res<WeatherState>,
    wind: Res<WindField>,
    origin: Res<WorldOrigin>,
    mut bodies: Query<(Forces, &AerodynamicProperties)>,
) {
    let simulation_seconds = clock.elapsed_seconds();
    let temperature_kelvin = (weather.temperature_c + 273.15).clamp(150.0, 350.0);
    let sea_level_density = 1.225 * (293.15 / temperature_kelvin);

    for (mut forces, aerodynamics) in &mut bodies {
        let absolute_position = origin.0 + forces.position().as_dvec3();
        let cloud_density = sample_cloud_density(absolute_position, &weather);
        let convective_updraft =
            cloud_convective_updraft_m_s(cloud_density, weather.storm_activity);
        let wind_velocity =
            wind.sample(absolute_position, simulation_seconds).velocity_m_s + convective_updraft;
        let relative_air_velocity = wind_velocity - forces.linear_velocity();
        if relative_air_velocity.length_squared() <= f32::EPSILON {
            continue;
        }

        // Exponential scale-height atmosphere, adjusted by the evolving near-surface temperature.
        let altitude_m = absolute_position.y.max(0.0);
        let air_density =
            (f64::from(sea_level_density) * (-altitude_m / 8_500.0).exp()).clamp(0.0, 1.5) as f32;
        let exposed_area = aerodynamics.projected_area_m2(relative_air_velocity, forces.rotation());
        let drag = aerodynamic_drag_force(
            relative_air_velocity,
            air_density,
            aerodynamics.drag_coefficient,
            exposed_area,
            aerodynamics.maximum_force_n,
        );
        if drag.is_finite() && drag != Vec3::ZERO {
            forces.apply_force(drag);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuboid_projected_area_tracks_current_orientation() {
        let aero = AerodynamicProperties::from_collider(
            &ColliderShape::Cuboid {
                half_extents: [1.0, 2.0, 3.0],
            },
            None,
        )
        .unwrap();
        assert!((aero.projected_area_m2(Vec3::X, Quat::IDENTITY) - 24.0).abs() < 1.0e-5);
        assert!((aero.projected_area_m2(Vec3::Y, Quat::IDENTITY) - 12.0).abs() < 1.0e-5);
        assert!((aero.projected_area_m2(Vec3::Z, Quat::IDENTITY) - 8.0).abs() < 1.0e-5);
    }

    #[test]
    fn cloud_density_generates_bounded_convective_updrafts() {
        let clear_air = cloud_convective_updraft_m_s(0.0, 1.0);
        assert_eq!(clear_air, Vec3::ZERO);

        let fair_weather = cloud_convective_updraft_m_s(0.5, 0.0);
        let storm = cloud_convective_updraft_m_s(1.0, 1.0);
        assert!((fair_weather.y - 0.75).abs() < 1.0e-6);
        assert!((storm.y - MAX_CLOUD_UPDRAFT_M_S).abs() < 1.0e-6);
        assert!(storm.y > fair_weather.y);
        assert!(storm.y <= MAX_CLOUD_UPDRAFT_M_S);

        assert_eq!(
            cloud_convective_updraft_m_s(f32::NAN, 1.0),
            Vec3::ZERO
        );
        assert_eq!(
            cloud_convective_updraft_m_s(1.0, f32::INFINITY),
            Vec3::ZERO
        );
    }

    #[test]
    fn sphere_area_is_orientation_independent() {
        let aero =
            AerodynamicProperties::from_collider(&ColliderShape::Sphere { radius: 0.5 }, None)
                .unwrap();
        let expected = std::f32::consts::PI * 0.25;
        assert!((aero.projected_area_m2(Vec3::X, Quat::IDENTITY) - expected).abs() < 1.0e-6);
        assert!(
            (aero.projected_area_m2(Vec3::X, Quat::from_rotation_y(1.2)) - expected).abs() < 1.0e-6
        );
    }
}
