//! How the interface looks: its letters and its colours, light and dark.

use std::sync::Arc;

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Style,
    TextStyle, Theme, Vec2, Visuals,
};

/// Noto Sans, which has the letters of every language written with ours, the
/// Greek and the Cyrillic ones. Its licence lies beside it.
const REGULAR: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");
const SEMI_BOLD: &[u8] = include_bytes!("../fonts/NotoSans-SemiBold.ttf");

const REGULAR_NAME: &str = "regular";
const STRONG_NAME: &str = "strong";

/// The colours of one theme.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Colours {
    /// Behind everything.
    pub(crate) back: Color32,
    /// Behind what belongs together.
    pub(crate) card: Color32,
    /// Behind what is typed.
    pub(crate) field: Color32,
    /// What is read.
    pub(crate) ink: Color32,
    /// What is read second.
    pub(crate) faded: Color32,
    /// Around what belongs together.
    pub(crate) line: Color32,
    /// Around what can be pressed or typed in.
    pub(crate) edge: Color32,
    /// The one thing to do, and what is chosen.
    pub(crate) accent: Color32,
    /// What is read on that.
    pub(crate) on_accent: Color32,
    /// Where the pointer is.
    pub(crate) under_pointer: Color32,
    /// Others may come in.
    pub(crate) open: Color32,
    /// Something went wrong.
    pub(crate) wrong: Color32,
}

const LIGHT: Colours = Colours {
    back: Color32::from_rgb(0xF3, 0xF5, 0xF8),
    card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    field: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    ink: Color32::from_rgb(0x1B, 0x23, 0x2E),
    faded: Color32::from_rgb(0x56, 0x62, 0x72),
    line: Color32::from_rgb(0xD5, 0xDB, 0xE3),
    edge: Color32::from_rgb(0x80, 0x8B, 0x9A),
    accent: Color32::from_rgb(0x1D, 0x5F, 0xAE),
    on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    under_pointer: Color32::from_rgb(0xE4, 0xEA, 0xF2),
    open: Color32::from_rgb(0x1C, 0x7C, 0x4C),
    wrong: Color32::from_rgb(0xB0, 0x2A, 0x2A),
};

const DARK: Colours = Colours {
    back: Color32::from_rgb(0x16, 0x1A, 0x20),
    card: Color32::from_rgb(0x1F, 0x25, 0x2D),
    field: Color32::from_rgb(0x16, 0x1A, 0x20),
    ink: Color32::from_rgb(0xE7, 0xEB, 0xF1),
    faded: Color32::from_rgb(0xA3, 0xAE, 0xBC),
    line: Color32::from_rgb(0x34, 0x3D, 0x49),
    edge: Color32::from_rgb(0x75, 0x81, 0x90),
    accent: Color32::from_rgb(0x8A, 0xB9, 0xF4),
    on_accent: Color32::from_rgb(0x10, 0x1C, 0x2B),
    under_pointer: Color32::from_rgb(0x2C, 0x34, 0x3F),
    open: Color32::from_rgb(0x6F, 0xCF, 0x9C),
    wrong: Color32::from_rgb(0xF5, 0x9A, 0x95),
};

impl Colours {
    pub(crate) fn of(theme: Theme) -> &'static Self {
        match theme {
            Theme::Light => &LIGHT,
            Theme::Dark => &DARK,
        }
    }
}

/// The letters of titles, and of what is chosen or done.
pub(crate) fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(STRONG_NAME.into()))
}

/// Gives the interface its looks, in both themes.
pub(crate) fn put_on(ctx: &Context) {
    ctx.set_fonts(fonts());
    for theme in [Theme::Light, Theme::Dark] {
        ctx.set_style_of(theme, style(theme));
    }
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    for (name, font) in [(REGULAR_NAME, REGULAR), (STRONG_NAME, SEMI_BOLD)] {
        let font = Arc::new(FontData::from_static(font));
        fonts.font_data.insert(name.to_owned(), font);
    }
    for (family, name) in [
        (FontFamily::Proportional, REGULAR_NAME),
        (FontFamily::Monospace, REGULAR_NAME),
        (FontFamily::Name(STRONG_NAME.into()), STRONG_NAME),
    ] {
        fonts.families.insert(family, vec![name.to_owned()]);
    }
    fonts
}

fn style(theme: Theme) -> Style {
    let regular = FontId::proportional;
    let mut style = Style {
        text_styles: [
            (TextStyle::Small, regular(13.0)),
            (TextStyle::Body, regular(15.0)),
            (TextStyle::Button, regular(15.0)),
            (TextStyle::Monospace, regular(15.0)),
            (TextStyle::Heading, strong(22.0)),
        ]
        .into(),
        visuals: visuals(theme),
        ..Style::default()
    };
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(14.0, 6.0);
    // High enough to be hit without aiming.
    style.spacing.interact_size.y = 34.0;
    style.spacing.icon_width = 18.0;
    style.spacing.icon_width_inner = 10.0;
    style.spacing.icon_spacing = 8.0;
    style
}

fn visuals(theme: Theme) -> Visuals {
    let colours = Colours::of(theme);
    let mut visuals = theme.default_visuals();
    visuals.panel_fill = colours.back;
    visuals.window_fill = colours.card;
    visuals.extreme_bg_color = colours.field;
    visuals.text_edit_bg_color = Some(colours.field);
    visuals.weak_text_color = Some(colours.faded);
    visuals.hyperlink_color = colours.accent;
    visuals.error_fg_color = colours.wrong;
    visuals.warn_fg_color = colours.wrong;
    visuals.selection.bg_fill = colours.accent.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(2.0, colours.accent);

    let widgets = &mut visuals.widgets;
    for (state, fill, line) in [
        (
            &mut widgets.noninteractive,
            colours.card,
            (1.0, colours.line),
        ),
        (&mut widgets.inactive, colours.card, (1.0, colours.edge)),
        (
            &mut widgets.hovered,
            colours.under_pointer,
            (1.0, colours.faded),
        ),
        // Pressed, or reached with the keyboard, which has to be seen.
        (
            &mut widgets.active,
            colours.under_pointer,
            (2.0, colours.ink),
        ),
        (
            &mut widgets.open,
            colours.under_pointer,
            (1.0, colours.faded),
        ),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::from(line);
        state.fg_stroke = Stroke::new(1.5, colours.ink);
        state.corner_radius = CornerRadius::same(6);
        state.expansion = 0.0;
    }
    visuals
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much lighter one colour is than the other, as WCAG 2 measures it.
    fn contrast(one: Color32, other: Color32) -> f32 {
        let luminance = |colour: Color32| {
            let [r, g, b, _] = eframe::egui::Rgba::from(colour).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn everything_that_is_read_stands_out_from_what_is_behind_it() {
        /// What WCAG 2.1 asks of small letters, at its level AA.
        const ENOUGH: f32 = 4.5;
        /// And of the edge of what is used.
        const ENOUGH_FOR_AN_EDGE: f32 = 3.0;
        for theme in [Theme::Light, Theme::Dark] {
            let colours = Colours::of(theme);
            for behind in [colours.back, colours.card, colours.field] {
                assert!(contrast(colours.edge, behind) >= ENOUGH_FOR_AN_EDGE);
                for read in [colours.ink, colours.faded, colours.wrong, colours.open] {
                    let contrast = contrast(read, behind);
                    assert!(
                        contrast >= ENOUGH,
                        "{theme:?}: {read:?} on {behind:?}: {contrast}"
                    );
                }
            }
            for (read, behind) in [
                (colours.on_accent, colours.accent),
                (colours.ink, colours.under_pointer),
            ] {
                assert!(contrast(read, behind) >= ENOUGH, "{theme:?}: {read:?}");
            }
        }
    }
}
