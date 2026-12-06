// HERDR: Window-local render scale for isolated Windows fixtures (LPT-2202).
const SUPPORTED: [(usize, &str); 4] = [(96, "1.0"), (120, "1.25"), (144, "1.5"), (168, "1.75")];

pub(crate) struct FixtureScale(usize);

impl FixtureScale {
    pub(crate) fn from_env() -> Option<Self> {
        let value = std::env::var("HERDR_TEST_SCALE_FACTOR").ok()?;
        Self::parse(&value)
    }

    fn parse(value: &str) -> Option<Self> {
        SUPPORTED
            .iter()
            .find_map(|&(dpi, name)| (name == value).then_some(Self(dpi)))
    }

    pub(crate) fn from_message(enabled: bool, dpi: usize, payload: isize) -> Option<Self> {
        (enabled && payload == 0 && SUPPORTED.iter().any(|&(valid, _)| valid == dpi))
            .then_some(Self(dpi))
    }

    pub(crate) fn factor(self) -> f32 {
        self.0 as f32 / 96.0
    }
}

#[cfg(test)]
mod tests {
    use super::FixtureScale;

    #[test]
    fn env_and_runtime_message_use_the_same_render_scales() {
        for (value, dpi, expected) in [
            ("1.0", 96, 1.0),
            ("1.25", 120, 1.25),
            ("1.5", 144, 1.5),
            ("1.75", 168, 1.75),
        ] {
            assert_eq!(
                FixtureScale::parse(value).map(FixtureScale::factor),
                Some(expected)
            );
            assert_eq!(
                FixtureScale::from_message(true, dpi, 0).map(FixtureScale::factor),
                Some(expected)
            );
        }
    }

    #[test]
    fn runtime_messages_need_an_opted_in_window_and_scalar_payload() {
        assert!(FixtureScale::from_message(false, 144, 0).is_none());
        assert!(FixtureScale::from_message(true, 144, 1).is_none());
        assert!(FixtureScale::from_message(true, 192, 0).is_none());
        assert!(FixtureScale::from_message(true, 144 | (144 << 16), 0).is_none());
    }

    #[test]
    fn invalid_startup_override_does_not_opt_in() {
        for value in ["", "NaN", "0", "2.0", "1.75 "] {
            assert!(FixtureScale::parse(value).is_none());
        }
    }
}
