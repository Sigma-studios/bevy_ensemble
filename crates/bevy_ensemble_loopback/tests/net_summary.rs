//! The line on the network in the log: when it comes, and what it says.

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy_ensemble::{
    EnsemblePlugin, LocalMultiplayerPlayerId, NetSummary, NetSummaryPlugin, Reconnectable,
};
use bevy_ensemble_loopback::{
    HostDeparture, Link, LoopbackNetwork, LoopbackTransportPlugin, PeerId,
};

const FRAME: Duration = Duration::from_micros(15_625);
const SECOND: usize = 64;

#[derive(Resource, Default)]
struct Lines(Vec<String>);

fn peer(uuid: u128) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME))
        .add_plugins((
            // Before the library's own plugin, which brings the same counters.
            NetSummaryPlugin {
                every: Duration::from_secs(10),
            },
            EnsemblePlugin,
            LoopbackTransportPlugin,
        ))
        .insert_resource(LocalMultiplayerPlayerId(uuid))
        .init_resource::<Lines>()
        .add_systems(
            First,
            |mut said: MessageReader<NetSummary>, mut lines: ResMut<Lines>| {
                lines.0.extend(said.read().map(|line| line.0.clone()));
            },
        );
    app
}

fn lines(net: &mut LoopbackNetwork, peer: PeerId) -> Vec<String> {
    std::mem::take(&mut net.app_mut(peer).world_mut().resource_mut::<Lines>().0)
}

/// The number after `label`, in the only place it stands.
fn number(line: &str, label: &str) -> f32 {
    let (_, after) = line.split_once(label).unwrap_or_else(|| panic!("{line}"));
    let end = after.find(|c: char| c != '.' && !c.is_ascii_digit());
    after[..end.unwrap_or(after.len())].parse().unwrap()
}

#[test]
fn a_line_at_each_interval_says_how_each_link_is() {
    let mut net = LoopbackNetwork::new(FRAME);
    let host = net.add_host(1, peer(1));
    net.run(30 * SECOND);
    assert!(lines(&mut net, host).is_empty(), "nobody to speak of");

    net.set_link(Link::delayed(Duration::from_millis(50)));
    let client = net.add_client(2, peer(2));
    net.run(21 * SECOND);
    for (peer, role, other) in [(host, "hosting", "0x2:"), (client, "joined", "the host:")] {
        let lines = lines(&mut net, peer);
        assert_eq!(lines.len(), 2, "{lines:?}");
        let line = &lines[1];
        assert!(line.contains(role) && line.contains(other), "{line}");
        assert!(line.contains("loss 0.0 %"), "{line}");
        // A round trip is measured on the machine's clock, which this network does not run on.
        assert!(line.contains("rtt "), "{line}");
        assert!(number(line, "s, ") > 0.0, "{line}");
    }

    // A tenth lost each way is nearly a fifth of the round trips.
    net.set_link(Link::delayed(Duration::from_millis(50)).with_loss(0.1));
    net.run(61 * SECOND);
    let lines = lines(&mut net, host);
    let losses = lines[1..].iter().map(|line| number(line, "loss "));
    let mean = losses.sum::<f32>() / (lines.len() - 1) as f32;
    assert!((13.0..25.0).contains(&mean), "{mean} in {lines:?}");
}

#[test]
fn a_peer_that_goes_has_its_line_at_once() {
    let mut net = LoopbackNetwork::new(FRAME);
    let host = net.add_host(1, peer(1));
    let a = net.add_client(2, peer(2));
    let b = net.add_client(3, peer(3));
    net.run(3 * SECOND);
    net.leave(a);
    net.run(2);
    let host_lines = lines(&mut net, host);
    assert_eq!(host_lines.len(), 1, "{host_lines:?}");
    assert!(host_lines[0].contains("0x2: gone"), "{host_lines:?}");
    assert!(host_lines[0].contains("0x3: route"), "{host_lines:?}");
    let left = lines(&mut net, a);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("the host: gone, route"), "{left:?}");

    // A link that breaks in a lobby that holds the seat is a line on both sides too.
    net.set_reconnection(Some(Reconnectable {
        within: Duration::from_secs(5),
    }));
    net.run(2);
    net.break_link(b);
    net.run(2);
    for peer in [host, b] {
        let lines = lines(&mut net, peer);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(": gone, route"), "{lines:?}");
    }

    // And where the session ended, why.
    let mut net = LoopbackNetwork::new(FRAME);
    net.add_host(1, peer(1));
    let a = net.add_client(2, peer(2));
    net.run(3 * SECOND);
    net.lose_host(HostDeparture::Crashes);
    net.run(2);
    let ended = lines(&mut net, a);
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(ended[0].contains("the host: gone (HostGone)"), "{ended:?}");
}
