use gpui::{Hsla, rgba};
use rdm_engine::Theme;

#[derive(Clone, Copy)]
pub struct Palette {
    pub root: Hsla,
    pub sidebar: Hsla,
    pub panel: Hsla,
    pub panel_alt: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub green: Hsla,
    pub red: Hsla,
    pub blue: Hsla,
    pub hover: Hsla,
}
impl Palette {
    pub fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                root: rgba(0x0b1120bd).into(),
                sidebar: rgba(0x0b1021c7).into(),
                panel: rgba(0x172238b8).into(),
                panel_alt: rgba(0x1d2a43b8).into(),
                border: rgba(0x9bb9ed28).into(),
                text: rgba(0xe8eefbff).into(),
                muted: rgba(0x98a9c4ff).into(),
                faint: rgba(0x6f819eff).into(),
                accent: rgba(0xff865bff).into(),
                accent_soft: rgba(0xff865b24).into(),
                green: rgba(0x68e0bdff).into(),
                red: rgba(0xff798cff).into(),
                blue: rgba(0x82b5ffff).into(),
                hover: rgba(0xffffff0d).into(),
            },
            Theme::Light => Self {
                root: rgba(0xe8eff6d9).into(),
                sidebar: rgba(0xf4f8ffdf).into(),
                panel: rgba(0xffffffca).into(),
                panel_alt: rgba(0xe9f0facf).into(),
                border: rgba(0x3855772b).into(),
                text: rgba(0x17243bff).into(),
                muted: rgba(0x52647eff).into(),
                faint: rgba(0x7789a3ff).into(),
                accent: rgba(0xd95b32ff).into(),
                accent_soft: rgba(0xff865b26).into(),
                green: rgba(0x118a6bff).into(),
                red: rgba(0xcf3d59ff).into(),
                blue: rgba(0x2f76d8ff).into(),
                hover: rgba(0x2036530c).into(),
            },
        }
    }
}
