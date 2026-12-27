//! The panel behind the toggle key (F3): what makes the frames slow or the ping bad, at a glance.
//!
//! - **Graphs** (what it opens on): the frame time, and the ping with its parts; under them the
//!   processor's and the graphics card's times with what they are made of; then the alerts, what is
//!   out of the ordinary in words.
//! - **Advanced**: the transport's figures and [`NetDebugExtras`](crate::NetDebugExtras) as text,
//!   with the network simulation's presets — the only place that shows them.
//!
//! Two buttons choose the view; for a game that holds the mouse, Shift + the toggle key does.
//!
//! [`NetDebugPlugin`](crate::NetDebugPlugin) installs it. What a game brings:
//!
//! - its look: [`DiagnosticsStyle`];
//! - when the toggle key is something else's: a condition on [`DiagnosticsSystems::Keys`];
//! - what the panel cannot know: alerts of its own ([`DiagnosticsAlerts`]), its players' names
//!   ([`PeerLabel`]), its simulation's time ([`SimulationTime`]).
//!
//! See `docs/diagnostics.md`.
//!
//! Closed, the panel is no entity at all; what is kept meanwhile is a few clock reads and one entry
//! a frame.

mod alerts;
mod graph;
mod history;
mod probe;
mod style;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui::ComputedNode;
use bevy::ui_widgets::{Activate, ActivateOnPress, Button};

pub use alerts::{Alert, DiagnosticsAlerts, Facts, FrameFacts, Limit, PeerFacts, Severity};
pub use history::{DiagnosticsHistory, PeerLabel, PingParts};
pub use probe::{FrameParts, SimulationTime};
pub use style::{
    ButtonHook, DiagnosticsColors, DiagnosticsFont, DiagnosticsFonts, DiagnosticsScale,
    DiagnosticsStyle, PanelButton, PanelCorner, PanelShape, ShapeHook,
};

use crate::{NetDebugConfig, NetPreset, NetSim};
use graph::{Marks, Paper, Plot, Rgb};
use history::{FRAME_SPAN, PING_SPAN, Sources};
use probe::{GPU_PARTS, MAIN_PARTS, RENDER_PARTS};

/// The panel's two views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiagnosticsView {
    #[default]
    Graphs,
    Advanced,
}

/// Whether the panel is open, and on what (kept while closed). Write it to open the panel from a
/// menu or a console.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    pub open: bool,
    pub view: DiagnosticsView,
}

/// The panel's system sets, in `Update`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiagnosticsSystems {
    /// Reading the toggle key. Give it a run condition where that key is something else's:
    ///
    /// ```rust,ignore
    /// app.configure_sets(Update, DiagnosticsSystems::Keys.run_if(not(in_state(Screen::Editor))));
    /// ```
    Keys,
    /// Building and filling the open panel.
    Panel,
}

/// Added by `NetDebugPlugin::build`.
pub(crate) fn plugin(app: &mut App) {
    probe::plugin(app);
    app.init_resource::<Diagnostics>()
        .init_resource::<DiagnosticsStyle>()
        .init_resource::<DiagnosticsAlerts>()
        .init_resource::<DiagnosticsHistory>()
        .init_resource::<Shown>()
        .configure_sets(
            Update,
            (DiagnosticsSystems::Keys, DiagnosticsSystems::Panel).chain(),
        )
        .add_systems(
            Update,
            (
                history::record.before(DiagnosticsSystems::Panel),
                keys.in_set(DiagnosticsSystems::Keys),
                (
                    rebuild,
                    read_figures.run_if(showing(DiagnosticsView::Graphs)),
                    (write_texts, write_alerts, tag_the_limit).run_if(
                        showing(DiagnosticsView::Graphs).and_then(resource_changed::<Shown>),
                    ),
                    (crate::netdebug::write_metrics_text, light_presets)
                        .run_if(showing(DiagnosticsView::Advanced)),
                    tint_buttons,
                )
                    .chain()
                    .in_set(DiagnosticsSystems::Panel),
            ),
        )
        .add_systems(
            PostUpdate,
            paint
                .run_if(showing(DiagnosticsView::Graphs))
                .after(bevy::ui::UiSystems::Layout),
        )
        .add_observer(press);
}

/// Added by `NetDebugPlugin::finish`, once the render world is there.
pub(crate) fn finish(app: &mut App) {
    probe::finish(app);
}

fn showing(view: DiagnosticsView) -> impl Fn(Res<Diagnostics>) -> bool + Clone {
    move |state| state.open && state.view == view
}

// --- The tree ----------------------------------------------------------------------------------------

/// The panel (its root).
#[derive(Component)]
struct Panel;

#[derive(Component, Clone, Copy, Debug, PartialEq)]
enum Action {
    View(DiagnosticsView),
    Simulate(NetPreset),
}

/// A graph.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
enum Graph {
    Frame,
    Ping,
    Network,
    Held,
    Jitter,
    MainThread,
    RenderThread,
    GpuParts,
}

impl Graph {
    /// Its height (the panel's pixels), the least one for a graph that [grows](Self::grows).
    fn height(self) -> f32 {
        match self {
            Graph::Frame | Graph::Ping => 64.0,
            Graph::MainThread | Graph::RenderThread => 40.0,
            Graph::GpuParts => 96.0,
            _ => 34.0,
        }
    }

    /// The graph alone in its card: it takes the height the card beside it needs.
    fn grows(self) -> bool {
        matches!(self, Graph::Frame | Graph::GpuParts)
    }
}

/// A text kept up to date.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
enum Figure {
    Frame,
    Fps,
    /// The value at the top of the frames' graphs, and of the ping's.
    FrameTop,
    PartsTop,
    PingTop,
    /// A thread's whole time, and the graphics card's.
    MainThread,
    RenderThread,
    Gpu,
    Ping,
    Whose,
    Network,
    Held,
    Jitter,
    Main(usize),
    Render(usize),
    GpuPart(usize),
    /// Over the graphics card's graphs, where it cannot be measured, and the ping's with nobody
    /// connected.
    NoGpu,
    NoPing,
}

/// The mark beside what holds the frame rate back.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
enum LimitTag {
    MainThread,
    RenderThread,
    Gpu,
}

impl LimitTag {
    /// Which one shows: for the processor, its busier thread's.
    fn shown(limit: Limit, frame: &FrameParts) -> Option<LimitTag> {
        match limit {
            Limit::Gpu => Some(LimitTag::Gpu),
            Limit::Cpu if frame.render_thread() > frame.main_thread() => {
                Some(LimitTag::RenderThread)
            }
            Limit::Cpu => Some(LimitTag::MainThread),
            Limit::Unknown => None,
        }
    }
}

/// Between a card's edge and what is in it.
const CARD_PADDING: f32 = 9.0;

#[derive(Component)]
struct AlertList;

/// The advanced view's text, written by `netdebug`.
#[derive(Component)]
pub(crate) struct AdvancedText;

/// Alerts shown at most: the others are counted.
const MOST_ALERTS: usize = 8;

fn column(style: &DiagnosticsStyle, gap: f32) -> Node {
    Node {
        flex_direction: FlexDirection::Column,
        row_gap: style.len(gap),
        ..default()
    }
}

fn row(style: &DiagnosticsStyle, gap: f32) -> Node {
    Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: style.len(gap),
        ..default()
    }
}

fn rebuild(
    mut commands: Commands,
    state: Res<Diagnostics>,
    style: Res<DiagnosticsStyle>,
    config: Res<NetDebugConfig>,
    mut wanted: ResMut<probe::TimeTheGpu>,
    mut shown: ResMut<Shown>,
    panels: Query<Entity, With<Panel>>,
    mut built: Local<Diagnostics>,
) {
    if *built == *state && !(state.open && style.is_changed()) {
        return;
    }
    *built = *state;
    let view = state.view;
    wanted.set_if_neq(probe::TimeTheGpu(
        state.open && view == DiagnosticsView::Graphs,
    ));
    for panel in &panels {
        commands.entity(panel).despawn();
    }
    if !state.open {
        return;
    }
    // Written again into the new tree at once.
    *shown = Shown::default();
    let look = &*style;
    let mut node = Node {
        position_type: PositionType::Absolute,
        padding: UiRect::all(look.len(look.padding)),
        border: look.panel_border(),
        border_radius: look.corners(1.5),
        ..column(look, look.gap)
    };
    let margin = look.len(look.margin);
    match look.corner {
        PanelCorner::TopLeft => (node.top, node.left) = (margin, margin),
        PanelCorner::TopRight => (node.top, node.right) = (margin, margin),
        PanelCorner::BottomLeft => (node.bottom, node.left) = (margin, margin),
        PanelCorner::BottomRight => (node.bottom, node.right) = (margin, margin),
    }
    let mut panel = commands.spawn((
        Name::new("diagnostics"),
        Panel,
        node,
        GlobalZIndex(look.z_index),
    ));
    look.draw(PanelShape::Panel, &mut panel);
    panel.with_children(|panel| {
        header(look, panel, view, config.toggle_key);
        match view {
            DiagnosticsView::Graphs => graphs(look, panel),
            DiagnosticsView::Advanced => advanced(look, panel),
        }
    });
}

/// A key as a keyboard has it: `KeyD` is "D".
fn key_name(key: KeyCode) -> String {
    let name = format!("{key:?}");
    name.strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"))
        .unwrap_or(&name)
        .to_owned()
}

fn header(
    look: &DiagnosticsStyle,
    panel: &mut ChildSpawnerCommands,
    view: DiagnosticsView,
    key: Option<KeyCode>,
) {
    let c = &look.colors;
    panel
        .spawn(Node {
            justify_content: JustifyContent::SpaceBetween,
            min_width: look.len(look.inner_width()),
            ..row(look, 10.0)
        })
        .with_children(|line| {
            line.spawn(row(look, 10.0)).with_children(|left| {
                left.spawn(look.line(&look.fonts.title, &look.title, 24.0, c.text));
                if let Some(key) = key.map(key_name) {
                    let hint = format!("{key} closes, Shift + {key} switches");
                    left.spawn(look.line(&look.fonts.body, &hint, 11.0, c.text_faint));
                }
            });
            line.spawn(row(look, 2.0)).with_children(|choice| {
                for (label, to) in [
                    ("Graphs", DiagnosticsView::Graphs),
                    ("Advanced", DiagnosticsView::Advanced),
                ] {
                    button(look, choice, Action::View(to), label, to == view);
                }
            });
        });
}

/// A button, the game's or a plain one.
fn button(
    look: &DiagnosticsStyle,
    parent: &mut ChildSpawnerCommands,
    action: Action,
    label: &str,
    selected: bool,
) {
    let button = PanelButton {
        label: label.into(),
        selected,
    };
    // Applies on the press, not when the pointer is let go.
    let mut entity = parent.spawn((Button, ActivateOnPress, action, button.clone()));
    if let Some(hook) = &look.button {
        hook(&button, &mut entity);
        return;
    }
    let (fill, ink) = button_colors(look, selected);
    entity
        .insert((
            Node {
                height: look.len(24.0),
                padding: UiRect::horizontal(look.len(10.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                border_radius: look.corners(1.0),
                ..default()
            },
            BackgroundColor(fill),
        ))
        .with_child(look.line(&look.fonts.button, label, 12.0, ink));
}

fn button_colors(look: &DiagnosticsStyle, selected: bool) -> (Color, Color) {
    let c = &look.colors;
    if selected {
        (c.button_selected, c.button_text_selected)
    } else {
        (c.button, c.button_text)
    }
}

/// The plain buttons follow the choice (a [`ButtonHook`]'s are the game's to repaint).
fn tint_buttons(
    look: Res<DiagnosticsStyle>,
    mut buttons: Query<(&PanelButton, &mut BackgroundColor, &Children), Changed<PanelButton>>,
    mut labels: Query<&mut TextColor>,
) {
    if look.button.is_some() {
        return;
    }
    for (button, mut background, children) in &mut buttons {
        let (fill, ink) = button_colors(&look, button.selected);
        background.set_if_neq(BackgroundColor(fill));
        for label in children {
            if let Ok(mut color) = labels.get_mut(*label) {
                color.set_if_neq(TextColor(ink));
            }
        }
    }
}

/// A part of the panel.
fn card<'a>(
    look: &DiagnosticsStyle,
    parent: &'a mut ChildSpawnerCommands,
    width: f32,
) -> EntityCommands<'a> {
    let mut card = parent.spawn(Node {
        width: look.len(width),
        padding: UiRect::all(look.len(CARD_PADDING)),
        border_radius: look.corners(1.0),
        ..column(look, 6.0)
    });
    look.draw(PanelShape::Card, &mut card);
    card
}

/// A graph, the value at its top edge in its corner, and a word over it when there is
/// nothing to draw.
fn plot(
    look: &DiagnosticsStyle,
    parent: &mut ChildSpawnerCommands,
    graph: Graph,
    top: Option<Figure>,
    nothing: Option<Figure>,
) {
    parent
        .spawn((
            graph,
            Node {
                width: Val::Percent(100.0),
                flex_basis: look.len(graph.height()),
                flex_grow: if graph.grows() { 1.0 } else { 0.0 },
                flex_shrink: 0.0,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(look.colors.plot),
            ImageNode::default(),
        ))
        .with_children(|inside| {
            if let Some(figure) = top {
                inside
                    .spawn(Node {
                        position_type: PositionType::Absolute,
                        left: look.len(4.0),
                        top: look.len(2.0),
                        ..default()
                    })
                    .with_child((
                        figure,
                        look.line(&look.fonts.body, "", 9.0, look.colors.text_faint),
                    ));
            }
            if let Some(figure) = nothing {
                inside.spawn((
                    figure,
                    look.line(&look.fonts.body, "", 11.0, look.colors.text_faint),
                ));
            }
        });
}

/// A graph's head: its name, its figure, and what goes with it.
fn head(
    look: &DiagnosticsStyle,
    parent: &mut ChildSpawnerCommands,
    name: &str,
    size: f32,
    figure: Figure,
    more: Option<Figure>,
    tag: Option<LimitTag>,
) {
    parent.spawn(row(look, 5.0)).with_children(|line| {
        line.spawn(look.line(
            &look.fonts.heading,
            name,
            if size < 13.0 { 10.0 } else { 11.0 },
            look.colors.text_dim,
        ));
        line.spawn((
            figure,
            look.line(&look.fonts.figure, "", size, look.colors.text),
        ));
        if let Some(more) = more {
            line.spawn((
                more,
                look.line(&look.fonts.body, "", 12.0, look.colors.text_dim),
            ));
        }
        if let Some(tag) = tag {
            let mut badge = line.spawn((
                tag,
                Node {
                    display: Display::None,
                    padding: UiRect::axes(look.len(6.0), look.len(1.0)),
                    border_radius: look.corners(0.6),
                    ..default()
                },
            ));
            look.draw(PanelShape::LimitBadge, &mut badge);
            badge.with_child(look.line(
                &look.fonts.figure,
                "LIMIT",
                9.0,
                look.colors.text_on_badge,
            ));
        }
    });
}

/// The parts of a stacked graph: a swatch, a name, a figure each.
fn legend(
    look: &DiagnosticsStyle,
    parent: &mut ChildSpawnerCommands,
    names: &[impl AsRef<str>],
    first: usize,
    figure: impl Fn(usize) -> Figure,
) {
    parent
        .spawn(Node {
            flex_wrap: FlexWrap::Wrap,
            row_gap: look.len(2.0),
            ..row(look, 10.0)
        })
        .with_children(|line| {
            for (i, name) in names.iter().enumerate() {
                line.spawn(row(look, 4.0)).with_children(|part| {
                    part.spawn((
                        Node {
                            width: look.len(8.0),
                            height: look.len(8.0),
                            ..default()
                        },
                        BackgroundColor(look.colors.parts[first + i]),
                    ));
                    part.spawn(look.line(
                        &look.fonts.body,
                        name.as_ref(),
                        11.0,
                        look.colors.text_dim,
                    ));
                    part.spawn((
                        figure(i),
                        look.line(&look.fonts.body, "", 11.0, look.colors.text),
                    ));
                });
            }
        });
}

fn graphs(look: &DiagnosticsStyle, panel: &mut ChildSpawnerCommands) {
    panel
        .spawn(Node {
            align_items: AlignItems::Stretch,
            ..row(look, look.gap)
        })
        .with_children(|line| {
            card(look, line, look.column_width).with_children(|card| {
                head(
                    look,
                    card,
                    "Frame time",
                    20.0,
                    Figure::Frame,
                    Some(Figure::Fps),
                    None,
                );
                plot(look, card, Graph::Frame, Some(Figure::FrameTop), None);
            });
            card(look, line, look.column_width).with_children(|card| {
                head(
                    look,
                    card,
                    "Ping",
                    20.0,
                    Figure::Ping,
                    Some(Figure::Whose),
                    None,
                );
                plot(
                    look,
                    card,
                    Graph::Ping,
                    Some(Figure::PingTop),
                    Some(Figure::NoPing),
                );
                card.spawn(row(look, 8.0)).with_children(|line| {
                    for (name, figure, graph) in [
                        ("Network", Figure::Network, Graph::Network),
                        ("Their side", Figure::Held, Graph::Held),
                        ("Jitter", Figure::Jitter, Graph::Jitter),
                    ] {
                        third(look, line, |part| {
                            head(look, part, name, 12.0, figure, None, None);
                            plot(look, part, graph, None, None);
                        });
                    }
                });
            });
        });
    panel
        .spawn(Node {
            align_items: AlignItems::Stretch,
            ..row(look, look.gap)
        })
        .with_children(|line| {
            card(look, line, look.column_width).with_children(|card| {
                let head = |card: &mut _, name, figure, tag| {
                    head(look, card, name, 20.0, figure, None, Some(tag));
                };
                head(
                    card,
                    "CPU: game thread",
                    Figure::MainThread,
                    LimitTag::MainThread,
                );
                plot(look, card, Graph::MainThread, Some(Figure::PartsTop), None);
                legend(look, card, &MAIN_PARTS, 0, Figure::Main);
                head(
                    card,
                    "CPU: render thread",
                    Figure::RenderThread,
                    LimitTag::RenderThread,
                );
                plot(look, card, Graph::RenderThread, None, None);
                legend(look, card, &RENDER_PARTS, MAIN_PARTS.len(), Figure::Render);
            });
            card(look, line, look.column_width).with_children(|card| {
                head(
                    look,
                    card,
                    "GPU: graphics card",
                    20.0,
                    Figure::Gpu,
                    None,
                    Some(LimitTag::Gpu),
                );
                plot(
                    look,
                    card,
                    Graph::GpuParts,
                    Some(Figure::PartsTop),
                    Some(Figure::NoGpu),
                );
                legend(look, card, &look.gpu_parts, 0, Figure::GpuPart);
            });
        });
    card(look, panel, look.inner_width()).with_children(|card| {
        title(look, card, "Alerts");
        card.spawn((AlertList, column(look, 4.0)));
    });
}

fn title(look: &DiagnosticsStyle, parent: &mut ChildSpawnerCommands, words: &str) {
    parent.spawn(look.line(&look.fonts.heading, words, 11.0, look.colors.text_dim));
}

fn third(
    look: &DiagnosticsStyle,
    line: &mut ChildSpawnerCommands,
    fill: impl FnOnce(&mut ChildSpawnerCommands),
) {
    line.spawn(Node {
        flex_basis: Val::Px(0.0),
        min_width: Val::Px(0.0),
        flex_grow: 1.0,
        ..column(look, 3.0)
    })
    .with_children(fill);
}

fn advanced(look: &DiagnosticsStyle, panel: &mut ChildSpawnerCommands) {
    panel.spawn((
        AdvancedText,
        Node {
            max_width: look.len(look.inner_width()),
            ..default()
        },
        look.text(&look.fonts.body, "", 13.0, look.colors.text_body),
    ));
    title(look, panel, "Simulate a bad connection");
    panel.spawn(row(look, 2.0)).with_children(|line| {
        for preset in NetPreset::ALL {
            button(look, line, Action::Simulate(preset), preset.label(), false);
        }
    });
}

// --- Keys and clicks ---------------------------------------------------------------------------------

fn keys(
    // `Option`: an app without an input backend has none.
    keys: Option<Res<ButtonInput<KeyCode>>>,
    config: Res<NetDebugConfig>,
    mut state: ResMut<Diagnostics>,
) {
    let (Some(key), Some(keys)) = (config.toggle_key, keys) else {
        return;
    };
    if !keys.just_pressed(key) {
        return;
    }
    if state.open && keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        state.view = match state.view {
            DiagnosticsView::Graphs => DiagnosticsView::Advanced,
            DiagnosticsView::Advanced => DiagnosticsView::Graphs,
        };
    } else {
        state.open = !state.open;
    }
}

fn press(
    activate: On<Activate>,
    actions: Query<&Action>,
    mut state: ResMut<Diagnostics>,
    mut simulation: ResMut<NetSim>,
) {
    match actions.get(activate.entity) {
        Ok(Action::View(view)) => state.view = *view,
        Ok(Action::Simulate(preset)) => {
            simulation.set_preset(*preset);
            info!("netsim: preset set to `{}`", preset.label());
        }
        Err(_) => {}
    }
}

// --- What it shows -----------------------------------------------------------------------------------

/// What the texts say: read four times a second (they would flicker at the frames' pace).
#[derive(Resource, Default)]
struct Shown {
    figures: Option<FrameParts>,
    ping: Option<PingParts>,
    facts: Facts,
    alerts: Vec<Alert>,
    /// Who the worst connection is to, and how many there are.
    whose: String,
    tops: Tops,
    read_at: Option<f64>,
}

/// The value at the top of the graphs: one for the frame's, one for all its parts', one for all the
/// ping's, so the graphs of a kind compare.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tops {
    frame: f32,
    parts: f32,
    ping: f32,
}

impl Default for Tops {
    fn default() -> Self {
        Tops {
            frame: 20.0,
            parts: 20.0,
            ping: 100.0,
        }
    }
}

fn read_figures(
    time: Res<Time<Real>>,
    history: Res<DiagnosticsHistory>,
    sources: Sources,
    look: Res<DiagnosticsStyle>,
    others: Res<DiagnosticsAlerts>,
    mut shown: ResMut<Shown>,
) {
    let now = time.elapsed_secs_f64();
    if shown.read_at.is_some_and(|at| now - at < 0.25) {
        return;
    }
    let facts = sources.facts(&history);
    let whose = match (history::worst(&facts.peers), facts.peers.len()) {
        (None, _) => String::new(),
        (Some(peer), 1) => format!("to {}", peer.name),
        (Some(peer), n) => format!("to {}, the worst of {n}", peer.name),
    };
    *shown = Shown {
        figures: history.figures(),
        ping: history.ping(),
        alerts: alerts::alerts(&facts, &look.graphics_advice, others.iter()),
        whose,
        facts,
        tops: shown.tops,
        read_at: Some(now),
    };
}

fn ms(value: f32) -> String {
    if value < 9.95 {
        format!("{value:.1} ms")
    } else {
        format!("{value:.0} ms")
    }
}

/// What a text says.
fn words(figure: Figure, shown: &Shown) -> String {
    let frame = |f: &dyn Fn(&FrameParts) -> Option<f32>| {
        shown
            .figures
            .as_ref()
            .and_then(f)
            .map(ms)
            .unwrap_or_default()
    };
    let ping = |f: fn(&PingParts) -> f32| {
        shown
            .ping
            .map(|p| format!("{:.0} ms", f(&p)))
            .unwrap_or_default()
    };
    match figure {
        Figure::Frame => frame(&|p| Some(p.frame)),
        Figure::Fps => shown
            .figures
            .filter(|p| p.frame > 0.0)
            .map(|p| {
                let fps = format!("{:.0} FPS", 1000.0 / p.frame);
                match shown.facts.frame.budget {
                    Some(budget) => format!("{fps}, display {:.0} Hz", 1000.0 / budget),
                    None => fps,
                }
            })
            .unwrap_or_default(),
        Figure::FrameTop => format!("{:.0} ms, last {FRAME_SPAN:.0} s", shown.tops.frame),
        Figure::PartsTop => format!("{:.0} ms, last {FRAME_SPAN:.0} s", shown.tops.parts),
        Figure::PingTop => format!("{:.0} ms, last {PING_SPAN:.0} s", shown.tops.ping),
        Figure::MainThread => frame(&|p| Some(p.main_thread())),
        Figure::RenderThread => frame(&|p| Some(p.render_thread())),
        Figure::Gpu => frame(&|p| p.gpu_total()),
        Figure::Ping => ping(|p| p.total()),
        Figure::Whose => shown.whose.clone(),
        Figure::Network => ping(|p| p.network),
        Figure::Held => ping(|p| p.held),
        Figure::Jitter => ping(|p| p.jitter),
        Figure::Main(i) => frame(&|p| Some(p.main[i])),
        Figure::Render(i) => frame(&|p| Some(p.render[i])),
        Figure::GpuPart(i) => frame(&|p| p.gpu.map(|parts| parts[i])),
        Figure::NoGpu => match shown.figures {
            Some(FrameParts { gpu: None, .. }) => "Not measured on this device".into(),
            _ => String::new(),
        },
        Figure::NoPing if shown.ping.is_none() => "No one connected".into(),
        Figure::NoPing => String::new(),
    }
}

fn write_texts(shown: Res<Shown>, mut texts: Query<(&Figure, &mut Text)>) {
    for (figure, mut text) in &mut texts {
        text.set_if_neq(Text(words(*figure, &shown)));
    }
}

fn tag_the_limit(shown: Res<Shown>, mut tags: Query<(&LimitTag, &mut Node)>) {
    let shows = shown
        .facts
        .frame
        .limit()
        .zip(shown.figures)
        .and_then(|(limit, frame)| LimitTag::shown(limit, &frame));
    for (tag, mut node) in &mut tags {
        let display = if shows == Some(*tag) {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
}

fn write_alerts(
    mut commands: Commands,
    look: Res<DiagnosticsStyle>,
    shown: Res<Shown>,
    list: Query<(Entity, Option<&Children>), With<AlertList>>,
    mut written: Local<Vec<Alert>>,
) {
    let Ok((list, children)) = list.single() else {
        return;
    };
    if children.is_some() && *written == shown.alerts {
        return;
    }
    let look = &*look;
    written.clone_from(&shown.alerts);
    let mut list = commands.entity(list);
    list.despawn_related::<Children>();
    list.with_children(|list| {
        if shown.alerts.is_empty() {
            list.spawn(look.line(
                &look.fonts.body,
                "Nothing out of the ordinary",
                13.0,
                look.colors.text_dim,
            ));
        }
        for alert in shown.alerts.iter().take(MOST_ALERTS) {
            let sign = match alert.severity {
                Severity::Bad => "!!",
                Severity::Notice => "!",
            };
            // What does not fit goes under its title.
            let line = Node {
                flex_wrap: FlexWrap::Wrap,
                ..row(look, 8.0)
            };
            list.spawn(line).with_children(|line| {
                let mut badge = line.spawn(Node {
                    width: look.len(20.0),
                    height: look.len(14.0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    flex_shrink: 0.0,
                    border_radius: look.corners(0.6),
                    ..default()
                });
                look.draw(PanelShape::AlertBadge(alert.severity), &mut badge);
                badge.with_child(look.line(
                    &look.fonts.figure,
                    sign,
                    11.0,
                    look.colors.text_on_badge,
                ));
                line.spawn(look.line(&look.fonts.body, &alert.title, 13.0, look.colors.text));
                line.spawn(look.line(
                    &look.fonts.body,
                    &alert.detail,
                    11.0,
                    look.colors.text_faint,
                ));
            });
        }
        if let Some(more) = shown
            .alerts
            .len()
            .checked_sub(MOST_ALERTS)
            .filter(|&n| n > 0)
        {
            list.spawn(look.line(
                &look.fonts.body,
                &format!("and {more} more"),
                11.0,
                look.colors.text_faint,
            ));
        }
    });
}

/// Paint the graphs, ten times a second, at the size their nodes have.
fn paint(
    time: Res<Time<Real>>,
    history: Res<DiagnosticsHistory>,
    look: Res<DiagnosticsStyle>,
    mut shown: ResMut<Shown>,
    mut graphs: Query<(&Graph, &ComputedNode, &mut ImageNode)>,
    images: Option<ResMut<Assets<Image>>>,
    mut painted: Local<f64>,
) {
    // An app that shows nothing has none.
    let Some(mut images) = images else { return };
    let now = time.elapsed_secs_f64();
    // A new node shows nothing yet.
    let blank = ImageNode::default().image;
    let new = graphs.iter().any(|(_, _, image)| image.image == blank);
    if !new && !look.is_changed() && now - *painted < 0.1 {
        return;
    }
    *painted = now;
    let frames = history.frame_columns();
    let pings = history.ping_columns();
    let largest = |f: &dyn Fn(&FrameParts) -> f32| frames.iter().map(f).fold(0.0, f32::max);
    let budget = shown.facts.frame.budget;
    let tops = Tops {
        frame: graph::top_for(largest(&|p| p.frame).max(budget.unwrap_or(0.0) * 1.2)),
        parts: graph::top_for(largest(&|p| p.cpu().max(p.gpu_total().unwrap_or(0.0)))),
        ping: graph::top_for(pings.iter().map(PingParts::total).fold(20.0, f32::max)),
    };
    if shown.tops != tops {
        shown.tops = tops;
    }
    let rgb = |color: Color| -> Rgb {
        let [r, g, b, _] = color.to_srgba().to_u8_array();
        [r, g, b]
    };
    let paper = Paper {
        surface: rgb(look.colors.plot),
        grid: rgb(look.colors.plot_grid),
        budget: rgb(look.colors.plot_budget),
    };
    let parts = look.colors.parts.map(rgb);
    let one = rgb(look.colors.plot_line);
    let line = |f: &dyn Fn(&FrameParts) -> f32| Marks::Line(frames.iter().map(f).collect(), one);
    let ping = |f: &dyn Fn(&PingParts) -> f32| Marks::Line(pings.iter().map(f).collect(), one);
    let stack = |n: usize, first: usize, f: &dyn Fn(&FrameParts, usize) -> f32| {
        Marks::Stack(
            (0..n)
                .map(|i| (frames.iter().map(|p| f(p, i)).collect(), parts[first + i]))
                .collect(),
        )
    };
    for (graph, node, mut image) in &mut graphs {
        let size = node.size().round().as_uvec2();
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let (marks, top, budget) = match graph {
            Graph::Frame => (line(&|p| p.frame), tops.frame, budget),
            Graph::Ping => (ping(&|p| p.total()), tops.ping, None),
            Graph::Network => (ping(&|p| p.network), tops.ping, None),
            Graph::Held => (ping(&|p| p.held), tops.ping, None),
            Graph::Jitter => (ping(&|p| p.jitter), tops.ping, None),
            Graph::MainThread => (stack(3, 0, &|p, i| p.main[i]), tops.parts, None),
            Graph::RenderThread => (stack(2, 3, &|p, i| p.render[i]), tops.parts, None),
            Graph::GpuParts => (
                stack(GPU_PARTS, 0, &|p, i| p.gpu.map_or(0.0, |parts| parts[i])),
                tops.parts,
                None,
            ),
        };
        let plot = Plot { marks, top, budget };
        // What one of the panel's pixels is worth here, by the side of the plot that is known.
        let px = if graph.grows() {
            size.x as f32 / (look.column_width - 2.0 * CARD_PADDING)
        } else {
            size.y as f32 / graph.height()
        };
        let data = graph::paint(&plot, &paper, size.x as usize, size.y as usize, px);
        let picture = Image::new(
            Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        if image.image == blank {
            image.image = images.add(picture);
        } else {
            let _ = images.insert(image.image.id(), picture);
        }
    }
}

/// The simulated connection's button is the selected one.
fn light_presets(simulation: Res<NetSim>, mut buttons: Query<(&Action, &mut PanelButton)>) {
    for (action, mut button) in &mut buttons {
        if let Action::Simulate(preset) = action {
            let selected = *preset == simulation.preset;
            if button.selected != selected {
                button.selected = selected;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EnsemblePlugin, NetDebugExtras, NetDebugPlugin, PeerRtt};
    use std::sync::Arc;

    /// An app without a window or a renderer, as a server's or a test's.
    fn app(plugin: NetDebugPlugin) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, plugin.ignore_env(), EnsemblePlugin))
            .init_resource::<ButtonInput<KeyCode>>();
        app.finish();
        app.cleanup();
        app.update();
        app
    }

    fn press_keys(app: &mut App, keys: &[KeyCode]) {
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        input.reset_all();
        for key in keys {
            input.press(*key);
        }
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
    }

    fn state(app: &App) -> Diagnostics {
        *app.world().resource::<Diagnostics>()
    }

    fn texts(app: &mut App) -> Vec<String> {
        let world = app.world_mut();
        world
            .query::<&Text>()
            .iter(world)
            .map(|t| t.0.clone())
            .collect()
    }

    fn panels(app: &mut App) -> usize {
        let world = app.world_mut();
        world
            .query_filtered::<(), With<Panel>>()
            .iter(world)
            .count()
    }

    fn button_named(app: &mut App, label: &str) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &PanelButton)>()
            .iter(world)
            .find(|(_, b)| b.label == label)
            .unwrap_or_else(|| panic!("no button {label}"))
            .0
    }

    #[test]
    fn the_key_opens_switches_and_closes_the_panel() {
        let mut app = app(NetDebugPlugin::default());
        assert_eq!(panels(&mut app), 0);
        press_keys(&mut app, &[KeyCode::F3]);
        assert!(state(&app).open);
        let shown = texts(&mut app);
        for words in [
            "Diagnostics",
            "F3 closes, Shift + F3 switches",
            "Frame time",
        ] {
            assert!(shown.iter().any(|t| t == words), "{words}: {shown:?}");
        }
        // The simulated connections are the advanced view's alone.
        assert!(!shown.iter().any(|t| t == NetPreset::Satellite.label()));
        press_keys(&mut app, &[KeyCode::ShiftLeft, KeyCode::F3]);
        assert_eq!(state(&app).view, DiagnosticsView::Advanced);
        let shown = texts(&mut app);
        assert!(shown.iter().any(|t| t == NetPreset::Satellite.label()));
        assert!(shown.iter().any(|t| t.contains("route: no one connected")));
        assert_eq!(panels(&mut app), 1);
        press_keys(&mut app, &[KeyCode::F3]);
        assert_eq!(panels(&mut app), 0);
        // It opens again on the view it was left on.
        press_keys(&mut app, &[KeyCode::F3]);
        assert_eq!(state(&app).view, DiagnosticsView::Advanced);
    }

    #[test]
    fn the_keys_can_be_changed_and_turned_off() {
        let mut other = app(NetDebugPlugin::default()
            .toggle_key(KeyCode::KeyP)
            .visible());
        assert_eq!(panels(&mut other), 1);
        assert!(texts(&mut other).contains(&"P closes, Shift + P switches".to_string()));
        press_keys(&mut other, &[KeyCode::F3]);
        assert!(state(&other).open);
        press_keys(&mut other, &[KeyCode::KeyP]);
        assert!(!state(&other).open);

        let mut none = app(NetDebugPlugin::default().no_toggle_key());
        press_keys(&mut none, &[KeyCode::F3]);
        assert!(!state(&none).open);

        #[derive(Resource)]
        struct Editing(bool);
        let mut app = app(NetDebugPlugin::default());
        app.insert_resource(Editing(true)).configure_sets(
            Update,
            DiagnosticsSystems::Keys.run_if(|editing: Res<Editing>| !editing.0),
        );
        press_keys(&mut app, &[KeyCode::F3]);
        assert!(!state(&app).open);
        app.world_mut().resource_mut::<Editing>().0 = false;
        press_keys(&mut app, &[KeyCode::F3]);
        assert!(state(&app).open);
    }

    #[test]
    fn the_whole_times_and_the_limit_are_beside_their_graphs() {
        let mut app = app(NetDebugPlugin::default().visible());
        let mut open = |main: [f32; 3], render, gpu: [f32; 6]| {
            let mut history = DiagnosticsHistory::default();
            let frame = 21.0;
            for i in 0..60 {
                history.push_frame(
                    f64::from(i * 21) / 1000.0,
                    FrameParts {
                        frame,
                        main,
                        render,
                        gpu: Some(gpu),
                    },
                );
            }
            let parts = history.figures().unwrap();
            history.sample = Some(Facts {
                frame: FrameFacts {
                    frame,
                    cpu: parts.cpu(),
                    gpu: parts.gpu_total(),
                    budget: Some(16.7),
                    ..default()
                },
                ..default()
            });
            app.insert_resource(history);
            std::thread::sleep(std::time::Duration::from_millis(260));
            app.update();
            let world = app.world_mut();
            let tags: Vec<LimitTag> = world
                .query::<(&LimitTag, &Node)>()
                .iter(world)
                .filter(|(_, node)| node.display == Display::Flex)
                .map(|(tag, _)| *tag)
                .collect();
            let whole: Vec<String> = [Figure::MainThread, Figure::RenderThread, Figure::Gpu]
                .iter()
                .map(|figure| {
                    let mut texts = world.query::<(&Figure, &Text)>();
                    let mut found = texts.iter(world).filter(|(f, _)| *f == figure);
                    found.next().unwrap().1.0.clone()
                })
                .collect();
            (tags, whole)
        };
        let gpu = [1.0, 2.0, 0.5, 0.25, 0.5, 0.25];
        let (tags, whole) = open([12.0, 4.0, 4.0], [1.0, 2.0], gpu);
        assert_eq!(tags, [LimitTag::MainThread]);
        assert_eq!(whole, ["20 ms", "3.0 ms", "4.5 ms"]);
        let (tags, _) = open([1.0, 1.0, 1.0], [4.0, 16.0], gpu);
        assert_eq!(tags, [LimitTag::RenderThread]);
        let (tags, whole) = open([1.0; 3], [1.0; 2], gpu.map(|t| t * 4.5));
        assert_eq!(tags, [LimitTag::Gpu]);
        assert_eq!(whole[2], "20 ms");
    }

    #[test]
    fn a_preset_button_simulates_and_stays_lit() {
        let mut app = app(NetDebugPlugin::default().visible());
        let advanced = button_named(&mut app, "Advanced");
        app.world_mut().trigger(Activate { entity: advanced });
        app.update();
        let satellite = button_named(&mut app, NetPreset::Satellite.label());
        app.world_mut().trigger(Activate { entity: satellite });
        app.update();
        assert_eq!(
            app.world().resource::<NetSim>().preset,
            NetPreset::Satellite
        );
        assert!(app.world().get::<PanelButton>(satellite).unwrap().selected);
        let colors = DiagnosticsColors::default();
        assert_eq!(
            app.world().get::<BackgroundColor>(satellite).unwrap().0,
            colors.button_selected
        );
        let off = button_named(&mut app, NetPreset::Off.label());
        assert!(!app.world().get::<PanelButton>(off).unwrap().selected);
    }

    #[test]
    fn a_game_adds_lines_alerts_and_names() {
        let mut app = app(NetDebugPlugin::default().visible());
        app.world_mut()
            .resource_mut::<NetDebugExtras>()
            .set("game", "players: 3");
        app.world_mut()
            .resource_mut::<DiagnosticsAlerts>()
            .set("game", [Alert::bad("The disk is full", "Free some space")]);
        app.world_mut().spawn((
            PeerRtt(std::time::Duration::from_millis(50)),
            PeerLabel("Nova".into()),
        ));
        // The figures are read four times a second.
        std::thread::sleep(std::time::Duration::from_millis(260));
        app.update();
        app.update();
        let shown = texts(&mut app);
        assert!(shown.iter().any(|t| t == "The disk is full"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "to Nova"), "{shown:?}");
        app.world_mut().resource_mut::<Diagnostics>().view = DiagnosticsView::Advanced;
        app.update();
        assert!(texts(&mut app).iter().any(|t| t.contains("players: 3")));
    }

    /// The game's marks on the shapes and buttons it draws itself.
    #[derive(Component, Clone, Copy, Debug, PartialEq)]
    enum Drawn {
        Shape(PanelShape),
        Button,
    }

    #[test]
    fn a_game_draws_the_panel_its_own_way() {
        let font = TextFont {
            weight: bevy::text::FontWeight(800),
            ..default()
        };
        let mut app = app(NetDebugPlugin::default().visible().style(DiagnosticsStyle {
            title: "Numbers".into(),
            scale: DiagnosticsScale::window_height(720.0),
            corner: PanelCorner::BottomRight,
            fonts: DiagnosticsFonts {
                title: DiagnosticsFont {
                    font,
                    uppercase: true,
                    ..default()
                },
                ..default()
            },
            shape: Some(Arc::new(|shape, entity| {
                entity.insert(Drawn::Shape(shape));
            })),
            button: Some(Arc::new(|button, entity| {
                entity.insert((Node::default(), Drawn::Button));
                entity.with_child(Text::new(format!("<{}>", button.label)));
            })),
            ..default()
        }));
        let shown = texts(&mut app);
        assert!(shown.iter().any(|t| t == "NUMBERS"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "<Graphs>"), "{shown:?}");
        let world = app.world_mut();
        let drawn: Vec<Drawn> = world.query::<&Drawn>().iter(world).copied().collect();
        let count = |what| drawn.iter().filter(|d| **d == what).count();
        assert_eq!(count(Drawn::Shape(PanelShape::Panel)), 1);
        assert_eq!(count(Drawn::Shape(PanelShape::Card)), 5);
        assert_eq!(count(Drawn::Shape(PanelShape::LimitBadge)), 3);
        assert_eq!(count(Drawn::Button), 2);
        let (node, background) = world
            .query_filtered::<(&Node, Option<&BackgroundColor>), With<Panel>>()
            .single(world)
            .unwrap();
        assert_eq!((node.bottom, node.top), (Val::Vh(10.0 / 7.2), Val::Auto));
        assert_eq!(node.border, UiRect::ZERO);
        // `Node` brings a background along, a clear one.
        assert_eq!(background.map_or(Color::NONE, |b| b.0), Color::NONE);
        // Another look, at any time.
        world.resource_mut::<DiagnosticsStyle>().title = "Again".into();
        app.update();
        assert!(texts(&mut app).iter().any(|t| t == "AGAIN"));
        assert_eq!(panels(&mut app), 1);
    }
}
