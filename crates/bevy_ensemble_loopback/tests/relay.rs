//! What the host passes on, and to whom.

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy_ensemble::{
    EnsemblePlugin, LocalMultiplayerPlayerId, ReceivedEnsembleMessage, RelayAppExt, RelayLimit,
    RelayMessage, Relaying,
};
use bevy_ensemble_loopback::{LoopbackNetwork, LoopbackTransportPlugin, PeerId};
use serde::{Deserialize, Serialize};

const FRAME: Duration = Duration::from_micros(15_625);

#[derive(Message, Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TeamChat(String);

#[derive(Resource, Default)]
struct Heard(Vec<(u128, String)>);

/// Odd players are one team, even ones the other. Shouting is lowered; "secret" is refused.
fn to_the_team(InMut(said): InMut<Relaying<TeamChat>>) {
    let team = said.from % 2;
    said.to.retain(|who| who % 2 == team);
    said.message.0 = said.message.0.to_lowercase();
    if said.message.0 == "secret" {
        said.to.clear();
    }
}

fn peer(uuid: u128) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME))
        .add_plugins((EnsemblePlugin, LoopbackTransportPlugin))
        .register_relayed_message::<TeamChat, _>("TeamChat", RelayLimit::new(2.0, 4.0), to_the_team)
        .insert_resource(LocalMultiplayerPlayerId(uuid))
        .init_resource::<Heard>()
        .add_systems(
            Update,
            |mut chat: MessageReader<ReceivedEnsembleMessage<TeamChat>>, mut out: ResMut<Heard>| {
                for m in chat.read() {
                    out.0.push((m.sender.unwrap(), m.message.0.clone()));
                }
            },
        );
    app
}

fn say(net: &mut LoopbackNetwork, peer: PeerId, text: &str) {
    let lobby = net.lobby(peer);
    net.app_mut(peer)
        .world_mut()
        .trigger(RelayMessage::new(lobby, TeamChat(text.into())));
}

fn heard(net: &mut LoopbackNetwork, peer: PeerId) -> Vec<(u128, String)> {
    std::mem::take(&mut net.app_mut(peer).world_mut().resource_mut::<Heard>().0)
}

fn four() -> (LoopbackNetwork, [PeerId; 4]) {
    let mut net = LoopbackNetwork::new(FRAME);
    let peers = [
        net.add_host(1, peer(1)),
        net.add_client(2, peer(2)),
        net.add_client(3, peer(3)),
        net.add_client(4, peer(4)),
    ];
    net.run(20);
    (net, peers)
}

#[test]
fn only_those_the_filter_leaves_are_sent_it() {
    let (mut net, peers) = four();
    net.trace_packets(true);
    // A client, then the host, each to its own team.
    say(&mut net, peers[1], "PUSH-LEFT");
    say(&mut net, peers[0], "hold");
    net.run(5);
    let heard: Vec<_> = peers.iter().map(|p| heard(&mut net, *p)).collect();
    let pushed = vec![(2, "push-left".to_owned())];
    let hold = vec![(1, "hold".to_owned())];
    assert_eq!(heard, [hold.clone(), pushed.clone(), hold, pushed]);
    // Not only unread by the other team: never sent to them.
    let leaked = net
        .trace()
        .iter()
        .filter(|packet| packet.to == peers[2] && packet.contains(b"push-left"))
        .count();
    assert_eq!(leaked, 0);
}

#[test]
fn the_filter_can_refuse() {
    let (mut net, peers) = four();
    say(&mut net, peers[1], "secret");
    net.run(5);
    for peer in peers {
        assert!(heard(&mut net, peer).is_empty());
    }
}

#[test]
fn each_sender_is_held_to_the_rate_the_host_included() {
    let (mut net, peers) = four();
    for i in 0..10 {
        say(&mut net, peers[1], &format!("{i}"));
        say(&mut net, peers[0], &format!("{i}"));
    }
    net.run(5);
    assert_eq!(heard(&mut net, peers[3]).len(), 4, "the burst");
    assert_eq!(heard(&mut net, peers[2]).len(), 4, "the host's own");
    net.run(64);
    say(&mut net, peers[1], "later");
    net.run(5);
    assert_eq!(heard(&mut net, peers[3]).len(), 1);
}
