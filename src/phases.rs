//! The 11 times of day, in order, with how each should look.

#[derive(Debug, Clone, Copy)]
pub struct Phase {
    pub key: &'static str,
    pub label: &'static str,
    /// Lighting description used in the AI edit instruction.
    pub look: &'static str,
    // Colour grade for the no-AI tier.
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub tint: [f32; 3],
    /// RGB + strength of a soft glow band near the horizon.
    pub sky_glow: Option<[f32; 4]>,
    pub vignette: f32,
    /// Artificial lights (windows, street lamps) should be on.
    pub lights: bool,
}

pub const PHASES: [Phase; 11] = [
    Phase {
        key: "midnight", label: "Midnight",
        look: "the middle of the night: a dark sky full of stars, soft moonlight, deep blue shadows",
        exposure: 0.28, contrast: 1.15, saturation: 0.55, tint: [0.62, 0.75, 1.15],
        sky_glow: None, vignette: 0.45, lights: true,
    },
    Phase {
        key: "morning_twilight", label: "Morning twilight",
        look: "pre-dawn blue hour: a deep blue sky with a faint pale glow along the horizon",
        exposure: 0.45, contrast: 1.05, saturation: 0.75, tint: [0.75, 0.85, 1.15],
        sky_glow: Some([1.0, 0.75, 0.6, 0.18]), vignette: 0.3, lights: true,
    },
    Phase {
        key: "sunrise", label: "Sunrise",
        look: "sunrise: the sun just rising on the horizon, soft pink and orange sky, long shadows",
        exposure: 0.75, contrast: 1.05, saturation: 1.1, tint: [1.12, 0.95, 0.88],
        sky_glow: Some([1.0, 0.6, 0.45, 0.30]), vignette: 0.15, lights: false,
    },
    Phase {
        key: "early_morning", label: "Early morning",
        look: "early morning: fresh, soft golden light, a light haze, clear sky",
        exposure: 0.92, contrast: 1.0, saturation: 1.0, tint: [1.06, 1.0, 0.95],
        sky_glow: Some([1.0, 0.9, 0.75, 0.10]), vignette: 0.0, lights: false,
    },
    Phase {
        key: "late_morning", label: "Late morning",
        look: "late morning: bright, clear daylight and a blue sky",
        exposure: 1.0, contrast: 1.02, saturation: 1.03, tint: [1.0, 1.0, 1.0],
        sky_glow: None, vignette: 0.0, lights: false,
    },
    Phase {
        key: "noon", label: "Noon",
        look: "midday: bright overhead sun, vivid colours, short shadows",
        exposure: 1.06, contrast: 1.06, saturation: 1.08, tint: [1.0, 1.0, 1.02],
        sky_glow: None, vignette: 0.0, lights: false,
    },
    Phase {
        key: "afternoon", label: "Afternoon",
        look: "afternoon: warm, bright sunlight and a clear sky",
        exposure: 1.02, contrast: 1.03, saturation: 1.04, tint: [1.03, 1.0, 0.97],
        sky_glow: None, vignette: 0.0, lights: false,
    },
    Phase {
        key: "late_afternoon", label: "Late afternoon",
        look: "late afternoon golden hour: warm, low sunlight and long shadows",
        exposure: 0.92, contrast: 1.04, saturation: 1.1, tint: [1.12, 1.0, 0.85],
        sky_glow: Some([1.0, 0.8, 0.5, 0.15]), vignette: 0.0, lights: false,
    },
    Phase {
        key: "sunset", label: "Sunset",
        // Kept gentle: FLUX Kontext overdoes the red when asked for a "dramatic" sunset.
        look: "sunset: the sun low on the horizon, warm golden light and a soft peach and amber sky with natural colours",
        exposure: 0.75, contrast: 1.06, saturation: 1.14, tint: [1.17, 0.94, 0.76],
        sky_glow: Some([1.0, 0.60, 0.30, 0.32]), vignette: 0.15, lights: false,
    },
    Phase {
        key: "evening_twilight", label: "Evening twilight",
        look: "dusk, the evening blue hour: a purple and deep blue sky, the first lights coming on",
        exposure: 0.45, contrast: 1.05, saturation: 0.85, tint: [0.82, 0.78, 1.15],
        sky_glow: Some([0.9, 0.5, 0.6, 0.20]), vignette: 0.3, lights: true,
    },
    Phase {
        key: "night", label: "Night",
        look: "night: a dark night sky, moonlight, artificial lights glowing",
        exposure: 0.33, contrast: 1.12, saturation: 0.65, tint: [0.68, 0.78, 1.12],
        sky_glow: None, vignette: 0.4, lights: true,
    },
];

pub fn index_of(key: &str) -> Option<usize> {
    PHASES.iter().position(|p| p.key == key)
}

pub fn by_key(key: &str) -> Option<&'static Phase> {
    PHASES.iter().find(|p| p.key == key)
}

/// File name of a phase's image inside a day folder, e.g. "09_sunset.jpg".
pub fn file_name(key: &str) -> String {
    format!("{:02}_{}.jpg", index_of(key).map(|i| i + 1).unwrap_or(0), key)
}
