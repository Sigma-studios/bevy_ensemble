# The diagnostics panel

Press **F3** in a game that uses `bevy_ensemble` and a panel says what makes its frames slow or its
connection bad. It comes with the `netdebug` feature (on by default): `EnsemblePlugin` installs it,
closed. Build with `default-features = false` to leave it out.

It has two views. Two buttons choose; for a game that holds the mouse, Shift + the key does.

- **Graphs**, what it opens on:
  - the frame time of the last 10 seconds, with a dashed line at the display's rate;
  - the ping of the last minute, with its parts: the network, the time the other side held the
    message, the jitter. With several connections, the worst one's;
  - the main thread's, the render thread's and the graphics card's times, and what each is made of,
    with **LIMIT** beside whichever of the three holds the frame rate under the display's;
  - **alerts**: what is out of the ordinary, in words, the gravest first.
- **Advanced**: the transport's counters as text, the lines other crates add
  (`NetDebugExtras`), and the buttons that simulate a bad connection.

The graphics card is timed natively, where its driver has timestamp queries
(`TIMESTAMP_QUERY_INSIDE_ENCODERS`), and only while the graphs are open. Elsewhere, browsers
included, the panel says it is not measured.

### What the graphics card's parts are

| Part | What is in it |
| --- | --- |
| Shadows | The shadow maps, every light's and every camera's, with the culling before them |
| Solid objects | Opaque and cut-out objects, their depth or deferred prepass and what is worked out from it (ambient occlusion), the skybox |
| See-through | Blended objects (sprites too) and transmissive ones |
| Other cameras | The objects, solid or not, of the cameras that draw over another one's picture: a first-person arm's, a map's |
| Effects | The post-processing, every camera's |
| Interface | Bevy's UI, and the picture's copy to the window |

They add up to the whole. The cuts are timestamps *between* render passes, so what Bevy draws in one
pass is one part: opaque objects, cut-outs and the skybox are not told apart, nor is one object or
material from another. For that, take a frame in RenderDoc, or the graphics card maker's own
profiler. A card also overlaps the end of a pass with the start of the next: read a part as about
that long.

A sun's shadow maps are drawn amid each camera's passes, in no fixed order with its depth prepass.
A game drawn with Bevy's 3D renderer turns on the **`netdebug_3d`** feature, which fixes that order so
that they always count as shadows. It is apart because it names `bevy_pbr`, which a 2D game leaves
out; without it, some of them may count as solid objects in a game with a depth prepass or occlusion
culling.

Everything below is in `bevy_ensemble::diagnostics`, except `NetDebugPlugin` and `NetDebugExtras`.

## Setting it up

Add your own `NetDebugPlugin` *before* `EnsemblePlugin`, which then steps aside:

```rust,ignore
app.add_plugins((
    NetDebugPlugin::default()
        .toggle_key(KeyCode::F10) // or .no_toggle_key()
        .style(my_style()),
    EnsemblePlugin,
));
```

The key is something else's on some screen: give the set that reads it a condition.

```rust,ignore
app.configure_sets(Update, DiagnosticsSystems::Keys.run_if(not(in_state(Screen::Editor))));
```

To open the panel from a menu or a console, write the `Diagnostics` resource (`open`, `view`).

## Making it look like your game

`DiagnosticsStyle` is a resource. Pass it to `NetDebugPlugin::style`, or insert it at any time: an
open panel is rebuilt.

| Field | What it sets |
| --- | --- |
| `title`, `gpu_parts`, `graphics_advice` | The title, the names of the graphics card's six parts (in the order above), and what to do when the card is too slow (name your own settings) |
| `scale` | How the panel's pixels become the window's: `DiagnosticsScale::px(k)`, `DiagnosticsScale::window_height(lines)` (the same part of any window), or functions of your own |
| `corner`, `margin`, `column_width`, `padding`, `gap`, `z_index` | Where it sits and how wide it is |
| `fonts` | A `DiagnosticsFont` for the title, the headings, the figures, the buttons and the rest: any `TextFont`, a size factor, letter spacing, capitals |
| `colors` | Every colour, the graphs' included |
| `border`, `corner_radius` | The plain shapes' |
| `shape` | A hook that draws the shapes instead (the panel, its cards, the badges) |
| `button` | A hook that makes the buttons instead |

```rust,ignore
fn my_style() -> DiagnosticsStyle {
    DiagnosticsStyle {
        title: "PERFORMANCE".into(),
        graphics_advice: "lower Shadows or Resolution".into(),
        scale: DiagnosticsScale::window_height(720.0),
        corner: PanelCorner::TopRight,
        fonts: DiagnosticsFonts::all(TextFont { font: MY_FONT.into(), ..default() }),
        colors: DiagnosticsColors { limit: MY_ACCENT, ..default() },
        ..default()
    }
}
```

### Shapes and buttons of your own

`shape` gets each shape's entity, with its `Node` and no background, and inserts what your UI is drawn with:

```rust,ignore
shape: Some(Arc::new(|shape, entity| {
    match shape {
        PanelShape::Panel => entity.insert(MySlab::dark()),
        PanelShape::Card => entity.insert(BackgroundColor(MY_CARD)),
        PanelShape::LimitBadge => entity.insert(MySlab::accent()),
        PanelShape::AlertBadge(Severity::Bad) => entity.insert(MySlab::red()),
        PanelShape::AlertBadge(Severity::Notice) => entity.insert(MySlab::yellow()),
    };
})),
```

`button` gets an entity with a `PanelButton` (its label, and whether it is the current choice) and a
`bevy::ui_widgets::Button`; insert its `Node`, its look and its label. The panel listens for the
widget's `Activate`. When the choice moves the button is not made again, only
`PanelButton::selected` changes: repaint on `Changed<PanelButton>`.

```rust,ignore
button: Some(Arc::new(|button, entity| {
    entity.insert(my_button(&button.label, button.selected));
})),
```

## Telling it what it cannot know

- **Alerts**: `DiagnosticsAlerts::set("my_netcode", alerts)`, a list per source, replaced as a whole.
  They are sorted in with the panel's own by their `Severity`.
- **Lines of text** for the advanced view: `NetDebugExtras::set("key", line)`.
- **Names**: a `PeerLabel` on the entity that carries a peer's `PeerRtt` (a host's `LobbyClient`s;
  the lobby, on a client). Without it, "a player" and "the host".
- **The simulation's time**: the panel times `RunFixedMainLoop`. If your simulation runs elsewhere, or
  shares it with other work, write how long it has taken since the start in `SimulationTime`.

```rust,ignore
fn warn_of_loss(mut alerts: ResMut<DiagnosticsAlerts>, loss: Res<SnapshotLoss>) {
    alerts.set(
        "my_netcode",
        (loss.share > 0.03).then(|| {
            Alert::bad(
                format!("{:.0} % of the host's updates lost", loss.share * 100.0),
                "Packets dropped on the way here",
            )
        }),
    );
}
```

## A line in the log

`NetSummaryPlugin` (feature `netmetrics`, on by default) is for the session nobody was watching. Every
30 seconds, and at once when a peer goes, it logs:

```text
net: hosting, 30 s, 8.1 kB/s in, 41.7 kB/s out; 0x2: direct, rtt 45 ± 3 ms, loss 0.3 %; 0x3: gone (TimedOut), relayed, rtt 130 ± 42 ms, loss 21.0 %, silent 10.0 s
```

```rust,ignore
app.add_plugins(NetSummaryPlugin { every: Duration::from_secs(10) });
```

Everything is since the line before. The loss is of round trips: pings that got no answer. The bytes
are every connection's together. A game with counters of its own reads the `NetSummary` message and
logs them at the same moment.

## Pictures of the panel

To check a style without playing, fill `DiagnosticsHistory` yourself (`push_frame`, `push_ping`) and
set its `sample`: the panel then shows those facts and records nothing over them.
