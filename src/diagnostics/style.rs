//! How the panel looks: everything a game changes to make it its own.

use std::borrow::Cow;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::text::{FontSize, LetterSpacing};

/// The diagnostics panel's look. Give it to [`NetDebugPlugin::style`](crate::NetDebugPlugin::style),
/// or insert it at any time: an open panel is rebuilt when it changes.
///
/// Every length is in the panel's own pixels, turned into real ones by [`scale`](Self::scale).
///
/// ```rust,ignore
/// NetDebugPlugin::default().style(DiagnosticsStyle {
///     title: "PERFORMANCE".into(),
///     scale: DiagnosticsScale::window_height(720.0),
///     corner: PanelCorner::TopRight,
///     colors: DiagnosticsColors { limit: MY_ACCENT, ..default() },
///     fonts: DiagnosticsFonts::all(my_font.clone()),
///     ..default()
/// })
/// ```
#[derive(Resource, Clone)]
pub struct DiagnosticsStyle {
    /// The panel's title.
    pub title: Cow<'static, str>,
    /// What to do when the graphics card holds the frame rate back, after "It takes 9.0 ms a
    /// frame: ". Name the game's own settings here.
    pub graphics_advice: Cow<'static, str>,
    /// The names of the graphics card's parts: the shadow maps, the solid objects, the see-through
    /// ones, the objects of the cameras that draw over another's picture, the post-processing, and
    /// the interface ([`FrameParts::gpu`](super::FrameParts::gpu) has what is in each).
    pub gpu_parts: [Cow<'static, str>; 6],
    /// How the panel's pixels become the window's.
    pub scale: DiagnosticsScale,
    /// The corner of the window the panel sits in, and how far from its edges.
    pub corner: PanelCorner,
    pub margin: f32,
    /// The width of each of the two columns.
    pub column_width: f32,
    /// Between the panel's edge and its content, and between its parts.
    pub padding: f32,
    pub gap: f32,
    /// The panel's border, and how round its shapes' corners are. Not used where [`shape`](Self::shape)
    /// draws them.
    pub border: f32,
    pub corner_radius: f32,
    pub fonts: DiagnosticsFonts,
    pub colors: DiagnosticsColors,
    /// Draws the panel's shapes instead of plain rectangles.
    pub shape: Option<ShapeHook>,
    /// Makes the panel's buttons instead of plain ones.
    pub button: Option<ButtonHook>,
    pub z_index: i32,
}

impl Default for DiagnosticsStyle {
    fn default() -> Self {
        Self {
            title: "Diagnostics".into(),
            graphics_advice: "lower the graphics settings".into(),
            gpu_parts: [
                "Shadows".into(),
                "Solid objects".into(),
                "See-through".into(),
                "Other cameras".into(),
                "Effects".into(),
                "Interface".into(),
            ],
            scale: DiagnosticsScale::default(),
            corner: PanelCorner::TopLeft,
            margin: 10.0,
            column_width: 322.0,
            padding: 12.0,
            gap: 10.0,
            border: 1.0,
            corner_radius: 4.0,
            fonts: DiagnosticsFonts::default(),
            colors: DiagnosticsColors::default(),
            shape: None,
            button: None,
            z_index: i32::MAX,
        }
    }
}

/// The corner of the window the panel sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelCorner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// How the panel's pixels become lengths, font sizes and letter spacings: [`px`](Self::px),
/// [`window_height`](Self::window_height), or functions of the game's own.
#[derive(Clone)]
pub struct DiagnosticsScale {
    pub length: Arc<dyn Fn(f32) -> Val + Send + Sync>,
    pub font_size: Arc<dyn Fn(f32) -> FontSize + Send + Sync>,
    pub letter_spacing: Arc<dyn Fn(f32) -> LetterSpacing + Send + Sync>,
}

impl Default for DiagnosticsScale {
    fn default() -> Self {
        Self::px(1.0)
    }
}

impl DiagnosticsScale {
    /// Each of the panel's pixels is `k` logical ones, whatever the window's size.
    pub fn px(k: f32) -> Self {
        Self {
            length: Arc::new(move |x| Val::Px(x * k)),
            font_size: Arc::new(move |x| FontSize::Px(x * k)),
            letter_spacing: Arc::new(move |x| LetterSpacing::Px(x * k)),
        }
    }

    /// The window is `pixels` of the panel's tall, so the panel covers the same part of any
    /// window. Letter spacing has no such unit: it stays in logical pixels.
    pub fn window_height(pixels: f32) -> Self {
        let k = 100.0 / pixels;
        Self {
            length: Arc::new(move |x| Val::Vh(x * k)),
            font_size: Arc::new(move |x| FontSize::Vh(x * k)),
            letter_spacing: Arc::new(LetterSpacing::Px),
        }
    }
}

/// A kind of text's font.
#[derive(Clone, Default)]
pub struct DiagnosticsFont {
    /// Face, weight, width, style, features. Its size is replaced by the text's own, times
    /// [`size`](Self::size).
    pub font: TextFont,
    /// The text's size is multiplied by this (0 counts as 1), for a face that runs large or small.
    pub size: f32,
    /// Letter spacing, as a share of the font size.
    pub letter_spacing: f32,
    pub uppercase: bool,
}

impl From<TextFont> for DiagnosticsFont {
    fn from(font: TextFont) -> Self {
        Self { font, ..default() }
    }
}

/// The fonts of the panel's kinds of text.
#[derive(Clone)]
pub struct DiagnosticsFonts {
    /// The panel's title.
    pub title: DiagnosticsFont,
    /// A graph's or a part's name.
    pub heading: DiagnosticsFont,
    /// The large figures, and the marks beside them.
    pub figure: DiagnosticsFont,
    /// The buttons' labels (not used by a [`ButtonHook`]).
    pub button: DiagnosticsFont,
    /// Everything else.
    pub body: DiagnosticsFont,
}

impl DiagnosticsFonts {
    /// One font for everything.
    pub fn all(font: impl Into<DiagnosticsFont>) -> Self {
        let font = font.into();
        Self {
            title: font.clone(),
            heading: font.clone(),
            figure: font.clone(),
            button: font.clone(),
            body: font,
        }
    }
}

impl Default for DiagnosticsFonts {
    fn default() -> Self {
        Self::all(DiagnosticsFont {
            // Bevy's own font is a wide one.
            size: 0.86,
            ..default()
        })
    }
}

/// The panel's colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiagnosticsColors {
    pub panel: Color,
    pub panel_border: Color,
    /// The parts of the panel, over [`panel`](Self::panel).
    pub card: Color,
    /// Titles and figures.
    pub text: Color,
    /// The advanced view's text.
    pub text_body: Color,
    /// Names beside figures.
    pub text_dim: Color,
    /// Small print.
    pub text_faint: Color,
    /// Text on a badge.
    pub text_on_badge: Color,
    /// The mark on what holds the frame rate back.
    pub limit: Color,
    /// The marks beside the alerts.
    pub bad: Color,
    pub notice: Color,
    pub button: Color,
    pub button_selected: Color,
    pub button_text: Color,
    pub button_text_selected: Color,
    /// The graphs' background, their grid lines, and the dashed line of the display's rate.
    pub plot: Color,
    pub plot_grid: Color,
    pub plot_budget: Color,
    /// The line of a graph of one value.
    pub plot_line: Color,
    /// The parts of the stacked graphs, from the bottom: the graphics card's take all six, the main
    /// thread's the first three, the render thread's the next two. The defaults were checked for every kind of colour vision:
    /// neighbours stay apart on a dark plot.
    pub parts: [Color; 6],
}

impl Default for DiagnosticsColors {
    fn default() -> Self {
        let white = |alpha| Color::srgba(1.0, 1.0, 1.0, alpha);
        Self {
            // Opaque: small figures over whatever the game shows.
            panel: Color::srgb(0.055, 0.060, 0.072),
            panel_border: white(0.12),
            card: white(0.02),
            text: Color::WHITE,
            text_body: white(0.85),
            text_dim: white(0.58),
            text_faint: white(0.42),
            text_on_badge: Color::srgb(0.05, 0.06, 0.07),
            limit: Color::srgb(1.0, 0.62, 0.20),
            bad: Color::srgb(1.0, 0.36, 0.30),
            notice: Color::srgb(1.0, 0.85, 0.25),
            button: Color::srgb(0.18, 0.18, 0.20),
            button_selected: Color::srgb(0.86, 0.88, 0.92),
            button_text: Color::WHITE,
            button_text_selected: Color::srgb(0.05, 0.06, 0.07),
            plot: Color::srgb_u8(7, 9, 12),
            plot_grid: Color::srgb_u8(38, 42, 50),
            plot_budget: Color::srgb_u8(150, 156, 168),
            plot_line: Color::srgb_u8(226, 230, 238),
            parts: [
                Color::srgb_u8(47, 139, 255),
                Color::srgb_u8(224, 102, 26),
                Color::srgb_u8(31, 168, 116),
                Color::srgb_u8(144, 133, 233),
                Color::srgb_u8(201, 133, 0),
                Color::srgb_u8(209, 71, 127),
            ],
        }
    }
}

/// A shape of the panel a [`ShapeHook`] may draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelShape {
    /// Behind everything.
    Panel,
    /// Behind a part of the panel.
    Card,
    /// Behind "LIMIT", beside what holds the frame rate back.
    LimitBadge,
    /// Behind the sign of an alert.
    AlertBadge(super::Severity),
}

/// Draws one of the panel's shapes: inserts whatever the game draws its own with (a UI material, an
/// image, a gradient) on the shape's node, which has its `Node` already and no background.
pub type ShapeHook = Arc<dyn Fn(PanelShape, &mut EntityCommands) + Send + Sync>;

/// Makes one of the panel's buttons: the entity has a [`PanelButton`] and nothing to show yet.
/// Insert a `Node`, a look and children on it. It must fire `bevy::ui_widgets::Activate`, as
/// `bevy::ui_widgets::Button` does; it has that component already. When the choice moves, only
/// [`PanelButton::selected`] changes: repaint on `Changed<PanelButton>`.
pub type ButtonHook = Arc<dyn Fn(&PanelButton, &mut EntityCommands) + Send + Sync>;

/// One of the panel's buttons.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct PanelButton {
    pub label: String,
    /// It is the current choice of its row.
    pub selected: bool,
}

impl DiagnosticsStyle {
    pub(super) fn len(&self, x: f32) -> Val {
        (self.scale.length)(x)
    }

    /// The panel's width inside its padding.
    pub(super) fn inner_width(&self) -> f32 {
        2.0 * self.column_width + self.gap
    }

    pub(super) fn text(
        &self,
        font: &DiagnosticsFont,
        words: &str,
        size: f32,
        color: Color,
    ) -> impl Bundle + use<> {
        let size = size * if font.size > 0.0 { font.size } else { 1.0 };
        let mut words = words.to_owned();
        if font.uppercase {
            words = words.to_uppercase();
        }
        (
            Text::new(words),
            TextFont {
                font_size: (self.scale.font_size)(size),
                ..font.font.clone()
            },
            (self.scale.letter_spacing)(font.letter_spacing * size),
            TextColor(color),
        )
    }

    /// A text of one line.
    pub(super) fn line(
        &self,
        font: &DiagnosticsFont,
        words: &str,
        size: f32,
        color: Color,
    ) -> impl Bundle + use<> {
        (self.text(font, words, size, color), TextLayout::no_wrap())
    }

    /// Give a shape its look.
    pub(super) fn draw(&self, shape: PanelShape, entity: &mut EntityCommands) {
        if let Some(hook) = &self.shape {
            hook(shape, entity);
            return;
        }
        let c = &self.colors;
        entity.insert(BackgroundColor(match shape {
            PanelShape::Panel => c.panel,
            PanelShape::Card => c.card,
            PanelShape::LimitBadge => c.limit,
            PanelShape::AlertBadge(super::Severity::Bad) => c.bad,
            PanelShape::AlertBadge(super::Severity::Notice) => c.notice,
        }));
        if shape == PanelShape::Panel {
            entity.insert(BorderColor::all(c.panel_border));
        }
    }

    /// The corners of a shape's node, and the panel's border: none where the hook draws them.
    pub(super) fn corners(&self, k: f32) -> BorderRadius {
        match self.shape {
            Some(_) => BorderRadius::ZERO,
            None => BorderRadius::all(self.len(self.corner_radius * k)),
        }
    }

    pub(super) fn panel_border(&self) -> UiRect {
        match self.shape {
            Some(_) => UiRect::ZERO,
            None => UiRect::all(self.len(self.border)),
        }
    }
}
