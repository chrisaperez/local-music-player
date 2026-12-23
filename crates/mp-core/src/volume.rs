//! The volume slider's loudness curve. The gain is
//! what is stored and sent to the player.

const MIN_DB: f64 = -40.0;

/// Slider position 0..=1 to linear gain.
pub fn slider_to_gain(pos: f64) -> f64 {
    if pos <= 0.0 {
        0.0
    } else if pos >= 1.0 {
        1.0
    } else {
        10f64.powf(MIN_DB * (1.0 - pos) / 20.0)
    }
}

/// Linear gain to slider position 0..=1.
pub fn gain_to_slider(gain: f64) -> f64 {
    if gain <= 0.0 {
        0.0
    } else if gain >= 1.0 {
        1.0
    } else {
        1.0 - (20.0 * gain.log10()) / MIN_DB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_javascript() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("../tests/golden.json")).expect("golden.json parses");
        type Curve = fn(f64) -> f64;
        let groups: [(&str, Curve); 2] = [
            ("sliderToGain", slider_to_gain),
            ("gainToSlider", gain_to_slider),
        ];
        for (name, f) in groups {
            let cases = golden[name].as_array().expect("group exists");
            assert!(!cases.is_empty());
            for case in cases {
                let input = case["in"].as_f64().expect("number");
                let want = case["out"].as_f64().expect("number");
                assert!((f(input) - want).abs() < 1e-12, "{name}({input})");
            }
        }
    }
}
