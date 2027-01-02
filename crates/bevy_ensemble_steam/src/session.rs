//! Servicing `bevy_ensemble`'s backend-neutral session requests.
//!
//! Two of these are translations of something that already existed. The third,
//! [`leave_lobby`], is the reason this seam is worth having at all: leaving a Steam session is
//! not "despawn the lobby entity" the way it is over WebRTC — the P2P sessions have to be closed
//! and the Steam lobby left, in that order — and until now that knowledge lived in each *game*
//! that used this backend, which is exactly the wrong place for it.

use bevy::prelude::*;
use bevy_ensemble::{
    CloseLobby, Host, JoinLobby, LeaveLobby, Lobby, LobbyClient, LobbyLeft, LobbyLeftReason,
    MaxLobbyPlayers, PendingLobby, PublicLobbies, PublicLobbyInfo, RefreshLobbies,
};
use bevy_steamworks::Client;

use crate::{
    JoinSteamLobby, LobbyClientSteamId, LobbyHostSteamId, LobbySteamId, SteamLobbies,
    close_session, host_of, steam_lobby_size,
};

/// Discovery restarts by dropping the cached list: `search_lobbies` searches again the
/// moment neither it nor its pending half is present.
pub(crate) fn refresh_lobbies(
    mut commands: Commands,
    mut requests: MessageReader<RefreshLobbies>,
    mut public_lobbies: ResMut<PublicLobbies>,
) {
    if requests.read().next().is_none() {
        return;
    }

    public_lobbies.0.clear();
    commands.remove_resource::<SteamLobbies>();
}

/// Publish the lobby search in the shape every backend publishes it in, friends' lobbies first.
///
/// A game that only wants "what can I join" reads [`PublicLobbies`] and does not know which
/// backend answered; [`SteamLobbies`] has the Steam-only details (whose lobbies are friends').
/// The `code` field is empty because Steam has no join codes; the id is the lobby's raw bits,
/// which is what [`JoinLobby`] expects back.
pub(crate) fn publish_public_lobbies(
    steam_lobbies: Option<Res<SteamLobbies>>,
    max_lobby_players: Res<MaxLobbyPlayers>,
    mut public_lobbies: ResMut<PublicLobbies>,
) {
    let Some(steam_lobbies) = steam_lobbies else {
        return;
    };
    if !steam_lobbies.is_changed() {
        return;
    }

    public_lobbies.0 = steam_lobbies
        .0
        .iter()
        .map(|lobby| PublicLobbyInfo {
            lobby_id: lobby.lobby_id.raw(),
            code: String::new(),
            host_name: lobby.host_name.clone(),
            player_count: lobby.member_count as u32,
            // What its host created it with; this peer's own size only if Steam has not said.
            max_players: lobby
                .member_limit
                .map_or(steam_lobby_size(*max_lobby_players), |limit| limit as u32),
            metadata: lobby.metadata.clone(),
        })
        .collect();
}

pub(crate) fn join_lobby(
    mut requests: MessageReader<JoinLobby>,
    mut joins: MessageWriter<JoinSteamLobby>,
) {
    for request in requests.read() {
        joins.write(JoinSteamLobby(crate::LobbyId::from_raw(request.0)));
    }
}

/// A host closing its lobby marks it closed in the Steam lobby's data first, so a member that
/// sees the host leave before the core's `LobbyClosed` arrives leaves too, rather than taking the
/// lobby over. See [`CLOSED_LOBBY_KEY`](crate::CLOSED_LOBBY_KEY).
pub(crate) fn close_lobby(
    mut requests: MessageReader<CloseLobby>,
    steam_client: Res<Client>,
    hosted: Query<&LobbySteamId, (With<Lobby>, With<Host>)>,
) {
    if requests.read().next().is_none() {
        return;
    }
    for lobby_id in hosted.iter() {
        steam_client
            .matchmaking()
            .set_lobby_data(lobby_id.0, crate::CLOSED_LOBBY_KEY, "1");
    }
}

/// Close the P2P sessions, leave the Steam lobby, then despawn the entities.
///
/// Order matters: `leave_lobby` on a lobby we still hold open sessions into leaves those sessions
/// dangling until Steam times them out, and a peer that rejoins inside that window inherits a
/// half-dead connection.
pub(crate) fn leave_lobby(
    mut commands: Commands,
    mut requests: MessageReader<LeaveLobby>,
    mut lobby_left: MessageWriter<LobbyLeft>,
    steam_client: Res<Client>,
    host_lobbies: Query<(Entity, &LobbySteamId), (With<Lobby>, With<Host>)>,
    client_lobbies: Query<
        (Entity, &LobbySteamId, Option<&LobbyHostSteamId>),
        (With<Lobby>, Without<Host>),
    >,
    pending_lobbies: Query<(Entity, Option<&LobbySteamId>), With<PendingLobby>>,
    lobby_clients: Query<&LobbyClientSteamId, With<LobbyClient>>,
) {
    if requests.read().next().is_none() {
        return;
    }

    for (entity, lobby_id) in pending_lobbies.iter() {
        // A pending client has already entered the Steam lobby; abandoning the entity alone
        // would leave this peer listed as a member of a session it is not in.
        if let Some(lobby_id) = lobby_id {
            steam_client.matchmaking().leave_lobby(lobby_id.0);
        }
        commands.entity(entity).try_despawn();
    }

    let mut left = false;

    if let Some((host_entity, lobby_id)) = host_lobbies.iter().next() {
        for client_steam_id in lobby_clients.iter() {
            close_session(client_steam_id.0);
        }
        steam_client.matchmaking().leave_lobby(lobby_id.0);
        // The seats are not despawned here: they go with the lobby, which despawns them after
        // itself. A seat removed while its lobby still stands is a player removed from a session
        // that goes on, and is told so; these players are not being removed, the host is leaving.
        commands.entity(host_entity).try_despawn();
        left = true;
    }

    if let Some((client_entity, lobby_id, pinned_host)) = client_lobbies.iter().next() {
        let host = host_of(&steam_client, lobby_id.0, pinned_host);
        close_session(host);
        steam_client.matchmaking().leave_lobby(lobby_id.0);
        commands.entity(client_entity).try_despawn();
        left = true;
    }

    if left {
        lobby_left.write(LobbyLeft {
            reason: LobbyLeftReason::Left,
        });
    }
}
