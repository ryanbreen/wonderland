//! The seven color schemes: what each part of the screen looks like in each.
use crate::cells::{Style, BOLD, DIM, NORMAL, PLAIN, REVERSE};

macro_rules! elements {
    ($($name:ident $looks:literal)*) => {
        /// A part of the screen that has a look of its own.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum El { $($name),* }
        /// Foreground and background, k for black to w for white, K for bright black, and - for
        /// the terminal's own color. Then * is bold, ~ faint, and # reversed. In the order of
        /// `SCHEMES`.
        const LOOKS: &[&str] = &[$($looks),*];
    };
}
// From captures of Debian's htop, with the same processes in each scheme.
elements! {
    Screen          "-/- -/- -/w -/- -/b -/k -/-"
    Text            "-/- -/- k/w k/- w/b c/k -/-"
    Caption         "c/- -/- b/w b/- c/b c/k c/-"
    Border          "-/-* -/-* b/w b/- y/b* g/k* -/-*"
    BarText         "K/-* -/-~ k/w K/- c/b c/k -/-"
    Value           "c/-* -/-* k/w k/- c/b* g/k c/-*"
    ErrorValue      "r/-* -/-* r/w* r/-* r/b* r/k* r/-*"
    Failed          "-/-* -/-* y/w* w/-* w/b* c/k* -/-*"
    Unknown         "r/-* -/-* r/w* r/-* r/b* r/k* r/-*"
    Good            "g/-* -/-* g/w g/- g/b* g/k* g/-*"
    ClockValue      "-/-* -/-* k/w w/- w/b g/k -/-*"
    DateValue       "-/-* -/-* k/w w/- w/b c/k -/-*"
    LoadValue       "-/-* -/-* k/w w/- w/b* c/k* -/-*"
    AverageOne      "-/-* -/-* k/w k/- w/b* g/k* -/-*"
    AverageFive     "c/-* -/- k/w k/- w/b g/k c/-*"
    AverageFifteen  "c/- -/-~ k/w k/- k/b* g/k c/-"
    UptimeValue     "c/-* -/-* y/w y/- y/b* g/k c/-*"
    LoadLow         "g/- -/- g/w g/- g/b g/k g/-"
    LoadMedium      "y/-* -/- g/w g/- g/b g/k g/-"
    LoadHigh        "r/-* -/-* g/w g/- g/b g/k g/-"
    MemoryUsed      "g/- -/-* g/w g/- g/b* g/k g/-"
    MemoryShared    "m/- -/- m/w m/- m/b* m/k m/-"
    Compressed      "K/-* -/-~ k/w* K/- k/b* y/k -/-"
    Buffers         "b/-* -/- c/w c/- c/b* b/k b/-*"
    BuffersValue    "b/-* -/- c/w c/- c/b* b/k* b/-*"
    Cache           "y/- -/- y/w y/- y/b* y/k y/-"
    Zram            "b/-* -/- c/w c/- c/b b/k b/-*"
    ZramHeld        "y/- -/- y/w y/- y/b y/k y/-"
    ArcFrequent     "b/-* -/- c/w c/- w/b* b/k b/-*"
    ArcHeaders      "c/- -/-* y/w k/- y/b* y/k c/-"
    ArcOther        "m/- -/-~ m/w m/-* m/b* m/k m/-"
    ArcPacked       "b/-* -/-* c/w c/- w/b* b/k b/-*"
    ArcRatio        "m/- -/-* m/w m/-* m/b* m/k m/-"
    SwapUsed        "r/- -/-* r/w r/- r/b r/k r/-"
    CpuNice         "b/-* -/- c/w c/- c/b* b/k b/-*"
    CpuNiceValue    "b/-* -/- c/w c/- c/b* b/k* b/-*"
    CpuUser         "g/- -/-* g/w g/- g/b* g/k g/-"
    CpuSystem       "r/- -/-* r/w r/- r/b* r/k r/-"
    CpuIrq          "y/- -/-* b/w b/-* k/b* b/k* y/-"
    CpuSoftIrq      "m/- -/-* b/w b/- k/b b/k m/-"
    CpuGuest        "c/- -/-~ c/w k/- w/b c/k c/-"
    CpuWait         "K/-* -/- k/w* k/-* k/b* y/k -/-"
    KernelCount     "K/-* -/-~ b/w K/-* c/b K/k* -/-"
    ThreadBar       "g/- -/-* b/w b/- g/b g/k g/-"
    TaskBar         "-/- -/- k/w k/- w/b c/k -/-"
    GraphicsOne     "g/- -/-* g/w g/- g/b* g/k g/-"
    GraphicsTwo     "y/- -/- y/w y/- y/b* y/k y/-"
    GraphicsThree   "r/- -/-*# r/w r/- r/b* r/k r/-"
    GraphicsFour    "b/-* -/-# b/w b/- w/b* b/k b/-*"
    GraphicsRest    "m/- -/-* m/w m/- m/b* m/k m/-"
    FilesMost       "b/-* -/-* b/w b/-* r/b* b/k* b/-*"
    GraphHigh       "c/-* -/-* b/w* c/-* c/b* g/k* c/-*"
    GraphLow        "c/- -/- b/w c/- c/b g/k c/-"
    Led             "g/- -/- g/w g/- g/b g/k g/-"
    Shadow          "K/-* -/-~ k/w* K/-* k/b* K/k* -/-"
    ShadowBase      "K/-* -/-~ k/w* K/-* k/b* K/k* -/-"
    Tagged          "y/-* -/-* w/b w/b y/b* y/k* y/-*"
    Mega            "c/- -/-* b/w b/- c/b g/k* c/-"
    Giga            "g/- -/-* g/w g/- g/b y/k* g/-"
    Large           "r/-* -/-* r/w r/- r/b* r/k* r/-*"
    Outdated        "y/-* -/-* w/b w/b y/b* y/k* y/-*"
    Separator       "r/-* -/-* r/w r/- r/b* r/k* r/-*"
    BaseName        "c/-* -/-* b/w g/- c/b* g/k* c/-*"
    Tree            "c/- -/-* g/w b/- c/b c/k c/-"
    Privileged      "m/- -/-* m/w m/- m/b m/k m/-"
    Running         "g/- -/-* g/w g/- g/b g/k g/-"
    Blocked         "r/-* -/-* r/w* r/-* r/b* r/k* r/-*"
    NiceHigh        "r/- -/-* r/w r/- r/b* r/k r/-"
    NiceLow         "g/- -/-~ g/w g/- g/b g/k g/-"
    Thread          "g/- -/-* b/w b/- g/b g/k g/-"
    ThreadBase      "g/-* -/-# b/w* b/-* g/b* b/k* g/-*"
    Comm            "m/- -/-* m/w m/- m/b m/k m/-"
    ThreadComm      "b/-* -/-# g/w y/- k/b y/k b/-*"
    New             "k/g -/-* w/g k/g b/g k/g k/g"
    Gone            "k/r -/-~ w/r k/r b/r k/r k/r"
    FunctionKey     "-/- -/- k/w k/- -/- c/k -/-"
    FunctionBar     "k/c -/-# k/c k/c k/c k/g k/c"
    SearchFailed    "r/c -/-*# r/c r/c r/c r/g r/c"
    Paused          "y/-* -/-* y/w* y/- y/b* y/k* y/-*"
    Header          "k/g -/-# k/g k/g k/c k/g k/g"
    SortColumn      "k/c -/-# k/c k/c k/w k/c k/c"
    Selected        "k/c -/-# k/c k/c k/w k/c k/c"
    Followed        "k/y -/-# k/y k/y k/y k/y k/y"
    Unfocused       "k/w -/-* b/w b/- y/b* k/w k/w"
    Typed           "w/b -/-* w/b w/b w/b w/c w/b"
    TabOnBorder     "g/g -/-# g/g g/g c/c -/-* g/g"
    TabOn           "k/g -/-# k/g k/g k/c g/k* k/g"
    TabOffBorder    "b/b -/-~ k/w* b/- y/b* -/- b/b"
    TabOff          "k/b -/-~ k/w* b/- c/b c/k k/b"
    CheckBox        "c/- -/-* b/w b/- c/b g/k c/-"
    CheckMark       "-/-* -/- k/w k/- w/b* g/k* -/-*"
    HelpKey         "c/-* -/-* b/w b/- c/b* c/k* c/-*"
}
/// The names of the schemes, as the setup screen lists them.
pub const SCHEMES: [&str; 7] = [
    "Default",
    "Monochromatic",
    "Black on White",
    "Light Terminal",
    "MC",
    "Black Night",
    "Broken Gray",
];
pub const MONOCHROME: usize = 1;

pub struct Theme {
    styles: Vec<Style>,
    pub monochrome: bool,
}
impl Theme {
    /// A terminal of eight colors has no gray: it makes one of bold black.
    pub fn new(scheme: usize, colors: u16) -> Self {
        let scheme = if colors == 0 { MONOCHROME } else { scheme };
        let styles = LOOKS
            .iter()
            .map(|looks| {
                let mut style = style(looks.split(' ').nth(scheme).unwrap_or("-/-"));
                if colors < 16 && style.fg == 8 {
                    style.fg = 0;
                    style.attributes |= BOLD;
                }
                style
            })
            .collect();
        Self {
            styles,
            monochrome: scheme == MONOCHROME,
        }
    }
    pub fn get(&self, part: El) -> Style {
        self.styles[part as usize]
    }
}
fn style(look: &str) -> Style {
    let color = |c: u8| match c {
        b'K' => 8,
        _ => b"krgybmcw"
            .iter()
            .position(|&k| k == c)
            .map_or(PLAIN, |n| n as u8),
    };
    let mut style = NORMAL;
    for (n, c) in look.bytes().enumerate() {
        match (n, c) {
            (0, _) => style.fg = color(c),
            (2, _) => style.bg = color(c),
            (_, b'*') => style.attributes |= BOLD,
            (_, b'~') => style.attributes |= DIM,
            (_, b'#') => style.attributes |= REVERSE,
            _ => (),
        }
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_has_a_look_in_every_scheme() {
        for looks in LOOKS {
            assert_eq!(looks.split(' ').count(), SCHEMES.len(), "{looks}");
        }
        let theme = Theme::new(0, 8);
        let gray = theme.get(El::Shadow);
        assert_eq!((gray.fg, gray.attributes), (0, BOLD));
        assert!(Theme::new(0, 0).monochrome);
    }
}
