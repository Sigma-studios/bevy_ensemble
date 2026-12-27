//! The diagnostics panel's plugin: live frame and network figures + clickable netsim presets.
//!
//! Gated by the `netdebug` feature, which is on by default — so this and the whole
//! [`crate::netsim`] simulator ship at runtime in release too. It is **opt-out**:
//! [`EnsemblePlugin`](crate::EnsemblePlugin) installs [`NetDebugPlugin::default`] for you.
//! The panel **starts closed** (press the toggle key — F3 by default — to open it) and the
//! simulator sits on [`NetPreset::Off`] until you pick a profile in the panel, so it does
//! nothing until asked. Built on plain Bevy UI so it renders in any game that already has a
//! camera, native or WASM, on either transport backend. What it shows is
//! [`crate::diagnostics`].
//!
//! To **customize** it (toggle key, look, starting preset, start open), add your own
//! `NetDebugPlugin` *before* `EnsemblePlugin` — the auto-install then steps aside:
//!
//! ```rust,ignore
//! # #[cfg(feature = "netdebug")]
//! app.add_plugins(
//!     NetDebugPlugin::default()
//!         .toggle_key(KeyCode::F3)          // press to show/hide (default F3)
//!         .style(DiagnosticsStyle {         // fonts, colours, shapes, place, size
//!             title: "PERFORMANCE".into(),
//!             ..default()
//!         })
//!         .default_preset(NetPreset::FourG) // start the shim on this preset
//!         .visible(),                       // start with the panel open (default: closed)
//! );
//! ```
//!
//! To **turn it off entirely**, build with `default-features = false`. The optional
//! `ENSEMBLE_NETSIM=4g` environment variable overrides [`default_preset`](NetDebugPlugin::default_preset)
//! at startup (handy for headless / CI runs that never touch the window).

use std::time::Duration;

use bevy::prelude::*;

use crate::{
    PeerRoute, PeerRtt, PeerSilence, PeerWireRtt,
    diagnostics::{self, AdvancedText, Diagnostics, DiagnosticsStyle},
    netmetrics::NetMetrics,
    netsim::{NetPreset, NetSim},
};

/// Installs the network simulator, its interactive overlay, and the metrics layer the
/// overlay displays.
///
/// Opt-out: [`EnsemblePlugin`](crate::EnsemblePlugin) adds [`NetDebugPlugin::default`]
/// automatically. Add your own configured instance *before* `EnsemblePlugin` to override
/// the defaults; the auto-install detects it and steps aside. It also adds
/// [`NetMetricsPlugin`](crate::NetMetricsPlugin) for you (skipping it if already present),
/// so you never add both.
#[derive(Clone)]
pub struct NetDebugPlugin {
    /// Key that shows/hides the panel. `None` disables the hotkey entirely.
    pub toggle_key: Option<KeyCode>,
    /// Whether the panel is open when the app starts.
    pub start_visible: bool,
    /// Preset the simulator starts on (overridden by `ENSEMBLE_NETSIM` if `env_override`).
    pub default_preset: NetPreset,
    /// Whether the `ENSEMBLE_NETSIM` environment variable may override `default_preset`.
    pub env_override: bool,
    /// The panel's look. `None`: the [`DiagnosticsStyle`] resource already there, or the default.
    pub style: Option<DiagnosticsStyle>,
}

impl Default for NetDebugPlugin {
    fn default() -> Self {
        Self {
            toggle_key: Some(KeyCode::F3),
            // Starts closed: `EnsemblePlugin` installs this automatically, so it must not
            // cover the game's UI until the developer asks for it with the toggle key.
            start_visible: false,
            default_preset: NetPreset::Off,
            env_override: true,
            style: None,
        }
    }
}

impl NetDebugPlugin {
    /// Set the show/hide hotkey.
    pub fn toggle_key(mut self, key: KeyCode) -> Self {
        self.toggle_key = Some(key);
        self
    }

    /// Disable the show/hide hotkey (panel visibility is then fixed).
    pub fn no_toggle_key(mut self) -> Self {
        self.toggle_key = None;
        self
    }

    /// Start with the panel hidden (toggle it on with the hotkey). This is the default.
    pub fn hidden(mut self) -> Self {
        self.start_visible = false;
        self
    }

    /// Start with the panel already open instead of closed.
    pub fn visible(mut self) -> Self {
        self.start_visible = true;
        self
    }

    /// Start the simulator on the given preset instead of [`NetPreset::Off`].
    pub fn default_preset(mut self, preset: NetPreset) -> Self {
        self.default_preset = preset;
        self
    }

    /// Give the panel the game's look.
    pub fn style(mut self, style: DiagnosticsStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Ignore the `ENSEMBLE_NETSIM` environment variable.
    pub fn ignore_env(mut self) -> Self {
        self.env_override = false;
        self
    }
}

impl Plugin for NetDebugPlugin {
    fn build(&self, app: &mut App) {
        // The overlay reads `NetMetrics`, so ensure the metrics layer is present. Guard
        // against a double-add in case the game also added `NetMetricsPlugin` itself.
        if !app.is_plugin_added::<crate::netmetrics::NetMetricsPlugin>() {
            app.add_plugins(crate::netmetrics::NetMetricsPlugin);
        }

        // The simulator itself is a separate, UI-free plugin; a game may already have
        // added it to impair without the overlay.
        if !app.is_plugin_added::<crate::netsim::NetSimPlugin>() {
            app.add_plugins(crate::netsim::NetSimPlugin);
        }

        app.insert_resource(NetDebugConfig {
            toggle_key: self.toggle_key,
            start_visible: self.start_visible,
            default_preset: self.default_preset,
            env_override: self.env_override,
        })
        .init_resource::<NetDebugExtras>()
        .add_systems(Startup, apply_initial_preset);
        if let Some(style) = &self.style {
            app.insert_resource(style.clone());
        }
        diagnostics::plugin(app);
        if self.start_visible {
            app.world_mut().resource_mut::<Diagnostics>().open = true;
        }
    }

    fn finish(&self, app: &mut App) {
        diagnostics::finish(app);
    }
}

/// Extra lines contributed by the game (or other crates), appended below the built-in metrics in
/// the panel's advanced view.
///
/// Keyed so multiple contributors don't clobber each other and the ordering stays
/// stable. Set your line each frame (or whenever it changes) and remove the key to
/// drop it — e.g. from a game system:
///
/// ```rust,ignore
/// fn report(mut extras: ResMut<NetDebugExtras>, buffer: Res<ClientTickBuffer>) {
///     extras.set("prediction", format!("prediction: {} ticks", buffer.target_ticks));
/// }
/// ```
#[derive(Resource, Default)]
pub struct NetDebugExtras(bevy::platform::collections::HashMap<&'static str, String>);

impl NetDebugExtras {
    /// Set (or replace) the overlay line shown under `key`.
    pub fn set(&mut self, key: &'static str, line: impl Into<String>) {
        self.0.insert(key, line.into());
    }

    /// Remove a previously-set line.
    pub fn remove(&mut self, key: &'static str) {
        self.0.remove(key);
    }
}

/// Resolved configuration for the overlay, inserted by [`NetDebugPlugin`].
#[derive(Resource, Clone)]
pub struct NetDebugConfig {
    /// Key that shows/hides the panel, if any.
    pub toggle_key: Option<KeyCode>,
    /// Whether the panel starts visible.
    pub start_visible: bool,
    /// Preset the simulator starts on.
    pub default_preset: NetPreset,
    /// Whether `ENSEMBLE_NETSIM` may override `default_preset`.
    pub env_override: bool,
}

/// Parse a preset name (case-insensitive) from a string such as an env var.
fn parse_preset(value: &str) -> Option<NetPreset> {
    match value.trim().to_ascii_lowercase().as_str() {
        "off" => Some(NetPreset::Off),
        "cable" => Some(NetPreset::Cable),
        "4g" | "fourg" => Some(NetPreset::FourG),
        "badwifi" | "bad_wifi" | "wifi" => Some(NetPreset::BadWifi),
        "satellite" | "sat" => Some(NetPreset::Satellite),
        _ => None,
    }
}

/// Apply the starting preset from config, letting `ENSEMBLE_NETSIM` override it.
fn apply_initial_preset(config: Res<NetDebugConfig>, mut sim: ResMut<NetSim>) {
    let mut preset = config.default_preset;
    if config.env_override {
        if let Ok(value) = std::env::var("ENSEMBLE_NETSIM") {
            match parse_preset(&value) {
                Some(p) => preset = p,
                None => warn!("ENSEMBLE_NETSIM=`{value}` is not a known preset; ignoring"),
            }
        }
    }
    sim.set_preset(preset);
    if preset != NetPreset::Off {
        info!("netsim: starting with preset `{}`", preset.label());
    }
}

/// Format a bytes/sec value compactly.
fn fmt_rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec >= 1_000_000.0 {
        format!("{:.1} MB/s", bytes_per_sec / 1_000_000.0)
    } else if bytes_per_sec >= 1_000.0 {
        format!("{:.1} kB/s", bytes_per_sec / 1_000.0)
    } else {
        format!("{bytes_per_sec:.0} B/s")
    }
}

/// Rewrite the advanced view's text each frame from the current counters, RTT and netsim state.
pub(crate) fn write_metrics_text(
    metrics: Res<NetMetrics>,
    sim: Res<NetSim>,
    time: Res<Time>,
    peers: Query<(
        &PeerRtt,
        &PeerSilence,
        Option<&PeerWireRtt>,
        Option<&PeerRoute>,
    )>,
    extras: Res<NetDebugExtras>,
    mut text: Single<&mut Text, With<AdvancedText>>,
    // Lightly smoothed frame time so the fps readout doesn't flicker.
    mut smoothed_dt: Local<f64>,
) {
    let dt = time.delta_secs_f64();
    *smoothed_dt = if *smoothed_dt <= 0.0 {
        dt
    } else {
        0.9 * *smoothed_dt + 0.1 * dt
    };
    let (fps, frame_ms) = if *smoothed_dt > 0.0 {
        (1.0 / *smoothed_dt, *smoothed_dt * 1000.0)
    } else {
        (0.0, 0.0)
    };

    let peer_count = peers.iter().count();
    let (avg_rtt_ms, avg_wire_ms, worst_silence) = if peer_count > 0 {
        let mut rtt_sum = Duration::ZERO;
        let mut wire_sum = Duration::ZERO;
        let mut worst = Duration::ZERO;
        for (rtt, silence, wire, _) in peers.iter() {
            rtt_sum += rtt.0;
            wire_sum += wire.map_or(Duration::ZERO, |w| w.0);
            worst = worst.max(silence.0);
        }
        let n = peer_count as u32;
        let ms = |sum: Duration| (sum / n).as_secs_f64() * 1000.0;
        (ms(rtt_sum), ms(wire_sum), worst.as_secs_f64())
    } else {
        (0.0, 0.0, 0.0)
    };

    // Whether the traffic is going through a relay, which the round trip alone cannot tell you:
    // a relayed session looks exactly like a direct one with a worse ping. Counted rather than
    // listed because a lobby can be mixed — one player relayed, the rest direct.
    let relayed = peers
        .iter()
        .filter(|(.., route)| route.is_some_and(|route| *route == PeerRoute::Relayed))
        .count();
    let known = peers.iter().filter(|(.., route)| route.is_some()).count();
    let route_line = match (peer_count, known, relayed) {
        (0, _, _) => "route: no one connected".to_string(),
        // Nothing has been nominated yet, or the transport does not report it.
        (_, 0, _) => "route: pending".to_string(),
        (_, _, 0) => format!("route: direct ({known}/{peer_count})"),
        (_, _, n) if n == known && known == peer_count => {
            format!("route: RELAYED ({n}/{peer_count})")
        }
        (_, _, n) => format!("route: {n} relayed, {} direct", known - n),
    };

    let cfg = sim.config();
    let mut out = String::new();
    out.push_str(&format!("netsim: {}", sim.preset.label()));
    if sim.is_active() {
        out.push_str(&format!(
            "  (+{:.0?} ±{:.0?}, loss {:.1}%, dup {:.1}%)",
            cfg.delay,
            cfg.jitter,
            cfg.loss * 100.0,
            cfg.duplicate * 100.0,
        ));
    }
    out.push('\n');
    out.push_str(&format!("fps: {fps:.0}  ({frame_ms:.1}ms/frame)\n"));
    out.push_str(&format!(
        "peers: {peer_count}   rtt: {avg_rtt_ms:.0}ms (wire {avg_wire_ms:.0}ms)   silence: {worst_silence:.1}s\n"
    ));
    out.push_str(&route_line);
    out.push('\n');
    out.push_str(&format!(
        "rx: {}  {:.0} pkt/s\n",
        fmt_rate(metrics.rx_bytes_per_sec),
        metrics.rx_packets_per_sec,
    ));
    out.push_str(&format!(
        "tx: {}  {:.0} pkt/s\n",
        fmt_rate(metrics.tx_bytes_per_sec),
        metrics.tx_packets_per_sec,
    ));
    out.push_str(&format!(
        "sim dropped: {}   duplicated: {}",
        metrics.sim_dropped, metrics.sim_duplicated,
    ));

    // Game-contributed lines, appended in stable key order.
    let mut keys: Vec<&'static str> = extras.0.keys().copied().collect();
    keys.sort_unstable();
    for key in keys {
        out.push('\n');
        out.push_str(&extras.0[key]);
    }

    text.set_if_neq(Text(out));
}
