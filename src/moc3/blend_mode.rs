#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ColorBlendMode {
    #[default]
    Normal = 0,
    AddCompatible = 1,
    MultiplyCompatible = 2,
    Add = 3,
    AddGlow = 4,
    Darken = 5,
    Multiply = 6,
    ColorBurn = 7,
    LinearBurn = 8,
    Lighten = 9,
    Screen = 10,
    ColorDodge = 11,
    Overlay = 12,
    SoftLight = 13,
    HardLight = 14,
    LinearLight = 15,
    Hue = 16,
    Color = 17,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum AlphaBlendMode {
    #[default]
    Over = 0,
    Atop = 1,
    Out = 2,
    ConjointOver = 3,
    DisjointOver = 4,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub struct Moc3BlendMode {
    color: ColorBlendMode,
    alpha: AlphaBlendMode,
}

impl Moc3BlendMode {
    pub fn new(color: ColorBlendMode, alpha: AlphaBlendMode) -> Self {
        Self { color, alpha }
    }
    pub fn color(self) -> ColorBlendMode {
        self.color
    }
    pub fn alpha(self) -> AlphaBlendMode {
        self.alpha
    }

    pub fn from_raw(value: i32) -> Option<Self> {
        use ColorBlendMode::*;
        if value < 0 || value >> 16 != 0 {
            return None;
        }
        let color = match value & 255 {
            0 => Normal,
            1 => AddCompatible,
            2 => MultiplyCompatible,
            3 => Add,
            4 => AddGlow,
            5 => Darken,
            6 => Multiply,
            7 => ColorBurn,
            8 => LinearBurn,
            9 => Lighten,
            10 => Screen,
            11 => ColorDodge,
            12 => Overlay,
            13 => SoftLight,
            14 => HardLight,
            15 => LinearLight,
            16 => Hue,
            17 => Color,
            _ => return None,
        };
        let alpha = match (value >> 8) & 255 {
            0 => AlphaBlendMode::Over,
            1 => AlphaBlendMode::Atop,
            2 => AlphaBlendMode::Out,
            3 => AlphaBlendMode::ConjointOver,
            4 => AlphaBlendMode::DisjointOver,
            _ => return None,
        };
        Some(Self { color, alpha })
    }
}
