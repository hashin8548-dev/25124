//! Source-compatible scalar marker contract shared by water films and lava.
//!
//! The original solver stores material identity and lava thermal/rest/layer state
//! in the w component of its velocity/mark vector. These values are not particle
//! flags that can be freely renumbered: shaders decode the exact floating-point
//! representation every tick.

pub const LAVA_MARK_THRESHOLD: f32 = 1.5;
pub const LAVA_MARK_BASE: f32 = 2.0;
pub const LAVA_ASLEEP_REST: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LavaMark {
    /// Five-bit plate/material variation field.
    pub plate: u8,
    /// Three-bit rest counter; 7 means sleeping.
    pub rest: u8,
    /// Two-bit surface layer: the source uses 0, 1, 2, and 3 (bare).
    pub layer: u8,
    /// Thermal fraction, clamped to [0, 1] when encoded.
    pub heat: f32,
}

impl LavaMark {
    pub const fn new(plate: u8, rest: u8, layer: u8, heat: f32) -> Self {
        Self {
            plate,
            rest,
            layer,
            heat,
        }
    }

    pub const fn initial() -> Self {
        Self::new(0, 0, 0, 0.5)
    }

    pub const fn sleeping_initial() -> Self {
        Self::new(0, LAVA_ASLEEP_REST, 0, 0.5)
    }

    /// Encodes the original mark: 2 + (packed_bits * 2) + heat.
    /// The source clamps rest/layer and heat, but the plate field is already
    /// constrained to five bits by lava_plate()'s decoder.
    pub fn encode(self) -> f32 {
        let bits = u32::from(self.plate & 31)
            | (u32::from(self.rest.min(7)) << 5)
            | (u32::from(self.layer.min(3)) << 8);
        let heat = self.heat.clamp(0.0, 1.0);
        LAVA_MARK_BASE + (bits as f32 * 2.0) + heat
    }

    /// Decodes the original shader's lava_bits/plate/rest/layer/heat helpers.
    pub fn decode(mark: f32) -> Option<Self> {
        if !is_lava(mark) {
            return None;
        }

        let bits = (((mark - LAVA_MARK_BASE) * 0.5).floor().max(0.0)) as u32;
        Some(Self {
            plate: (bits & 31) as u8,
            rest: ((bits >> 5) & 7) as u8,
            layer: ((bits >> 8) & 3) as u8,
            heat: mark - LAVA_MARK_BASE - (bits as f32 * 2.0),
        })
    }

    pub fn is_sleeping(self) -> bool {
        self.rest == LAVA_ASLEEP_REST
    }

    /// Matches lava_woken(): retain plate, layer, and heat; reset rest to zero.
    pub fn wake(self) -> Self {
        Self { rest: 0, ..self }
    }
}

pub fn is_lava(mark: f32) -> bool {
    mark >= LAVA_MARK_THRESHOLD
}

pub fn is_lava_sleeping(mark: f32) -> bool {
    LavaMark::decode(mark).is_some_and(LavaMark::is_sleeping)
}

/// Matches marked(): negative marks denote sheet water and remain negative.
pub fn preserve_sheet_water_mark(intensity: f32, previous_mark: f32) -> f32 {
    if previous_mark < 0.0 {
        -intensity.max(0.002)
    } else {
        intensity
    }
}

/// Matches lava_cooled() in sim.predict.comp/sim.finalize.comp.
pub fn lava_cooled(heat: f32, odd: f32, bare: f32, stirred: f32, dt: f32) -> f32 {
    let crust = mix(0.26, 1.0, odd);
    let cooling =
        (bare * (1.0 - stirred)) * (0.3 + 0.5 * fract(odd * 7.31)) * (heat - crust).max(0.0);
    let warming = ((1.0 - smoothstep(0.0, 0.5, bare)) * 0.5 + stirred * 2.5) * (1.0 - heat);
    (heat + ((warming - cooling) * dt)).max(0.22)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a * (1.0 - t) + b * t
}

fn fract(value: f32) -> f32 {
    value - value.floor()
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_water_and_sheet_marks_keep_their_sign_contract() {
        assert!(!is_lava(0.0));
        assert!(!is_lava(-0.01));
        assert!(!is_lava(f32::NAN));
        assert_eq!(LavaMark::decode(f32::NAN), None);
        assert!(!is_lava_sleeping(-0.01));
        assert_eq!(preserve_sheet_water_mark(0.0, -0.01), -0.002);
        assert_eq!(preserve_sheet_water_mark(0.4, -0.01), -0.4);
        assert_eq!(preserve_sheet_water_mark(0.4, 0.0), 0.4);
    }

    #[test]
    fn initial_and_sleeping_lava_marks_match_reference_literals() {
        assert_eq!(LavaMark::initial().encode(), 2.5);
        assert_eq!(LavaMark::sleeping_initial().encode(), 450.5);
        assert!(!is_lava_sleeping(2.5));
        assert!(is_lava_sleeping(450.5));
    }

    #[test]
    fn lava_bit_fields_round_trip_and_match_source_clamps() {
        let mark = LavaMark::new(19, 255, 255, 1.25);
        let decoded = LavaMark::decode(mark.encode()).expect("encoded lava mark");

        assert_eq!(mark.encode(), 2_025.0);
        assert_eq!(decoded.plate, 19);
        assert_eq!(decoded.rest, 7);
        assert_eq!(decoded.layer, 3);
        assert_eq!(decoded.heat, 1.0);
        assert_eq!(decoded.encode(), mark.encode());
    }

    #[test]
    fn waking_lava_preserves_material_layer_and_heat() {
        let sleeping = LavaMark::new(23, 7, 2, 0.625);
        let awake = LavaMark::decode(sleeping.encode())
            .expect("encoded lava mark")
            .wake();

        assert_eq!(awake, LavaMark::new(23, 0, 2, 0.625));
        assert!(!awake.is_sleeping());
    }

    #[test]
    fn lava_cooling_matches_reference_floor_and_warming_direction() {
        let cooling = lava_cooled(0.9, 0.8, 1.0, 0.0, 1.0 / 60.0);
        let warming = lava_cooled(0.3, 0.1, 0.0, 0.5, 1.0 / 60.0);

        assert!((cooling - 0.899_420_8).abs() < 1.0e-6);
        assert!((warming - 0.320_416_7).abs() < 1.0e-6);
        assert_eq!(lava_cooled(0.0, 0.5, 0.0, 0.0, 0.0), 0.22);
    }
}
