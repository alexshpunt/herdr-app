//! Standalone shell failure typography: no App host or user script is needed.

use gpui::{Styled, relative, rems};

pub(super) struct DiagnosticType {
    size_rem: f32,
    leading: f32,
}

pub(super) const BANNER: DiagnosticType = DiagnosticType {
    size_rem: 0.75,
    leading: 1.4,
};
pub(super) const BANNER_DETAIL: DiagnosticType = DiagnosticType {
    size_rem: 0.6875,
    leading: 1.45,
};
pub(super) const HEADING: DiagnosticType = DiagnosticType {
    size_rem: 0.875,
    leading: 1.4,
};
pub(super) const DETAIL: DiagnosticType = DiagnosticType {
    size_rem: 0.75,
    leading: 1.5,
};
pub(super) const COPY_LABEL: DiagnosticType = DiagnosticType {
    size_rem: 0.75,
    leading: 1.0,
};

pub(super) trait DiagnosticTypography: Styled + Sized {
    fn pipe_diag(self, role: DiagnosticType) -> Self {
        self.text_size(rems(role.size_rem))
            .line_height(relative(role.leading))
    }
}
impl<T: Styled> DiagnosticTypography for T {}

pub(super) fn system_monospace_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}
