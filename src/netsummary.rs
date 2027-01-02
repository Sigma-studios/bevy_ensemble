//! What a log from a bad session needs to say: [`NetSummaryPlugin`].

use std::{fmt::Write, time::Duration};

use bevy::{ecs::query::QueryData, prelude::*};

use crate::{
    LobbyClient, LobbyClientPlayerUuid, LobbyLeft, NetMetrics, NetMetricsPlugin, PeerRoute,
    PeerRtt, PeerRttJitter, PeerSilence, PlayerUUID, SeatRemoval, ping::PongCount,
};

/// Writes one line on the network to the log now and then, and at once when a peer goes:
///
/// ```text
/// net: hosting, 30 s, 8.1 kB/s in, 41.7 kB/s out; 0x2: direct, rtt 45 ± 3 ms, loss 0.3 %; 0x3: gone (TimedOut), relayed, rtt 130 ± 42 ms, loss 21.0 %, silent 10.0 s
/// ```
///
/// Everything in it is since the line before. The loss is of round trips, either way: pings of
/// which the answer never came, or came after a later one's. A peer whose game is frozen answers
/// none, and its connection still counts as heard from. `route unknown` is a transport that does
/// not say; only the WebRTC one does.
///
/// Brings in [`NetMetricsPlugin`]. It sends nothing, so peers need not agree on having it.
pub struct NetSummaryPlugin {
    /// Time from one line to the next. 30 seconds by default.
    pub every: Duration,
}

impl Default for NetSummaryPlugin {
    fn default() -> Self {
        Self {
            every: Duration::from_secs(30),
        }
    }
}

impl Plugin for NetSummaryPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<NetSummary>()
            .insert_resource(Summary {
                every: self.every,
                ..default()
            })
            .add_observer(note_the_gone)
            .add_systems(Last, summarise);
    }

    // Once every other plugin has had its chance to bring the counters.
    fn finish(&self, app: &mut App) {
        if !app.is_plugin_added::<NetMetricsPlugin>() {
            app.add_plugins(NetMetricsPlugin);
        }
    }
}

/// The line [`NetSummaryPlugin`] has just put in the log, for a game that has a line of its own to
/// add, or a place of its own to keep it.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct NetSummary(pub String);

#[derive(Resource, Default)]
struct Summary {
    every: Duration,
    elapsed: Duration,
    /// [`NetMetrics`]' received and sent, at the last line.
    bytes: (u64, u64),
    /// The peers that went since, in words.
    gone: Vec<Gone>,
}

struct Gone {
    /// `None` is the host, on a client.
    seat: Option<PlayerUUID>,
    removal: Option<SeatRemoval>,
    figures: String,
}

#[derive(QueryData)]
struct Link {
    seat: Option<&'static LobbyClientPlayerUuid>,
    removal: Option<&'static SeatRemoval>,
    route: Option<&'static PeerRoute>,
    rtt: Option<&'static PeerRtt>,
    jitter: Option<&'static PeerRttJitter>,
    silence: Option<&'static PeerSilence>,
}

impl LinkItem<'_, '_> {
    fn figures(&self, pongs: &PongCount) -> String {
        let mut text = self.route.map_or("route unknown", |r| r.label()).to_owned();
        if let Some(rtt) = self.rtt {
            let jitter = self.jitter.map_or(0, |jitter| jitter.0.as_millis());
            let _ = write!(text, ", rtt {} ± {jitter} ms", rtt.0.as_millis());
        }
        match pongs.loss() {
            Some(loss) => {
                let _ = write!(text, ", loss {:.1} %", loss * 100.0);
            }
            None => text.push_str(", no ping answered"),
        }
        let silence = self.silence.map_or(0.0, |silence| silence.0.as_secs_f32());
        if silence >= 1.0 {
            let _ = write!(text, ", silent {silence:.1} s");
        }
        text
    }
}

/// What was measured of a link goes with it: with the seat or the lobby, or off a lobby that waits
/// for a host.
fn note_the_gone(
    link: On<Remove<PongCount>>,
    links: Query<(&PongCount, Link)>,
    mut summary: ResMut<Summary>,
) {
    if let Ok((pongs, link)) = links.get(link.entity) {
        summary.gone.push(Gone {
            seat: link.seat.map(|seat| seat.0),
            removal: link.removal.copied(),
            figures: link.figures(pongs),
        });
    }
}

fn summarise(
    time: Res<Time<Real>>,
    metrics: Res<NetMetrics>,
    mut links: Query<(&mut PongCount, Link)>,
    hosting: Query<(), With<LobbyClient>>,
    mut left: MessageReader<LobbyLeft>,
    mut summary: ResMut<Summary>,
    mut lines: MessageWriter<NetSummary>,
) {
    let why = left.read().last().map(|left| &left.reason);
    let bytes = (metrics.rx_bytes, metrics.tx_bytes);
    if links.is_empty() && summary.gone.is_empty() {
        summary.elapsed = Duration::ZERO;
        summary.bytes = bytes;
        return;
    }
    summary.elapsed += time.delta();
    if summary.elapsed < summary.every && summary.gone.is_empty() {
        return;
    }

    let seconds = summary.elapsed.as_secs_f64();
    let rate = |now: u64, before: u64| (now - before) as f64 / 1000.0 / seconds.max(0.001);
    let hosting = !hosting.is_empty() || summary.gone.iter().any(|gone| gone.seat.is_some());
    let mut line = format!(
        "net: {}, {seconds:.0} s, {:.1} kB/s in, {:.1} kB/s out",
        if hosting { "hosting" } else { "joined" },
        rate(bytes.0, summary.bytes.0),
        rate(bytes.1, summary.bytes.1),
    );
    let name = |seat: Option<PlayerUUID>| match seat {
        Some(uuid) => format!("{uuid:#x}"),
        None => "the host".to_owned(),
    };
    for (mut pongs, link) in &mut links {
        let name = name(link.seat.map(|seat| seat.0));
        let _ = write!(line, "; {name}: {}", link.figures(&pongs));
        pongs.restart();
    }
    for gone in summary.gone.drain(..) {
        let why = match (gone.seat, gone.removal, why) {
            (_, Some(removal), _) => format!(" ({removal:?})"),
            (None, None, Some(reason)) => format!(" ({reason:?})"),
            _ => String::new(),
        };
        let _ = write!(line, "; {}: gone{why}, {}", name(gone.seat), gone.figures);
    }
    info!("{line}");
    lines.write(NetSummary(line));

    summary.elapsed = Duration::ZERO;
    summary.bytes = bytes;
}
