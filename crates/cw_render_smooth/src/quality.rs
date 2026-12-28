//! Quality presets of the smooth renderer (`--quality low|medium|high`): how much the screen-space
//! passes spend per pixel. The terrain levels of detail are the same in all of them.

/// How much the frame spends on resolution, occlusion, reflections and lights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QualityPreset {
    /// Half resolution, one short occlusion slice, no contact shadows, water mirrors the sky only.
    Low,
    /// Between the two.
    Medium,
    /// Everything (the default).
    #[default]
    High,
}

impl QualityPreset {
    /// Parses `low`, `medium` or `high`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    /// The name [`QualityPreset::parse`] reads.
    pub fn label(self) -> &'static str {
        self.pick("low", "medium", "high")
    }

    /// Internal resolution as a fraction of the output's.
    pub fn render_scale(self) -> f32 {
        self.pick(0.50, 0.60, 0.70)
    }

    /// Slices of the ambient occlusion (GTAO) per pixel.
    pub fn gtao_slices(self) -> u32 {
        self.pick(1, 1, 2)
    }

    /// Steps per slice and direction of the ambient occlusion.
    pub fn gtao_steps(self) -> u32 {
        self.pick(4, 6, 6)
    }

    /// Steps of the contact shadow march (0: none).
    pub fn contact_steps(self) -> u32 {
        self.pick(0, 8, 12)
    }

    /// Steps of the water's screen-space reflections (0: it mirrors the sky only).
    pub fn reflection_steps(self) -> u32 {
        self.pick(0, 10, 20)
    }

    /// Most point lights shaded in one frame.
    pub fn max_point_lights(self) -> usize {
        self.pick(8, 16, crate::lights::MAX_POINT_LIGHTS)
    }

    fn pick<T>(self, low: T, medium: T, high: T) -> T {
        match self {
            Self::Low => low,
            Self::Medium => medium,
            Self::High => high,
        }
    }

    /// The pipeline constants of `smooth_gtao.wgsl`.
    pub(crate) fn gtao_constants(self) -> [(&'static str, f64); 3] {
        [
            ("GTAO_SLICES", f64::from(self.gtao_slices())),
            ("GTAO_STEPS", f64::from(self.gtao_steps())),
            ("CONTACT_STEPS", f64::from(self.contact_steps())),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_high_is_the_default() {
        for q in [
            QualityPreset::Low,
            QualityPreset::Medium,
            QualityPreset::High,
        ] {
            assert_eq!(QualityPreset::parse(q.label()), Some(q));
        }
        assert_eq!(QualityPreset::parse("ultra"), None);
        assert_eq!(QualityPreset::default(), QualityPreset::High);
    }

    #[test]
    fn high_is_what_the_shaders_say_and_lower_presets_never_cost_more() {
        let gtao = include_str!("../assets/shaders/smooth_gtao.wgsl");
        for (name, value) in QualityPreset::High.gtao_constants() {
            let line = format!("override {name}: i32 = {value};");
            assert!(gtao.contains(&line), "{line}");
        }
        let water = include_str!("../assets/shaders/smooth_water.wgsl");
        let steps = QualityPreset::High.reflection_steps();
        assert!(water.contains(&format!("override SSR_STEPS: i32 = {steps};")));
        let cost = |q: QualityPreset| {
            [
                (q.render_scale() * 100.0) as u32,
                q.gtao_slices() * q.gtao_steps(),
                q.contact_steps(),
                q.reflection_steps(),
                q.max_point_lights() as u32,
            ]
        };
        let [low, medium, high] = [
            cost(QualityPreset::Low),
            cost(QualityPreset::Medium),
            cost(QualityPreset::High),
        ];
        assert_eq!(high, [70, 12, 12, 20, 32]);
        for i in 0..high.len() {
            assert!(low[i] < medium[i] && medium[i] < high[i]);
        }
    }
}
