//! The colours the desktop is drawn with (ADR-0496): dark, light, or with all
//! of them far apart (ADR-0458). Each part of the desktop has its own set for
//! each; here is only which.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
    /// High contrast.
    Strong,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::Strong];

    /// The least contrast text in a window of cells has with its ground, in
    /// tenths. Programs choose colours for a dark one.
    pub const fn least(self) -> u32 {
        match self {
            Self::Dark => 0,
            // What WCAG 2 asks for at its middle and at its highest level.
            Self::Light => 45,
            Self::Strong => 70,
        }
    }
}
