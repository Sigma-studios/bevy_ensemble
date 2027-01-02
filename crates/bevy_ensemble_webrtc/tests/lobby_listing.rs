//! The server browser, and the name a lobby is listed under.
//!
//! Everything here is settled over the WebSocket to the signalling server, so unlike
//! `host_migration` there is no ICE to be missing on a CI machine and nothing is ever
//! inconclusive. Real apps running the real plugin against a real in-process server; what is
//! stubbed out is only WebRTC, which none of these reach.
#![cfg(not(target_arch = "wasm32"))]

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_ensemble::{
    EnsemblePlugin, LeaveLobby, Lobby, LobbyMetadata, LobbyVisibility, PendingLobby, PublicLobbies,
    SetLobbyVisibility, StartHosting,
};
use bevy_ensemble_webrtc::server::test_support::SignallingServer;
use bevy_ensemble_webrtc::{
    BevyEnsembleWebrtcPlugin, IceServers, JoinWebrtcLobbyByCode, LobbyWebrtcCode, LobbyWebrtcId,
    RefreshLobbyList, SignallingAppExt, SignallingDisplayName,
};

const SETTLE: Duration = Duration::from_secs(20);
const FRAME: Duration = Duration::from_millis(4);

fn app(server: &SignallingServer, name: &str) -> App {
    game_app(server, name, "")
}

/// A peer of `game`: the same app, declaring which game it is.
fn game_app(server: &SignallingServer, name: &str, game: &str) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(EnsemblePlugin)
        .add_plugins(BevyEnsembleWebrtcPlugin {
            server_url: server.ws_url(),
            display_name: name.into(),
            ice_servers: IceServers::none(),
            game: game.into(),
            ..default()
        });
    app
}

fn run_until(
    apps: &mut Vec<App>,
    within: Duration,
    mut done: impl FnMut(&mut Vec<App>) -> bool,
) -> bool {
    let deadline = Instant::now() + within;
    loop {
        for app in apps.iter_mut() {
            app.update();
        }
        if done(apps) {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(FRAME);
    }
}

/// The code of the lobby this peer is in, if it is in one the server has named.
fn code(app: &mut App) -> Option<String> {
    let world = app.world_mut();
    world
        .query_filtered::<&LobbyWebrtcCode, With<Lobby>>()
        .iter(world)
        .next()
        .map(|code| code.0.clone())
}

/// The server list as this peer has been told it: code and host name, in order.
fn listed(app: &App) -> Vec<(String, String)> {
    app.world()
        .get_resource::<PublicLobbies>()
        .map(|lobbies| {
            lobbies
                .0
                .iter()
                .map(|lobby| (lobby.code.clone(), lobby.host_name.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn host(apps: &mut Vec<App>, peer: usize) -> String {
    host_as(apps, peer, StartHosting)
}

fn host_as(apps: &mut Vec<App>, peer: usize, request: StartHosting) -> String {
    apps[peer].world_mut().write_message(request);
    assert!(
        run_until(apps, SETTLE, |apps| code(&mut apps[peer]).is_some()),
        "the server never created the lobby"
    );
    code(&mut apps[peer]).unwrap()
}

#[test]
fn a_fresh_connection_is_given_the_listing_without_asking_for_it() {
    let server = SignallingServer::start();
    let mut apps = vec![app(&server, "ava")];
    let hosted = host(&mut apps, 0);

    // Somebody else opens the game and asks for nothing at all. A browser that is empty until the
    // player finds the refresh button reads as "there is nobody playing", which is the one thing
    // it must never say by accident.
    apps.push(app(&server, "bo"));
    assert!(
        run_until(&mut apps, SETTLE, |apps| !listed(&apps[1]).is_empty()),
        "the listing stayed empty with nobody having pressed refresh"
    );
    assert_eq!(listed(&apps[1]), vec![(hosted, "ava".to_owned())]);
}

#[test]
fn a_name_set_before_the_first_frame_still_reaches_the_server() {
    let server = SignallingServer::start();
    let mut apps = vec![app(&server, "Player")];
    // A game that knows who the player is at startup — read back from a save, or from the page's
    // storage — and fills the resource in before anything has run.
    apps[0]
        .world_mut()
        .resource_mut::<SignallingDisplayName>()
        .0 = "ava".into();

    let hosted = host(&mut apps, 0);
    apps.push(app(&server, "bo"));
    assert!(run_until(&mut apps, SETTLE, |apps| !listed(&apps[1]).is_empty()));
    assert_eq!(
        listed(&apps[1]),
        vec![(hosted, "ava".to_owned())],
        "the lobby is listed under the name the plugin was built with, not the one it was given"
    );
}

#[test]
fn a_lobby_is_listed_under_its_hosts_name_after_the_host_has_left_another() {
    let server = SignallingServer::start();
    let mut apps = vec![app(&server, "Player")];
    apps[0]
        .world_mut()
        .resource_mut::<SignallingDisplayName>()
        .0 = "ava".into();

    // Host one, leave it — which rebuilds the signalling socket, and so authenticates again —
    // then host another.
    host(&mut apps, 0);
    apps[0].world_mut().write_message(LeaveLobby);
    assert!(
        run_until(&mut apps, SETTLE, |apps| code(&mut apps[0]).is_none()),
        "never left the first lobby"
    );
    let second = host(&mut apps, 0);

    apps.push(app(&server, "bo"));
    assert!(run_until(&mut apps, SETTLE, |apps| !listed(&apps[1]).is_empty()));
    assert_eq!(
        listed(&apps[1]),
        vec![(second, "ava".to_owned())],
        "the rebuilt connection re-authenticated as the plugin's placeholder"
    );
}

#[test]
fn the_listing_holds_this_games_lobbies_and_no_other_games() {
    let server = SignallingServer::start();
    let mut apps = vec![
        game_app(&server, "ava", "run-2d"),
        game_app(&server, "cy", "una_volley"),
    ];
    // Hosted on a rebuilt connection, the way every lobby after a player's first one is: leaving
    // a lobby builds a new signalling socket, and it has to say which game it is all over again.
    host(&mut apps, 0);
    apps[0].world_mut().write_message(LeaveLobby);
    assert!(
        run_until(&mut apps, SETTLE, |apps| code(&mut apps[0]).is_none()),
        "never left the first lobby"
    );
    let ours = host(&mut apps, 0);
    host(&mut apps, 1);

    apps.push(game_app(&server, "bo", "run-2d"));
    assert!(run_until(&mut apps, SETTLE, |apps| !listed(&apps[2]).is_empty()));
    assert_eq!(
        listed(&apps[2]),
        vec![(ours, "ava".to_owned())],
        "another game's lobby is in the listing"
    );
}

/// Where a game keeps its player's name: a profile, a menu's text field.
#[derive(Resource)]
struct Profile {
    name: String,
}

/// The listing follows the game's own name for its player, bridged once rather than copied into
/// [`SignallingDisplayName`] by every game: the name it has at startup, and the name it changes to
/// while hosting.
#[test]
fn the_listing_follows_the_name_a_game_keeps_for_its_player() {
    let server = SignallingServer::start();
    let mut apps = vec![app(&server, "Player")];
    apps[0]
        .insert_resource(Profile { name: "ava".into() })
        .sync_listing_name_from(|profile: &Profile| profile.name.clone());

    let hosted = host(&mut apps, 0);
    apps.push(app(&server, "bo"));
    assert!(run_until(&mut apps, SETTLE, |apps| !listed(&apps[1]).is_empty()));
    assert_eq!(listed(&apps[1]), vec![(hosted.clone(), "ava".to_owned())]);

    apps[0].world_mut().resource_mut::<Profile>().name = "ava the second".into();
    let renamed = vec![(hosted, "ava the second".to_owned())];
    assert!(
        run_until(&mut apps, SETTLE, |apps| {
            apps[1]
                .world_mut()
                .write_message(bevy_ensemble_webrtc::RefreshLobbyList);
            listed(&apps[1]) == renamed
        }),
        "the listing kept {:?}",
        listed(&apps[1])
    );
}

/// The visibility on this peer's lobby entity, pending or not.
fn visibility(app: &mut App) -> Option<LobbyVisibility> {
    let world = app.world_mut();
    world
        .query_filtered::<&LobbyVisibility, Or<(With<Lobby>, With<PendingLobby>)>>()
        .iter(world)
        .next()
        .copied()
}

/// Refresh `peer`'s listing until it holds `expected`.
fn listing_becomes(apps: &mut Vec<App>, peer: usize, expected: &[String]) -> bool {
    run_until(apps, SETTLE, |apps| {
        apps[peer].world_mut().write_message(RefreshLobbyList);
        listed(&apps[peer])
            .into_iter()
            .map(|(code, _)| code)
            .collect::<Vec<_>>()
            == expected
    })
}

/// A private lobby is in nobody's server browser, and its code still gets a player in.
#[test]
fn a_private_lobby_is_not_listed_and_is_joined_by_its_code() {
    let server = SignallingServer::start();
    let mut apps = vec![app(&server, "ava"), app(&server, "cy")];
    let private = host_as(&mut apps, 0, StartHosting::private());
    let public = host(&mut apps, 1);
    assert_eq!(visibility(&mut apps[0]), Some(LobbyVisibility::Private));
    assert_eq!(visibility(&mut apps[1]), Some(LobbyVisibility::Public));

    apps.push(app(&server, "bo"));
    assert!(
        listing_becomes(&mut apps, 2, std::slice::from_ref(&public)),
        "the listing was {:?}",
        listed(&apps[2])
    );

    // The server's answer is all this needs: the WebRTC half of the join is not under test.
    apps[2]
        .world_mut()
        .write_message(JoinWebrtcLobbyByCode(private.to_lowercase()));
    assert!(
        run_until(&mut apps, SETTLE, |apps| {
            let world = apps[2].world_mut();
            world
                .query::<(&LobbyWebrtcId, &LobbyVisibility)>()
                .iter(world)
                .any(|(_, visibility)| *visibility == LobbyVisibility::Private)
        }),
        "the joiner was never told it is in a private lobby"
    );
}

/// A host makes its lobby private and public again while it runs, and the listing follows.
#[test]
fn a_host_can_make_its_lobby_private_and_public_again() {
    let server = SignallingServer::start();
    let mut apps = vec![app(&server, "ava"), app(&server, "bo")];
    let code = host(&mut apps, 0);
    assert!(listing_becomes(&mut apps, 1, std::slice::from_ref(&code)));

    apps[0]
        .world_mut()
        .write_message(SetLobbyVisibility(LobbyVisibility::Private));
    assert!(
        listing_becomes(&mut apps, 1, &[]),
        "the lobby stayed listed: {:?}",
        listed(&apps[1])
    );
    assert_eq!(visibility(&mut apps[0]), Some(LobbyVisibility::Private));

    apps[0]
        .world_mut()
        .write_message(SetLobbyVisibility(LobbyVisibility::Public));
    assert!(
        listing_becomes(&mut apps, 1, std::slice::from_ref(&code)),
        "the lobby was never listed again"
    );
    assert_eq!(visibility(&mut apps[0]), Some(LobbyVisibility::Public));
}

/// What a host says about its lobby, before and while it hosts, is in everybody's list.
#[test]
fn the_listing_carries_what_a_host_says_about_its_lobby() {
    let server = SignallingServer::start();
    let mut apps = vec![app(&server, "ava"), app(&server, "bo")];
    let say = |apps: &mut Vec<App>, key: &str, value: &str| {
        assert!(
            apps[0]
                .world_mut()
                .resource_mut::<LobbyMetadata>()
                .set(key, value)
        );
    };
    let reads = |apps: &mut Vec<App>, expected: &[(&str, &str)]| {
        run_until(apps, SETTLE, |apps| {
            apps[1].world_mut().write_message(RefreshLobbyList);
            apps[1]
                .world()
                .get_resource::<PublicLobbies>()
                .and_then(|lobbies| lobbies.0.first())
                .is_some_and(|lobby| lobby.metadata.iter().eq(expected.iter().copied()))
        })
    };
    say(&mut apps, "map", "arena");
    host(&mut apps, 0);
    assert!(reads(&mut apps, &[("map", "arena")]));

    say(&mut apps, "map", "");
    say(&mut apps, "status", "match");
    assert!(reads(&mut apps, &[("status", "match")]));
}
