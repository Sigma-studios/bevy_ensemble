//! The last seconds, kept whether or not the panel is open (a stutter shows on it when it is opened
//! just after): every frame of the last ten seconds, and the ping four times a second for a minute.
//! What the graphs draw and what the alerts are told comes from here.

use std::collections::VecDeque;
use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::window::{Monitor, OnMonitor, PrimaryWindow};

use super::alerts::{Facts, FrameFacts, PeerFacts};
use super::probe::{FrameParts, GPU_PARTS, LastFrame};
use crate::{LobbyClient, PeerRoute, PeerRtt, PeerRttJitter, PeerSilence, PeerWireRtt};

/// How far back the frames' graphs go (s), and the ping's.
pub const FRAME_SPAN: f64 = 10.0;
pub const PING_SPAN: f64 = 60.0;
/// The figures beside the graphs are the mean of this long (s).
const FIGURES: f64 = 1.0;
/// The columns of a graph (it is drawn through them): the frames' are 50 ms, the ping's 250 ms.
pub(super) const COLUMNS: usize = 200;
const PING_EVERY: f64 = 0.25;
const PING_COLUMNS: usize = (PING_SPAN / PING_EVERY) as usize;
/// Frames kept at most (2 000 a second).
const FRAMES: usize = 20_000;
/// A frame this many times the usual one, and at least this long (ms), is a stutter.
const LONG_RATIO: f32 = 2.5;
const LONG: f32 = 30.0;

/// The ping's parts (ms): the way there and back, how long the other end held the message, and how
/// much the round trip varies.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PingParts {
    pub network: f32,
    pub held: f32,
    pub jitter: f32,
}

impl PingParts {
    pub fn total(&self) -> f32 {
        self.network + self.held
    }
}

/// What to call the other end of a connection, on the entities that carry [`PeerRtt`] (a host's
/// [`LobbyClient`]s; the lobby, on a client). Without it, "a player" and "the host".
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct PeerLabel(pub String);

/// The last seconds of frames and pings.
///
/// The panel fills it. A tool that takes pictures of the panel can fill it with its own
/// ([`push_frame`](Self::push_frame), [`push_ping`](Self::push_ping)) and set
/// [`sample`](Self::sample).
#[derive(Resource, Default)]
pub struct DiagnosticsHistory {
    /// Every frame, by when it ended.
    frames: VecDeque<(f64, FrameParts)>,
    /// The worst connection's (`None`: nobody connected).
    pings: VecDeque<Option<PingParts>>,
    seen: u64,
    ping_at: f64,
    /// Pictures of the panel: these facts instead of the real ones, and nothing recorded over the
    /// sample frames and pings.
    pub sample: Option<Facts>,
}

impl DiagnosticsHistory {
    /// A frame that ended `at` (s, never going back).
    pub fn push_frame(&mut self, at: f64, parts: FrameParts) {
        self.frames.push_back((at, parts));
        while self.frames.len() > FRAMES
            || self
                .frames
                .front()
                .is_some_and(|(then, _)| at - then > FRAME_SPAN + 1.0)
        {
            self.frames.pop_front();
        }
    }

    /// A quarter of a second's ping (`None`: nobody connected).
    pub fn push_ping(&mut self, ping: Option<PingParts>) {
        self.pings.push_back(ping);
        while self.pings.len() > PING_COLUMNS {
            self.pings.pop_front();
        }
    }

    /// The last [`FRAME_SPAN`] seconds in [`COLUMNS`] columns, the newest last: in each the longest
    /// frame under way in it, so a stutter is never averaged away.
    pub(super) fn frame_columns(&self) -> Vec<FrameParts> {
        let mut columns = vec![FrameParts::default(); COLUMNS];
        let Some((newest, _)) = self.frames.back() else {
            return columns;
        };
        let width = FRAME_SPAN / COLUMNS as f64;
        // On whole columns: the graph moves a column at a time instead of shimmering.
        let first = (newest / width).floor() as i64 + 1 - COLUMNS as i64;
        for (end, parts) in &self.frames {
            let from = ((end - f64::from(parts.frame) / 1000.0) / width).floor() as i64 - first;
            let to = (end / width).floor() as i64 - first;
            for i in from.max(0)..=to.min(COLUMNS as i64 - 1) {
                let column = &mut columns[i as usize];
                if parts.frame > column.frame {
                    *column = *parts;
                }
            }
        }
        columns
    }

    /// The last [`PING_SPAN`] seconds, the newest last.
    pub(super) fn ping_columns(&self) -> Vec<PingParts> {
        let missing = PING_COLUMNS - self.pings.len();
        std::iter::repeat_n(PingParts::default(), missing)
            .chain(self.pings.iter().map(|ping| ping.unwrap_or_default()))
            .collect()
    }

    /// The last known ping (`None`: nobody connected).
    pub(super) fn ping(&self) -> Option<PingParts> {
        self.pings.back().copied().flatten()
    }

    /// The mean frame of the last `span` seconds.
    fn mean_over(&self, span: f64) -> Option<FrameParts> {
        let (newest, _) = self.frames.back()?;
        let mut sum = FrameParts::default();
        let mut gpu = ([0.0f32; GPU_PARTS], 0u32);
        let mut n = 0u32;
        for (_, p) in self
            .frames
            .iter()
            .rev()
            .take_while(|(at, _)| newest - at < span)
        {
            n += 1;
            sum.frame += p.frame;
            for (to, from) in sum.main.iter_mut().zip(p.main) {
                *to += from;
            }
            for (to, from) in sum.render.iter_mut().zip(p.render) {
                *to += from;
            }
            if let Some(parts) = p.gpu {
                gpu.1 += 1;
                for (to, from) in gpu.0.iter_mut().zip(parts) {
                    *to += from;
                }
            }
        }
        let k = 1.0 / n.max(1) as f32;
        Some(FrameParts {
            frame: sum.frame * k,
            main: sum.main.map(|t| t * k),
            render: sum.render.map(|t| t * k),
            gpu: (gpu.1 > 0).then(|| gpu.0.map(|t| t / gpu.1 as f32)),
        })
    }

    /// The figures beside the graphs.
    pub(super) fn figures(&self) -> Option<FrameParts> {
        self.mean_over(FIGURES)
    }

    /// The stutters of the last [`FRAME_SPAN`] seconds: how many, and the longest (ms).
    fn long_frames(&self) -> (u32, f32) {
        let mut all: Vec<f32> = self.frames.iter().map(|(_, p)| p.frame).collect();
        if all.is_empty() {
            return (0, 0.0);
        }
        let middle = all.len() / 2;
        let usual = *all.select_nth_unstable_by(middle, f32::total_cmp).1;
        let least = LONG.max(usual * LONG_RATIO);
        all.iter()
            .filter(|&&frame| frame >= least)
            .fold((0, 0.0), |(n, longest), &frame| (n + 1, frame.max(longest)))
    }

    fn frame_facts(&self, budget: Option<f32>, software: bool) -> FrameFacts {
        // Three seconds: a verdict that stays put.
        let Some(mean) = self.mean_over(3.0) else {
            return FrameFacts::default();
        };
        let (long_frames, longest) = self.long_frames();
        FrameFacts {
            frame: mean.frame,
            cpu: mean.cpu(),
            gpu: mean.gpu_total(),
            simulation: mean.main[0],
            budget,
            long_frames,
            longest,
            software,
        }
    }
}

/// Everything the facts come from.
#[derive(SystemParam)]
pub(super) struct Sources<'w, 's> {
    adapter: Option<Res<'w, RenderAdapterInfo>>,
    window: Option<Single<'w, 's, Option<&'static OnMonitor>, With<PrimaryWindow>>>,
    monitors: Query<'w, 's, &'static Monitor>,
    peers: Query<
        'w,
        's,
        (
            &'static PeerRtt,
            Option<&'static PeerWireRtt>,
            Option<&'static PeerRttJitter>,
            Option<&'static PeerSilence>,
            Option<&'static PeerRoute>,
            Option<&'static PeerLabel>,
            Has<LobbyClient>,
        ),
    >,
}

impl Sources<'_, '_> {
    /// One refresh of the display the window is on (ms), where the system says.
    fn budget(&self) -> Option<f32> {
        let monitor = self.window.as_ref().and_then(|on| on.as_ref())?;
        let mhz = self.monitors.get(monitor.0).ok()?.refresh_rate_millihertz?;
        (mhz > 0).then_some(1.0e6 / mhz as f32)
    }

    fn peers(&self) -> Vec<PeerFacts> {
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        self.peers
            .iter()
            .map(|(rtt, wire, jitter, silence, route, label, client)| {
                let total = ms(rtt.0);
                let network = wire.map_or(total, |wire| ms(wire.0)).min(total);
                PeerFacts {
                    name: match label {
                        Some(label) => label.0.clone(),
                        None if client => "a player".into(),
                        None => "the host".into(),
                    },
                    network,
                    held: total - network,
                    jitter: jitter.map_or(0.0, |j| ms(j.0)),
                    silence: silence.map_or(0.0, |s| s.0.as_secs_f32()),
                    relayed: route == Some(&PeerRoute::Relayed),
                }
            })
            .collect()
    }

    /// The facts of now, for the alerts.
    pub fn facts(&self, history: &DiagnosticsHistory) -> Facts {
        if let Some(sample) = &history.sample {
            return sample.clone();
        }
        let software = self
            .adapter
            .as_ref()
            .is_some_and(|info| format!("{:?}", info.device_type) == "Cpu");
        Facts {
            frame: history.frame_facts(self.budget(), software),
            peers: self.peers(),
        }
    }
}

/// The connection with the longest round trip.
pub(super) fn worst(peers: &[PeerFacts]) -> Option<&PeerFacts> {
    peers
        .iter()
        .max_by(|a, b| (a.network + a.held).total_cmp(&(b.network + b.held)))
}

/// Every frame: keep what just happened.
pub(super) fn record(
    time: Option<Res<Time<Real>>>,
    frame: Res<LastFrame>,
    sources: Sources,
    mut history: ResMut<DiagnosticsHistory>,
) {
    let Some(time) = time else { return };
    let history = &mut *history;
    if history.sample.is_some() {
        return;
    }
    let now = time.elapsed_secs_f64();
    if frame.count != history.seen {
        history.seen = frame.count;
        history.push_frame(now, frame.parts);
    }
    if now - history.ping_at >= PING_EVERY {
        history.ping_at = now;
        let peers = sources.peers();
        history.push_ping(worst(&peers).map(|p| PingParts {
            network: p.network,
            held: p.held,
            jitter: p.jitter,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ms: f32) -> FrameParts {
        FrameParts {
            frame: ms,
            main: [0.5, 1.0, 0.5],
            gpu: Some([0.0, 2.0, 0.0, 0.0, 1.0, 0.5]),
            ..default()
        }
    }

    /// `seconds` at 100 frames a second, with one frame of `long` ms in the middle.
    fn with_a_stutter(seconds: usize, long: f32) -> DiagnosticsHistory {
        let mut history = DiagnosticsHistory::default();
        let mut at = 0.0;
        for i in 0..seconds * 100 {
            let ms = if i == seconds * 50 { long } else { 10.0 };
            at += f64::from(ms) / 1000.0;
            history.push_frame(at, frame(ms));
        }
        history
    }

    #[test]
    fn a_stutter_stays_on_the_graph() {
        let history = with_a_stutter(6, 120.0);
        let columns = history.frame_columns();
        assert_eq!(columns.len(), COLUMNS);
        // 120 ms cover two or three columns of 50, at their full height.
        let long = columns.iter().filter(|c| c.frame == 120.0).count();
        assert!((2..=4).contains(&long), "{long}");
        // Nothing before the first frame, no hole after it.
        let first = columns.iter().position(|c| c.frame > 0.0).unwrap();
        assert!(first > 0 && columns[first..].iter().all(|c| c.frame > 0.0));
        assert_eq!(history.long_frames(), (1, 120.0));
        let mean = history.figures().unwrap();
        assert!((mean.frame - 10.0).abs() < 1e-3);
        assert_eq!(mean.gpu_total(), Some(3.5));
    }

    #[test]
    fn a_steady_slow_game_has_no_stutter() {
        let mut history = DiagnosticsHistory::default();
        for i in 0..100 {
            history.push_frame(f64::from(i) * 0.04, frame(40.0));
        }
        assert_eq!(history.long_frames(), (0, 0.0));
    }

    #[test]
    fn old_frames_are_forgotten() {
        let mut history = DiagnosticsHistory::default();
        for i in 0..3000 {
            history.push_frame(f64::from(i) * 0.01, frame(10.0));
        }
        assert!(history.frames.len() <= 1101, "{}", history.frames.len());
    }
}
