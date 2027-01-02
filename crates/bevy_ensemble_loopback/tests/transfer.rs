//! Large things, in parts: both ways, several at once, over a slow link, over the limit, cancelled,
//! and cut short.

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy_ensemble::{
    EnsemblePlugin, HostMigratable, LocalMultiplayerPlayerId, SendTransfer, TransferFailed,
    TransferFailure, TransferPlugin, TransferReceived, TransferSent, Transfers,
};
use bevy_ensemble_loopback::{
    HostDeparture, Link, LoopbackNetwork, LoopbackTransportPlugin, PeerId,
};

const FRAME: Duration = Duration::from_micros(15_625);
const MAX: usize = 300_000;
const WINDOW: usize = 32 * 1024;

#[derive(Resource, Default)]
struct Log {
    received: Vec<TransferReceived>,
    sent: Vec<TransferSent>,
    failed: Vec<TransferFailed>,
}

fn peer_with(uuid: u128, max_bytes: usize) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME))
        .add_plugins((
            EnsemblePlugin,
            LoopbackTransportPlugin,
            TransferPlugin {
                max_bytes,
                ..default()
            },
        ))
        .insert_resource(LocalMultiplayerPlayerId(uuid))
        .init_resource::<Log>()
        .add_systems(
            Update,
            |mut received: MessageReader<TransferReceived>,
             mut sent: MessageReader<TransferSent>,
             mut failed: MessageReader<TransferFailed>,
             mut log: ResMut<Log>| {
                log.received.extend(received.read().cloned());
                log.sent.extend(sent.read().cloned());
                log.failed.extend(failed.read().cloned());
            },
        );
    app
}

fn peer(uuid: u128) -> App {
    peer_with(uuid, MAX)
}

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8 ^ seed).collect()
}

/// From `peer` through its lobby: to the host, or from the host to everybody.
fn send(net: &mut LoopbackNetwork, peer: PeerId, name: &str, bytes: Vec<u8>) {
    let lobby = net.lobby(peer);
    net.app_mut(peer)
        .world_mut()
        .trigger(SendTransfer::new(lobby, name, bytes));
}

fn log(net: &LoopbackNetwork, peer: PeerId) -> &Log {
    net.app(peer).world().resource::<Log>()
}

fn under_way(net: &LoopbackNetwork, peer: PeerId) -> usize {
    net.app(peer).world().resource::<Transfers>().iter().count()
}

fn failures(net: &LoopbackNetwork, peer: PeerId) -> Vec<(bool, TransferFailure)> {
    let failed = log(net, peer).failed.iter();
    failed.map(|f| (f.sending, f.reason)).collect()
}

#[test]
fn a_map_goes_up_to_the_host_and_down_to_everybody() {
    let mut net = LoopbackNetwork::new(FRAME);
    let host = net.add_host(1, peer(1));
    let a = net.add_client(2, peer(2));
    let b = net.add_client(3, peer(3));
    net.run(20);
    let map = bytes(MAX, 7);
    send(&mut net, a, "map", map.clone());
    send(&mut net, a, "nothing", Vec::new());
    net.run(60);
    let up = &log(&net, host).received;
    assert_eq!(up.len(), 2);
    assert_eq!((up[0].peer, up[0].name.as_str()), (2, "map"));
    assert!(up[0].bytes == map);
    assert!(up[1].name == "nothing" && up[1].bytes.is_empty());
    assert_eq!(log(&net, a).sent.len(), 2);

    send(&mut net, host, "map", map.clone());
    net.run(60);
    for client in [a, b] {
        let down = &log(&net, client).received;
        assert_eq!(down.len(), 1);
        assert!(down[0].peer == 1 && down[0].bytes == map);
    }
    for peer in [host, a, b] {
        assert!(failures(&net, peer).is_empty());
        assert_eq!(under_way(&net, peer), 0);
    }
}

#[test]
fn no_more_than_the_window_is_on_its_way_and_both_sides_see_it_progress() {
    let mut net = LoopbackNetwork::new(FRAME);
    let host = net.add_host(1, peer(1));
    let a = net.add_client(2, peer(2));
    net.run(20);
    net.set_link(Link::delayed(Duration::from_millis(100)));
    send(&mut net, host, "map", bytes(MAX, 1));
    let mut halfway = 0;
    let mut last = 0;
    for _ in 0..400 {
        net.run(1);
        let progress = |peer| {
            let transfers = net.app(peer).world().resource::<Transfers>();
            transfers.iter().next().map(|p| (p.done, p.total))
        };
        let (Some((acked, total)), Some((got, _))) = (progress(host), progress(a)) else {
            continue;
        };
        assert_eq!(total, MAX);
        assert!(acked <= got && got <= acked + WINDOW, "{acked} of {got}");
        assert!(acked >= last);
        last = acked;
        halfway += usize::from((1..MAX).contains(&acked));
    }
    assert!(halfway > 20, "no progress to show");
    assert_eq!(log(&net, a).received.len(), 1);
    assert_eq!(log(&net, host).sent.len(), 1);
}

#[test]
fn what_is_over_either_limit_is_refused() {
    let mut net = LoopbackNetwork::new(FRAME);
    let host = net.add_host(1, peer_with(1, 1000));
    let a = net.add_client(2, peer(2));
    net.run(20);
    // Over the sender's own: not sent. Over the receiver's: refused.
    send(&mut net, a, "huge", bytes(MAX + 1, 0));
    send(&mut net, a, "big", bytes(100_000, 0));
    send(&mut net, a, "small", bytes(1000, 0));
    net.run(40);
    let too_large = (true, TransferFailure::TooLarge);
    assert_eq!(failures(&net, a), [too_large, too_large]);
    let received = &log(&net, host).received;
    assert_eq!(received.len(), 1, "the next one in line still goes");
    assert_eq!(received[0].name, "small");
}

#[test]
fn either_side_can_cancel() {
    for by_sender in [true, false] {
        let mut net = LoopbackNetwork::new(FRAME);
        let host = net.add_host(1, peer(1));
        let a = net.add_client(2, peer(2));
        net.run(20);
        net.set_link(Link::delayed(Duration::from_millis(100)));
        send(&mut net, host, "map", bytes(MAX, 1));
        net.run(30);
        assert_eq!((under_way(&net, host), under_way(&net, a)), (1, 1));
        let (canceller, other) = if by_sender { (host, a) } else { (a, host) };
        let with = if by_sender { 2 } else { 1 };
        net.app_mut(canceller)
            .world_mut()
            .resource_mut::<Transfers>()
            .cancel(with, "map");
        net.run(60);
        assert_eq!((under_way(&net, host), under_way(&net, a)), (0, 0));
        assert_eq!(
            failures(&net, other),
            [(!by_sender, TransferFailure::Cancelled)]
        );
        assert!(failures(&net, canceller).is_empty());
        assert!(log(&net, a).received.is_empty());
    }
}

#[test]
fn a_transfer_does_not_outlive_its_link() {
    let mut net = LoopbackNetwork::new(FRAME);
    net.set_host_migration(Some(HostMigratable {
        successor_within: Duration::from_secs(4),
        reach_within: Duration::from_secs(2),
    }));
    let host = net.add_host(1, peer(1));
    let a = net.add_client(2, peer(2));
    let b = net.add_client(3, peer(3));
    net.run(20);
    net.set_link(Link::delayed(Duration::from_millis(100)));
    send(&mut net, host, "map", bytes(MAX, 1));
    net.run(30);
    net.leave(b);
    net.run(5);
    assert_eq!(failures(&net, host), [(true, TransferFailure::LinkLost)]);
    assert_eq!(failures(&net, b), [(false, TransferFailure::LinkLost)]);
    assert_eq!(under_way(&net, host), 1, "the other player's goes on");

    // The host goes, and the one in its place starts with nothing under way.
    net.lose_host(HostDeparture::Crashes);
    net.run(5);
    net.name_host(a);
    net.run(60);
    assert_eq!(failures(&net, a), [(false, TransferFailure::LinkLost)]);
    assert_eq!(under_way(&net, a), 0);
}
