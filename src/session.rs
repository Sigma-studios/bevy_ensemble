//! Hosting, joining and leaving, said once, in terms no backend owns.
//!
//! A game's session code — start a lobby, list what is joinable, join one, leave, go back to the
//! menu when the lobby is lost — is the same code whichever wire it runs over. Written against a
//! backend's own types it is not, and a game supporting two transports ends up with two
//! near-identical files that must be edited together and drift when they are not.
//!
//! So the requests live here and the backend that is installed services them:
//!
//! | request | what a backend does with it |
//! | --- | --- |
//! | [`StartHosting`](struct@crate::StartHosting) | open a lobby on the platform |
//! | [`RefreshLobbies`] | rediscover joinable lobbies and publish [`PublicLobbies`] |
//! | [`JoinLobby`] | join the lobby with that id |
//! | [`LeaveLobby`] | close platform connections and despawn the lobby entities |
//! | [`SetLobbyVisibility`] | list the hosted lobby, or stop listing it |
//!
//! and [`PublicLobbies`] is the answer to "what can I join", in the same shape from every
//! backend. Hosting already had a neutral request; these are the other three.
//!
//! Exactly one transport is compiled into an app (see [`claim_transport`]), so a game writes its
//! session once against these and picks the backend with a cargo feature rather than with a `cfg`
//! through the middle of its own logic.
//!
//! # Lobby ids are u64 and mean nothing
//!
//! [`JoinLobby`] carries the same `u64` a backend put in [`PublicLobbyInfo::lobby_id`]. It is
//! opaque: a server-assigned id on WebRTC, a `LobbyId`'s raw bits on Steam. Menus should pass
//! back what discovery handed them rather than construct one.
//!
//! `SetLobbyVisibility` is applied to the lobby's [`LobbyVisibility`](crate::LobbyVisibility) by the
//! core; a backend reads that component rather than the message.
//!
//! [`claim_transport`]: crate::EnsembleTransportAppExt::claim_transport
//! [`PublicLobbies`]: crate::PublicLobbies
//! [`PublicLobbyInfo::lobby_id`]: crate::PublicLobbyInfo::lobby_id

use bevy::prelude::*;

/// Ask the installed backend to rediscover joinable lobbies.
///
/// The answer arrives as a change to [`PublicLobbies`](crate::PublicLobbies) — asynchronously,
/// because discovery is a network round trip on every backend that has one at all. A backend with
/// no concept of lobby discovery may ignore this.
#[derive(Message, Debug, Clone, Copy)]
pub struct RefreshLobbies;

/// Join the lobby with this id, as discovered in [`PublicLobbies`](crate::PublicLobbies).
#[derive(Message, Debug, Clone, Copy)]
pub struct JoinLobby(pub u64);

/// A session that was being opened will not be opening.
///
/// Written by the installed backend when a host or a join is given up on: the peer connection
/// failed, or the attempt ran past its deadline with nothing to show for it. The backend has
/// already despawned the lobby entity by the time this arrives -- see below -- so a game reading
/// this is being told *why*, not being asked what to do.
///
/// # The backend acts, and this says why
///
/// Unlike [`RegistryMismatch`], which leaves a promoted lobby standing because a game might
/// reasonably choose what to do with one, a lobby that never opened has nothing worth keeping:
/// no roster, no code, no data channel, nothing a screen could show. Worse, leaving it standing
/// soft-locks the peer -- the backends refuse a fresh join while one is pending, so a consumer
/// that did not know to clean up could never retry.
///
/// The correct action is also not uniform, which is the other reason it is not the game's. A
/// client whose connection fails has lost its whole session; a host whose incoming client fails
/// has lost one player and must keep hosting for everybody else. The backend knows which role it
/// holds, and every consumer working that out again is how the difference gets got wrong.
///
/// [`RegistryMismatch`]: https://docs.rs/bevy_ticked_networking_ensemble
#[derive(Message, Debug, Clone)]
pub struct LobbyJoinFailed {
    /// Why, in words a game can put in front of a player.
    pub reason: String,
}

/// Leave the current session, hosted or joined.
///
/// A backend handling this closes its platform-level connections and despawns the lobby and
/// `LobbyClient` entities. Game-side teardown — state, local identity — belongs to the game and
/// is not this message's business.
#[derive(Message, Debug, Clone, Copy)]
pub struct LeaveLobby;

/// End the lobby this peer hosts, for everyone in it.
///
/// A host that sends [`LeaveLobby`] from a lobby that can migrate hands it to another member, and
/// the session goes on without it. This is the other thing a host can mean — the game is over —
/// and nobody takes the lobby over: every client ends its session with
/// `LobbyLeft { HostGone }`, and the host leaves on the next frame. Ignored on a client.
#[derive(Message, Debug, Clone, Copy)]
pub struct CloseLobby;

/// Change whether the lobby this peer hosts is listed. See
/// [`LobbyVisibility`](crate::LobbyVisibility).
///
/// Applied to the host's lobby entity — pending or created — by the core, and carried to the
/// platform by the backend. Ignored, with a warning, on a peer that hosts nothing: a client cannot
/// change how its host's lobby is listed.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetLobbyVisibility(pub crate::LobbyVisibility);

/// Registers the backend-neutral session requests.
///
/// Added by [`EnsemblePlugin`](crate::EnsemblePlugin), so a game and a backend can both assume
/// the messages exist.
pub(crate) fn register_session_messages(app: &mut App) {
    app.add_message::<RefreshLobbies>()
        .add_message::<JoinLobby>()
        .add_message::<LeaveLobby>()
        .add_message::<CloseLobby>()
        .add_message::<SetLobbyVisibility>()
        .add_message::<LobbyJoinFailed>()
        .add_message::<LobbyLeft>();
}

/// A session this peer was in has ended, and why.
///
/// Written by whoever tears the lobby down — the core when a client is kicked or its host stops
/// answering, a backend when the host disconnects or the signalling server goes — so a game has
/// one place to learn that it is no longer in a session, and can tell a kick from a crash. Until
/// this existed a departing peer had to watch `RemovedComponents<Lobby>`, which never fires for a
/// join that was refused, and could not tell "you were kicked" from "the host left".
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct LobbyLeft {
    pub reason: LobbyLeftReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbyLeftReason {
    /// This peer asked to leave.
    Left,
    /// The host removed this peer.
    Kicked,
    /// The host heard nothing from this peer for longer than [`PeerTimeout`](crate::PeerTimeout)
    /// and gave its seat up. The connection was failing in this direction, since this peer is
    /// still hearing the host.
    TimedOut,
    /// The host's connection ended, or it closed the lobby. In a lobby that can migrate, only
    /// after no new host was named, or the one named could not be reached.
    HostGone,
    /// Nothing was heard from the host for longer than [`PeerTimeout`](crate::PeerTimeout).
    PeerTimeout,
    /// The signalling connection closed, so no new peer could ever be reached.
    SignallingLost,
    /// The two builds do not speak the same protocol; the text names the difference.
    ProtocolMismatch(String),
}
