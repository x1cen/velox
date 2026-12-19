use iced::widget::{button, container, progress_bar};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

#[derive(Debug, Clone, Copy)]
pub struct VeloxPalette {
    pub bg: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub surface_hover: Color,
    pub border: Color,
    pub border_strong: Color,
    pub text: Color,
    pub text_muted: Color,
    pub cyan: Color,
    pub cyan_soft: Color,
    pub amber: Color,
    pub amber_soft: Color,
    pub green: Color,
    pub green_soft: Color,
    pub red: Color,
    pub red_soft: Color,
}

impl VeloxPalette {
    pub fn dark() -> Self {
        Self {
            bg: Color::from_rgb8(0x0B, 0x0F, 0x16),
            surface: Color::from_rgb8(0x13, 0x19, 0x24),
            surface_alt: Color::from_rgb8(0x19, 0x22, 0x31),
            surface_hover: Color::from_rgb8(0x1F, 0x2A, 0x3C),
            border: Color::from_rgb8(0x23, 0x2E, 0x42),
            border_strong: Color::from_rgb8(0x33, 0x41, 0x55),
            text: Color::from_rgb8(0xE8, 0xEE, 0xF7),
            text_muted: Color::from_rgb8(0x8B, 0x9B, 0xB4),
            cyan: Color::from_rgb8(0x22, 0xD3, 0xEE),
            cyan_soft: Color::from_rgba8(0x22, 0xD3, 0xEE, 0.14),
            amber: Color::from_rgb8(0xF9, 0x73, 0x16),
            amber_soft: Color::from_rgba8(0xF9, 0x73, 0x16, 0.16),
            green: Color::from_rgb8(0x22, 0xC5, 0x5E),
            green_soft: Color::from_rgba8(0x22, 0xC5, 0x5E, 0.15),
            red: Color::from_rgb8(0xEF, 0x44, 0x44),
            red_soft: Color::from_rgba8(0xEF, 0x44, 0x44, 0.16),
        }
    }

    pub fn light() -> Self {
        Self {
            bg: Color::from_rgb8(0xF1, 0xF5, 0xF9),
            surface: Color::from_rgb8(0xFF, 0xFF, 0xFF),
            surface_alt: Color::from_rgb8(0xF8, 0xFA, 0xFC),
            surface_hover: Color::from_rgb8(0xE2, 0xE8, 0xF0),
            border: Color::from_rgb8(0xDB, 0xE3, 0xEC),
            border_strong: Color::from_rgb8(0xCB, 0xD5, 0xE1),
            text: Color::from_rgb8(0x0F, 0x17, 0x2A),
            text_muted: Color::from_rgb8(0x64, 0x74, 0x8B),
            cyan: Color::from_rgb8(0x08, 0x91, 0xB2),
            cyan_soft: Color::from_rgba8(0x08, 0x91, 0xB2, 0.12),
            amber: Color::from_rgb8(0xEA, 0x58, 0x0C),
            amber_soft: Color::from_rgba8(0xEA, 0x58, 0x0C, 0.14),
            green: Color::from_rgb8(0x16, 0xA3, 0x4A),
            green_soft: Color::from_rgba8(0x16, 0xA3, 0x4A, 0.13),
            red: Color::from_rgb8(0xDC, 0x26, 0x26),
            red_soft: Color::from_rgba8(0xDC, 0x26, 0x26, 0.12),
        }
    }
}

pub fn app_bg(p: VeloxPalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.bg)),
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn card_style(p: VeloxPalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.surface)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.12),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 8.0,
        },
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn selected_card_style(p: VeloxPalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.surface_alt)),
        border: Border {
            color: p.cyan,
            width: 1.5,
            radius: 10.0.into(),
        },
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn inset_style(p: VeloxPalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.surface_alt)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 8.0.into(),
        },
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn bar_style(p: VeloxPalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.surface)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 0.0.into(),
        },
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn banner_style(bg: Color, border_color: Color, text_color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_color,
            width: 1.2,
            radius: 8.0.into(),
        },
        text_color: Some(text_color),
        ..Default::default()
    }
}

pub fn pill_style(bg: Color, fg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::from_rgba(fg.r, fg.g, fg.b, 0.35),
            width: 1.0,
            radius: 999.0.into(),
        },
        text_color: Some(fg),
        ..Default::default()
    }
}

pub fn drop_overlay_style(p: VeloxPalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            p.bg.r, p.bg.g, p.bg.b, 0.90,
        ))),
        border: Border {
            color: p.cyan,
            width: 2.5,
            radius: 14.0.into(),
        },
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn primary_button(p: VeloxPalette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let base = p.cyan;
        let bg = match status {
            button::Status::Hovered => Color::from_rgb(
                (base.r + 0.08).min(1.0),
                (base.g + 0.08).min(1.0),
                (base.b + 0.05).min(1.0),
            ),
            button::Status::Pressed => Color::from_rgb(
                (base.r - 0.08).max(0.0),
                (base.g - 0.08).max(0.0),
                (base.b - 0.08).max(0.0),
            ),
            button::Status::Disabled => Color::from_rgba(base.r, base.g, base.b, 0.35),
            _ => base,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::from_rgb8(0x06, 0x10, 0x19),
            border: Border {
                radius: 7.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

pub fn secondary_button(p: VeloxPalette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => p.surface_hover,
            button::Status::Pressed => p.border,
            button::Status::Disabled => p.surface,
            _ => p.surface_alt,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if status == button::Status::Disabled {
                p.text_muted
            } else {
                p.text
            },
            border: Border {
                color: p.border_strong,
                width: 1.0,
                radius: 7.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn danger_button(p: VeloxPalette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => Color::from_rgba(p.red.r, p.red.g, p.red.b, 0.28),
            button::Status::Pressed => Color::from_rgba(p.red.r, p.red.g, p.red.b, 0.38),
            _ => p.red_soft,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: p.red,
            border: Border {
                color: Color::from_rgba(p.red.r, p.red.g, p.red.b, 0.45),
                width: 1.0,
                radius: 7.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn ghost_button(p: VeloxPalette, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if active {
            Some(Background::Color(p.cyan_soft))
        } else {
            match status {
                button::Status::Hovered => Some(Background::Color(p.surface_hover)),
                button::Status::Pressed => Some(Background::Color(p.border)),
                _ => None,
            }
        };
        button::Style {
            background: bg,
            text_color: if active { p.cyan } else { p.text_muted },
            border: Border {
                color: if active {
                    Color::from_rgba(p.cyan.r, p.cyan.g, p.cyan.b, 0.45)
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn velox_progress(p: VeloxPalette, bar_color: Color) -> impl Fn(&Theme) -> progress_bar::Style {
    move |_| progress_bar::Style {
        background: Background::Color(p.surface_alt),
        bar: Background::Color(bar_color),
        border: Border {
            color: p.border,
            width: 0.5,
            radius: 999.0.into(),
        },
    }
}
