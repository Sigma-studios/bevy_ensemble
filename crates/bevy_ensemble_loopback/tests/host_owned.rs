//! A value the host owns, on every peer: on a change, for a late joiner, through a change of host,
//! and given back at the end.

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy_ensemble::{
    EnsemblePlugin, HostMigratable, HostOwnedPlugin, LobbyBroadcastPlugin, LocalMultiplayerPlayerId,
};
use bevy_ensemble_loopback::{HostDeparture, LoopbackNetwork, LoopbackTransportPlugin, PeerId};
use serde::{Deserialize, Serialize};

const FRAME: Duration = Duration::from_micros(15_625);

#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Rules(u8);

fn peer(uuid: u128, own: u8) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME))
        .add_plugins((
            EnsemblePlugin,
            LoopbackTransportPlugin,
            LobbyBroadcastPlugin,
            HostOwnedPlugin::<Rules>::default(),
        ))
        .insert_resource(LocalMultiplayerPlayerId(uuid))
        .insert_resource(Rules(own));
    app
}

fn rules(net: &LoopbackNetwork, peer: PeerId) -> u8 {
    net.app(peer).world().resource::<Rules>().0
}

fn set(net: &mut LoopbackNetwork, peer: PeerId, value: u8) {
    net.app_mut(peer).insert_resource(Rules(value));
}

#[test]
fn everybody_has_the_hosts_value_late_joiners_too() {
    let mut net = LoopbackNetwork::new(FRAME);
    let host = net.add_host(1, peer(1, 10));
    let a = net.add_client(2, peer(2, 20));
    net.run(20);
    assert_eq!(rules(&net, a), 10, "set before anybody joined");

    set(&mut net, host, 11);
    net.run(5);
    assert_eq!(rules(&net, a), 11);

    let b = net.add_client(3, peer(3, 30));
    net.run(20);
    assert_eq!(rules(&net, b), 11);

    // What a client writes is heard by nobody, and lasts until the host next says.
    set(&mut net, a, 99);
    net.run(5);
    assert_eq!((rules(&net, host), rules(&net, b)), (11, 11));
    set(&mut net, host, 12);
    net.run(5);
    assert_eq!(rules(&net, a), 12);
}

#[test]
fn a_new_host_keeps_the_value_and_says_it_from_then_on() {
    let mut net = LoopbackNetwork::new(FRAME);
    net.set_host_migration(Some(HostMigratable {
        successor_within: Duration::from_secs(4),
        reach_within: Duration::from_secs(2),
    }));
    net.add_host(1, peer(1, 10));
    let a = net.add_client(2, peer(2, 20));
    let b = net.add_client(3, peer(3, 30));
    net.run(20);
    net.lose_host(HostDeparture::Crashes);
    net.run(5);
    net.name_host(a);
    net.run(60);
    assert_eq!((rules(&net, a), rules(&net, b)), (10, 10));

    set(&mut net, a, 21);
    net.run(5);
    assert_eq!(rules(&net, b), 21);
    let c = net.add_client(4, peer(4, 40));
    net.run(20);
    assert_eq!(rules(&net, c), 21);
}

#[test]
fn a_client_has_its_own_value_back_when_it_leaves() {
    let mut net = LoopbackNetwork::new(FRAME);
    net.add_host(1, peer(1, 10));
    let a = net.add_client(2, peer(2, 20));
    net.run(20);
    assert_eq!(rules(&net, a), 10);
    net.leave(a);
    net.run(5);
    assert_eq!(rules(&net, a), 20);
}
