//! What is out of the ordinary, in words: the figures of the last seconds in ([`Facts`]), the lines
//! of the panel's last part out ([`alerts`]), the gravest first. Nothing here touches the app, so
//! every rule is tested by its numbers.
//!
//! The panel only knows of the frames and the connections. What a game or a netcode crate knows
//! goes in [`DiagnosticsAlerts`].

use std::collections::BTreeMap;

use bevy::prelude::*;

/// How bad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Worth knowing.
    Notice,
    /// Felt by the player.
    Bad,
}

/// One line: what happens, then what it means or how much.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub severity: Severity,
    pub title: String,
    pub detail: String,
}

impl Alert {
    pub fn new(severity: Severity, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity,
            title: title.into(),
            detail: detail.into(),
        }
    }

    /// Worth knowing.
    pub fn notice(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(Severity::Notice, title, detail)
    }

    /// Felt by the player.
    pub fn bad(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(Severity::Bad, title, detail)
    }
}

/// Alerts from the game or from other crates (lost snapshots, corrections, a full disk), shown
/// after the panel's own of the same severity.
///
/// Keyed as [`NetDebugExtras`](crate::NetDebugExtras), so contributors do not clobber each other:
/// each sets the whole list it has now, as often as it likes (the panel reads them four times a
/// second).
///
/// ```rust,ignore
/// fn warn_of_loss(mut alerts: ResMut<DiagnosticsAlerts>, stats: Res<SnapshotLoss>) {
///     let lost = (stats.share > 0.03).then(|| {
///         Alert::bad(format!("{:.0} % of updates lost", stats.share * 100.0), "Dropped on the way")
///     });
///     alerts.set("my_netcode", lost);
/// }
/// ```
#[derive(Resource, Default, Debug)]
pub struct DiagnosticsAlerts(BTreeMap<&'static str, Vec<Alert>>);

impl DiagnosticsAlerts {
    /// Set (or replace) the alerts of `source`.
    pub fn set(&mut self, source: &'static str, alerts: impl IntoIterator<Item = Alert>) {
        self.0.insert(source, alerts.into_iter().collect());
    }

    /// Remove those of `source`.
    pub fn remove(&mut self, source: &'static str) {
        self.0.remove(source);
    }

    /// All of them, in the order of their sources' names.
    pub fn iter(&self) -> impl Iterator<Item = &Alert> {
        self.0.values().flatten()
    }
}

/// What holds the frame rate back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Cpu,
    Gpu,
    /// Neither measured time explains it.
    Unknown,
}

/// The frames of the last seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameFacts {
    /// The mean frame, its processor's and its graphics card's time (ms); the latter where measured.
    pub frame: f32,
    pub cpu: f32,
    pub gpu: Option<f32>,
    /// The simulation's share of the processor's time (ms).
    pub simulation: f32,
    /// One refresh of the display (ms), where it is known.
    pub budget: Option<f32>,
    /// Frames much longer than the others, and the longest of them (ms).
    pub long_frames: u32,
    pub longest: f32,
    /// The picture is drawn by the processor: no graphics card in use.
    pub software: bool,
}

/// The connection to one peer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeerFacts {
    pub name: String,
    /// The network's round trip, and how long the other end's app held the message (ms).
    pub network: f32,
    pub held: f32,
    pub jitter: f32,
    /// Since anything was last heard (s).
    pub silence: f32,
    pub relayed: bool,
}

/// What the panel's own alerts are told from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub frame: FrameFacts,
    pub peers: Vec<PeerFacts>,
}

/// Under this share of the display's rate, the frame rate is worth a line.
const KEEPS_UP: f32 = 0.92;
/// A frame's worth of time a processor or card must take to be what holds the rate back: a frame
/// just over a refresh waits for the next one, so it may be far less than the frame itself.
const FILLS: f32 = 0.85;
const HIGH_PING: f32 = 100.0;
const VERY_HIGH_PING: f32 = 180.0;
const HIGH_JITTER: f32 = 15.0;
const LONG_HOLD: f32 = 30.0;
const SILENT: f32 = 0.7;

impl FrameFacts {
    /// What holds the frame rate under the display's (`None`: nothing does).
    pub fn limit(&self) -> Option<Limit> {
        let budget = self.budget?;
        if self.frame <= 0.0 || budget >= self.frame * KEEPS_UP {
            return None;
        }
        let gpu = self.gpu.unwrap_or(0.0);
        Some(if self.cpu.max(gpu) < budget * FILLS {
            Limit::Unknown
        } else if gpu > self.cpu {
            Limit::Gpu
        } else {
            Limit::Cpu
        })
    }
}

/// The lines, the gravest first (else the frames, the connections, then `more`);
/// `graphics_advice`: [`DiagnosticsStyle::graphics_advice`](super::DiagnosticsStyle::graphics_advice).
pub(super) fn alerts<'a>(
    facts: &Facts,
    graphics_advice: &str,
    more: impl IntoIterator<Item = &'a Alert>,
) -> Vec<Alert> {
    let mut out = Vec::new();
    let mut say = |bad: bool, title: String, detail: String| {
        let severity = if bad { Severity::Bad } else { Severity::Notice };
        out.push(Alert::new(severity, title, detail));
    };

    // --- Frames ---
    let f = &facts.frame;
    if f.software {
        say(
            true,
            "No graphics card in use".into(),
            "The processor draws the picture: check the graphics driver".into(),
        );
    }
    if let (Some(limit), Some(budget)) = (f.limit(), f.budget) {
        let (fps, hz) = (1000.0 / f.frame, 1000.0 / budget);
        let (by, detail) = match limit {
            Limit::Gpu => (
                "the graphics card",
                format!(
                    "It takes {:.1} ms a frame: {graphics_advice}",
                    f.gpu.unwrap_or(0.0)
                ),
            ),
            Limit::Cpu if f.simulation > f.cpu * 0.5 => (
                "the processor",
                format!(
                    "It takes {:.1} ms a frame, {:.1} of them simulating the game",
                    f.cpu, f.simulation
                ),
            ),
            Limit::Cpu => (
                "the processor",
                format!("It takes {:.1} ms a frame", f.cpu),
            ),
            Limit::Unknown if f.gpu.is_none() => (
                "something not measured here",
                format!(
                    "The processor needs only {:.1} ms: probably the graphics card",
                    f.cpu
                ),
            ),
            Limit::Unknown => (
                "something else",
                "Neither the processor nor the graphics card is busy: a frame cap, or another program"
                    .into(),
            ),
        };
        say(
            fps < 50.0,
            format!("{fps:.0} FPS on a {hz:.0} Hz display, held back by {by}"),
            detail,
        );
    }
    if f.long_frames > 0 {
        say(
            f.longest >= 100.0,
            if f.long_frames == 1 {
                format!("A long frame: {:.0} ms", f.longest)
            } else {
                format!("{} long frames, up to {:.0} ms", f.long_frames, f.longest)
            },
            "A stutter in the last 10 seconds".into(),
        );
    }

    // --- The connections ---
    for p in &facts.peers {
        if p.silence >= SILENT {
            say(
                true,
                format!("Nothing from {} for {:.1} s", p.name, p.silence),
                "The connection is stuck, or about to drop".into(),
            );
        }
        if p.relayed {
            say(
                false,
                format!("Relayed connection to {}", p.name),
                "No direct route was found: a server in between adds to the ping".into(),
            );
        }
        if p.network >= HIGH_PING {
            say(
                p.network >= VERY_HIGH_PING,
                format!("High ping to {}: {:.0} ms", p.name, p.network),
                "Spent on the network itself".into(),
            );
        }
        if p.jitter >= HIGH_JITTER {
            say(
                p.jitter >= 2.0 * HIGH_JITTER,
                format!("Unsteady ping to {}: ± {:.0} ms", p.name, p.jitter),
                "Often a weak wifi signal, or a busy connection".into(),
            );
        }
        if p.held >= LONG_HOLD {
            say(
                false,
                format!("Slow answers from {}: {:.0} ms", p.name, p.held),
                "That computer's frames are long: not the network".into(),
            );
        }
    }
    out.extend(more.into_iter().cloned());
    // Stable: the order above within each severity.
    out.sort_by_key(|alert| std::cmp::Reverse(alert.severity));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(facts: &Facts) -> Vec<String> {
        alerts(facts, "turn it down", [])
            .into_iter()
            .map(|a| a.title)
            .collect()
    }

    fn smooth() -> Facts {
        Facts {
            frame: FrameFacts {
                frame: 8.3,
                cpu: 4.0,
                gpu: Some(5.0),
                budget: Some(1000.0 / 120.0),
                ..Default::default()
            },
            peers: vec![PeerFacts {
                name: "Nova".into(),
                network: 32.0,
                held: 6.0,
                jitter: 3.0,
                silence: 0.02,
                relayed: false,
            }],
        }
    }

    #[test]
    fn a_good_session_says_nothing() {
        assert_eq!(alerts(&smooth(), "", []), vec![]);
        assert_eq!(alerts(&Facts::default(), "", []), vec![]);
    }

    #[test]
    fn the_slower_of_the_two_holds_the_frame_rate_back() {
        let mut facts = smooth();
        // 60 on a 120 Hz screen: the card needs 9 ms, a little over a refresh.
        facts.frame = FrameFacts {
            frame: 16.6,
            gpu: Some(9.0),
            ..facts.frame
        };
        assert_eq!(facts.frame.limit(), Some(Limit::Gpu));
        assert_eq!(
            titles(&facts),
            ["60 FPS on a 120 Hz display, held back by the graphics card"]
        );
        assert_eq!(
            alerts(&facts, "turn it down", [])[0].detail,
            "It takes 9.0 ms a frame: turn it down"
        );
        facts.frame.cpu = 12.0;
        assert_eq!(facts.frame.limit(), Some(Limit::Cpu));
        // Nothing busy: a cap, or a card that is not measured.
        facts.frame.cpu = 3.0;
        facts.frame.gpu = Some(2.0);
        assert_eq!(facts.frame.limit(), Some(Limit::Unknown));
        facts.frame.gpu = None;
        assert!(
            alerts(&facts, "", [])[0]
                .detail
                .contains("probably the graphics card")
        );
        // A display that does not say its rate: no verdict.
        facts.frame.budget = None;
        assert_eq!(facts.frame.limit(), None);
    }

    #[test]
    fn a_bad_connection_names_who_and_why() {
        let mut facts = smooth();
        facts.peers[0] = PeerFacts {
            name: "Nova".into(),
            network: 140.0,
            held: 45.0,
            jitter: 22.0,
            silence: 1.2,
            relayed: true,
        };
        assert_eq!(
            titles(&facts),
            [
                // The gravest first.
                "Nothing from Nova for 1.2 s",
                "Relayed connection to Nova",
                "High ping to Nova: 140 ms",
                "Unsteady ping to Nova: ± 22 ms",
                "Slow answers from Nova: 45 ms",
            ]
        );
    }

    #[test]
    fn others_alerts_come_after_the_panels_own_of_the_same_severity() {
        let mut facts = smooth();
        facts.peers[0].relayed = true;
        facts.peers[0].silence = 2.0;
        let mut more = DiagnosticsAlerts::default();
        more.set("b", [Alert::notice("b's", "")]);
        more.set("a", [Alert::notice("a's old", "")]);
        more.set("a", [Alert::notice("a's", ""), Alert::bad("a's worst", "")]);
        more.set("c", [Alert::bad("c's", "")]);
        more.remove("c");
        let titles: Vec<String> = alerts(&facts, "", more.iter())
            .into_iter()
            .map(|a| a.title)
            .collect();
        assert_eq!(
            titles,
            [
                "Nothing from Nova for 2.0 s",
                "a's worst",
                "Relayed connection to Nova",
                "a's",
                "b's",
            ]
        );
    }
}
