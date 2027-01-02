use bevy::prelude::*;
use bevy_ensemble::{
    AwaitingHost, EnsembleAppExt, EnsembleTransportAppExt, Host, HostLost, HostMigratable,
    HostUuid, Instant, Lobby, LobbyClient, LobbyClientPlayerUuid, LobbyJoinFailed, LobbyLeft,
    LobbyLeftReason, LobbyMetadata, LobbyParticipantOf, LobbyVisibility, LocalMultiplayerPlayerId,
    MaxLobbyPlayers, MessageAuthority, NewHostNamed, ParticipantDeparted, PendingLobby,
    RequestLobby, SerializedLobbyPacket, decode_ensemble_packet, encode_ensemble_message,
};

/// The `bevy-steamworks` this crate is built against.
///
/// Use it — `bevy_ensemble_steam::bevy_steamworks::Client` — rather than depending on
/// `bevy-steamworks` yourself. [`BevyEnsembleSteamPlugin`] adds `SteamworksPlugin`, and that is
/// what inserts the `Client` resource; a consumer that reaches `Client` through a second copy of
/// the crate gets a second, unrelated type. Cargo builds both without complaint, and then every
/// system taking `Res<Client>` silently fails parameter validation at runtime, saying nothing
/// about why. Going through this re-export makes that impossible rather than documented.
pub use bevy_steamworks;
pub use bevy_steamworks::LobbyId;
use bevy_steamworks::{
    CallbackResult, ChatMemberStateChange, ChatRoomEnterResponse, Client, DistanceFilter,
    FriendFlags, LobbyKey, LobbyListFilter, LobbyType, SteamAPIInitError, SteamId, SteamworksEvent,
    SteamworksPlugin, StringFilter, StringFilterKind,
    networking_types::{NetworkingIdentity, SendFlags},
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

mod session;

pub const DEFAULT_STEAM_APP_ID: u32 = 480;
/// TODO: this is EResult::k_EResultOK, swap it out for the proper type once exposed by steamworks-rs
const STEAM_RESULT_OK: u32 = 1;
/// The most members Steam lets a lobby have: `ISteamMatchmaking::CreateLobby`'s `cMaxMembers`
/// "can not be above 250". A larger [`MaxLobbyPlayers`] is created at this size.
pub const STEAM_MAX_LOBBY_MEMBERS: u32 = 250;

/// The size a Steam lobby is created with for the game's [`MaxLobbyPlayers`]: `0` (as many as the
/// platform allows) and anything above Steam's limit are [`STEAM_MAX_LOBBY_MEMBERS`].
pub fn steam_lobby_size(max: MaxLobbyPlayers) -> u32 {
    match max.0 {
        0 => STEAM_MAX_LOBBY_MEMBERS,
        n => n.min(STEAM_MAX_LOBBY_MEMBERS),
    }
}

/// Steam over `app_id`. Without a running Steam client the plugin still builds: it inserts
/// [`SteamUnavailable`] instead of the `Client`, and every host or join fails with a
/// [`LobbyJoinFailed`] that says why.
pub struct BevyEnsembleSteamPlugin {
    pub app_id: u32,
    /// Which game this is, so the lobby list holds this game's lobbies and no other's: written
    /// into every hosted lobby's data and required of every listed one. The same string as
    /// `BevyEnsembleWebrtcPlugin::game`; it matters most on a shared app id such as the test app
    /// 480, which every game in development uses. Empty lists every lobby of the app.
    pub game: String,
}

/// Steam did not answer when the game started, so there is no `Client` resource for this run: it is
/// not running, is out of date, or does not know the app id. Displays as the reason.
///
/// There as soon as [`BevyEnsembleSteamPlugin`] is added, so a game that cannot do without Steam
/// says so and ends, and one that can runs on. Either way a game's own systems that take
/// `Res<Client>` need `run_if(resource_exists::<Client>)`.
///
/// ```rust,ignore
/// app.add_plugins(BevyEnsembleSteamPlugin { app_id, game });
/// if let Some(why) = app.world().get_resource::<SteamUnavailable>() {
///     error!("start Steam, then the game: {why}");
/// }
/// ```
#[derive(Resource, Debug)]
pub struct SteamUnavailable(pub SteamAPIInitError);

impl std::fmt::Display for SteamUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// [`BevyEnsembleSteamPlugin::game`], kept for lobby creation and the lobby search.
#[derive(Resource, Clone, Debug, Default)]
struct SteamGame(String);

#[derive(Component)]
pub struct LobbySteamId(pub LobbyId);

#[derive(Component)]
pub struct LobbyClientSteamId(pub SteamId);

/// The peer this client treats as its host: the Steam lobby's owner when the client joined, and
/// after that whoever Steam hands ownership to.
///
/// Pinned rather than read back from `lobby_owner()` on every packet. Steam reassigns ownership
/// when the owner leaves, and trust has to move in one step: [`follow_lobby_owner`] repins it and
/// tells the core in the same frame, so the new host's packets are compared against the protocol
/// before any of them is read, and the old host's are dropped from then on.
#[derive(Component, Clone, Copy, Debug)]
pub struct LobbyHostSteamId(pub SteamId);

/// How long a Steam lobby waits for a new owner, then for the new owner to be reached.
///
/// Steam hands ownership over as soon as an owner leaves the lobby. An owner that crashed or lost
/// its connection is only dropped once Steam's servers notice, which takes tens of seconds, so the
/// wait is a minute. Reaching the new owner opens a P2P session, as a join does.
const STEAM_HOST_MIGRATION: HostMigratable = HostMigratable {
    successor_within: std::time::Duration::from_secs(60),
    reach_within: std::time::Duration::from_secs(20),
};

/// What a client should do about the lobby owner Steam names this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnerChange {
    /// The owner is still the pinned host, or Steam names nobody.
    None,
    /// Steam made this peer the owner: it hosts now.
    Promote,
    /// Steam made another member the owner: follow it.
    Follow(SteamId),
}

/// Compare the owner Steam names with the host this client pinned.
///
/// An owner of 0 means Steam's cache has no answer for the lobby right now (it is being left, or
/// its data has not arrived), not that nobody owns it, so it changes nothing.
fn owner_change(pinned: SteamId, owner: SteamId, local: SteamId) -> OwnerChange {
    if owner.raw() == 0 || owner == pinned {
        OwnerChange::None
    } else if owner == local {
        OwnerChange::Promote
    } else {
        OwnerChange::Follow(owner)
    }
}

/// Whether a host was replaced: Steam names somebody else as the owner of the lobby it hosts.
///
/// It happens only when Steam dropped this peer's connection and handed the lobby to a member.
/// The members follow the new owner, so this peer's session is over.
fn replaced_as_host(owner: SteamId, local: SteamId) -> bool {
    owner.raw() != 0 && owner != local
}

/// The Steam lobby this peer is in, readable from outside the ECS.
///
/// Steam's session-request callback runs with no access to the world, and it has to answer "is
/// this SteamID a member of my lobby?" before a P2P session opens. So the systems that create,
/// join and leave a lobby keep this cell current, and the callback reads it. Zero means no lobby.
#[derive(Resource, Clone, Default)]
struct CurrentSteamLobby(Arc<AtomicU64>);

impl CurrentSteamLobby {
    fn get(&self) -> Option<LobbyId> {
        match self.0.load(Ordering::Acquire) {
            0 => None,
            raw => Some(LobbyId::from_raw(raw)),
        }
    }

    fn set(&self, lobby: Option<LobbyId>) {
        self.0
            .store(lobby.map_or(0, |lobby| lobby.raw()), Ordering::Release);
    }
}

/// Which side of the lobby this peer is on, for the trust decisions below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeerRole {
    Host,
    Client,
}

/// Whether to open a P2P session with `requester`: only a member of the lobby this peer is in.
///
/// Anyone who knows a SteamID can ask Steam to open a messages session with it; the lobby is
/// what says who is actually part of this game. With no lobby (`members` empty) nobody is.
fn accept_session_request(members: &[SteamId], requester: SteamId) -> bool {
    members.contains(&requester)
}

/// Whether a packet from `from` should be decoded at all.
///
/// A host takes packets from its lobby's members — it is about to spawn a `LobbyClient` for
/// whoever sends one, so a stranger must not get that far. A client takes packets from the one
/// peer it joined, `lobby_owner` (see [`LobbyHostSteamId`]); other members talk to it through
/// the host's relay, never directly, so anything direct from them is dropped unread. A client
/// that does not yet know its host trusts nobody.
fn accept_packet(
    role: PeerRole,
    lobby_owner: Option<SteamId>,
    members: &[SteamId],
    from: SteamId,
) -> bool {
    match role {
        PeerRole::Host => members.contains(&from),
        PeerRole::Client => lobby_owner == Some(from),
    }
}

/// Refusals are worth a `warn!` the first few times and noise after that.
const REFUSALS_LOGGED_LOUDLY: u64 = 3;

/// One public lobby of this game, as Steam's lobby search found it.
#[derive(Clone, Debug)]
pub struct SteamLobbySummary {
    pub lobby_id: LobbyId,
    /// The name its host published ([`HOST_NAME_LOBBY_KEY`]), else the owner's Steam name.
    pub host_name: String,
    pub member_count: usize,
    /// The size its host created it with, as Steam reports it.
    pub member_limit: Option<usize>,
    /// Its owner is one of this player's Steam friends.
    pub friend: bool,
    /// What its host says about it ([`METADATA_LOBBY_KEY`]).
    pub metadata: LobbyMetadata,
}

/// The public lobbies of this game, **friends' first**, then in Steam's order (nearest first).
///
/// Filled by a worldwide `RequestLobbyList` filtered on [`GAME_LOBBY_KEY`]; dropped by
/// [`RefreshLobbies`](bevy_ensemble::RefreshLobbies), which starts a new search. Private lobbies
/// are never in it: Steam's search only returns lobbies of type `Public`.
#[derive(Resource, Clone, Debug, Default)]
pub struct SteamLobbies(pub Vec<SteamLobbySummary>);

/// A lobby search in flight: Steam's call result lands here, off the ECS.
#[derive(Resource, Clone, Default)]
struct PendingLobbySearch(Arc<std::sync::Mutex<Option<Vec<LobbyId>>>>);

/// The lobby data key naming the game a lobby belongs to ([`BevyEnsembleSteamPlugin::game`]).
pub const GAME_LOBBY_KEY: &str = "bevy_ensemble_game";
/// The lobby data key holding the host's name for listings.
pub const HOST_NAME_LOBBY_KEY: &str = "bevy_ensemble_host_name";
/// The lobby data key holding the host's [`LobbyMetadata`], as one JSON object: written and replaced
/// whole, so an entry its host took away is gone.
pub const METADATA_LOBBY_KEY: &str = "bevy_ensemble_metadata";
/// At most this many lobbies are asked of a search.
const LOBBY_SEARCH_RESULTS: u64 = 50;

fn metadata_to_json(metadata: &LobbyMetadata) -> String {
    let entries: std::collections::BTreeMap<&str, &str> = metadata.iter().collect();
    serde_json::to_string(&entries).unwrap_or_default()
}

/// Nothing, for a lobby without any and for data that is not what [`metadata_to_json`] writes.
fn metadata_from_json(json: &str) -> LobbyMetadata {
    serde_json::from_str::<std::collections::BTreeMap<String, String>>(json)
        .unwrap_or_default()
        .into_iter()
        .collect()
}

/// Order a search's lobbies for a listing: friends' first, each group in the order Steam gave.
fn friends_first(mut lobbies: Vec<SteamLobbySummary>) -> Vec<SteamLobbySummary> {
    lobbies.sort_by_key(|lobby| !lobby.friend);
    lobbies
}

/// Close this peer's messaging session with `user`.
///
/// Every packet goes out through `ISteamNetworkingMessages`, which opens a session with its
/// recipient on the first send. Sessions used to be closed with `close_p2p_session`, which is the
/// older `ISteamNetworking` API and has no hold on those: nothing was ever closed, and Steam kept
/// each session until its own idle timeout. The safe wrapper has no close for the messages
/// interface, so this is raw FFI, like [`request_lobby_data`].
pub(crate) fn close_session(user: SteamId) -> bool {
    unsafe {
        let mut identity: steamworks_sys::SteamNetworkingIdentity = std::mem::zeroed();
        steamworks_sys::SteamAPI_SteamNetworkingIdentity_Clear(&mut identity);
        steamworks_sys::SteamAPI_SteamNetworkingIdentity_SetSteamID64(&mut identity, user.raw());
        let messages = steamworks_sys::SteamAPI_SteamNetworkingMessages_SteamAPI_v002();
        steamworks_sys::SteamAPI_ISteamNetworkingMessages_CloseSessionWithUser(messages, &identity)
    }
}

#[derive(Message, Clone, Copy, Debug)]
pub struct JoinSteamLobby(pub LobbyId);

/// On a client's pending lobby, the Steam lobby it asked to join: what tells the answer to this
/// join from the answer to one given up on before it.
#[derive(Component, Clone, Copy, Debug)]
struct JoiningSteamLobby(LobbyId);

/// An invite the player accepted in Steam, until [`follow_invite`] has joined it. The last one
/// accepted counts.
#[derive(Resource, Clone, Copy, Debug, Default)]
struct AcceptedInvite(Option<LobbyId>);

#[derive(Component)]
struct PendingSteamLobbyClient;

#[derive(Message, Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct SteamReadyHandshake {
    from_host: bool,
}

impl Default for BevyEnsembleSteamPlugin {
    fn default() -> Self {
        Self {
            app_id: DEFAULT_STEAM_APP_ID,
            game: String::new(),
        }
    }
}

impl Plugin for BevyEnsembleSteamPlugin {
    fn build(&self, app: &mut App) {
        app.claim_transport("bevy_ensemble_steam");
        app.add_message::<JoinSteamLobby>()
            // A control message: never relayed by the broadcast path, and on a client only taken
            // from the host. That only restricts what a *client* accepts, so the client -> host
            // half of the handshake is unaffected.
            .register_backend_handshake_message_type::<SteamReadyHandshake>(
                "bevy_ensemble_steam/ReadyHandshake",
                MessageAuthority::HostOnly,
            )
            .init_resource::<bevy_ensemble::PublicLobbies>();
        let steam = match SteamworksPlugin::init_app(self.app_id) {
            Ok(steam) => steam,
            Err(why) => {
                start_without_steam(app, why);
                return;
            }
        };
        app.add_plugins(steam)
            .init_resource::<CurrentSteamLobby>()
            .init_resource::<AcceptedInvite>()
            .insert_resource(SteamGame(self.game.clone()))
            .add_systems(Startup, (announce_local_identity, setup_join_policy))
            .add_observer(forget_lobby)
            .add_systems(
                Update,
                (
                    search_lobbies,
                    collect_lobby_search,
                    publish_lobby_data,
                    publish_lobby_metadata,
                    create_lobby,
                    publish_lobby_visibility,
                    join_requested_lobbies,
                    react_to_events,
                    // Its leave is carried out in the same frame, so it is asked for once.
                    follow_invite
                        .after(react_to_events)
                        .before(session::leave_lobby),
                    follow_lobby_owner
                        .after(react_to_events)
                        // Leaving hands the Steam lobby to somebody else: read the owner before this
                        // peer's own leave can look like it was replaced.
                        .before(session::leave_lobby),
                ),
            )
            .add_systems(
                Update,
                (
                    send_client_handshakes,
                    send_host_handshakes,
                    promote_client_lobby_on_host_handshake,
                    promote_host_client_on_client_handshake,
                ),
            )
            // Drain messages in PreUpdate so every Update reader (core and game) sees this
            // frame's packets the same frame they arrived.
            .add_systems(
                PreUpdate,
                read_messages.in_set(bevy_ensemble::EnsembleSet::ReceivePackets),
            )
            // `bevy_ensemble`'s backend-neutral session requests, so a game does not have to name
            // this crate — or know how a Steam session is torn down — to host, list, join or leave.
            // See `session`.
            .add_systems(
                Update,
                (
                    session::refresh_lobbies,
                    session::publish_public_lobbies,
                    session::join_lobby,
                    session::leave_lobby,
                    session::close_lobby,
                ),
            )
            .add_observer(send_serialized_lobby_packet);
    }
}

/// Everything that needs the `Client` is left out; what is left answers a host or a join.
fn start_without_steam(app: &mut App, why: SteamAPIInitError) {
    error!("Steam is unavailable, so nothing can be hosted, listed or joined: {why} ({why:?})");
    app.insert_resource(SteamUnavailable(why))
        // A game may read Steam's events; there are none, but that is no reason to fail.
        .add_message::<SteamworksEvent>()
        .add_systems(Update, refuse_without_steam);
}

/// Without this a lobby asked for would stay pending for the rest of the run.
fn refuse_without_steam(
    mut commands: Commands,
    why: Res<SteamUnavailable>,
    pending: Query<Entity, With<PendingLobby>>,
    mut joins: MessageReader<bevy_ensemble::JoinLobby>,
    mut steam_joins: MessageReader<JoinSteamLobby>,
    mut join_failed: MessageWriter<LobbyJoinFailed>,
) {
    let joining = joins.read().count() + steam_joins.read().count() > 0;
    if !joining && pending.is_empty() {
        return;
    }
    for lobby in &pending {
        commands.entity(lobby).try_despawn();
    }
    join_failed.write(LobbyJoinFailed {
        reason: why.to_string(),
    });
}

fn send_message(steam_client: &Client, target: SteamId, data: &[u8], send_flags: SendFlags) {
    if let Err(e) = steam_client.networking_messages().send_message_to_user(
        NetworkingIdentity::new_steam_id(target),
        send_flags,
        data,
        0,
    ) {
        error!("Failed to send message to {:?}: {:?}", target, e);
    }
}

/// The host a client lobby talks to: the one pinned at join time, or — for a lobby entity that
/// somehow lacks the pin — whoever Steam currently names.
fn host_of(steam_client: &Client, lobby_id: LobbyId, pinned: Option<&LobbyHostSteamId>) -> SteamId {
    pinned
        .map(|host| host.0)
        .unwrap_or_else(|| steam_client.matchmaking().lobby_owner(lobby_id))
}

fn send_to_lobby(
    steam_client: &Client,
    lobby_id: &LobbySteamId,
    host: Option<&Host>,
    pinned_host: Option<&LobbyHostSteamId>,
    packet: &[u8],
    send_flags: SendFlags,
) {
    match host {
        Some(_) => {
            let local_steam_id = steam_client.user().steam_id();
            for client in steam_client.matchmaking().lobby_members(lobby_id.0) {
                if client != local_steam_id {
                    send_message(steam_client, client, packet, send_flags);
                }
            }
        }
        None => {
            let host = host_of(steam_client, lobby_id.0, pinned_host);
            send_message(steam_client, host, packet, send_flags);
        }
    }
}

fn send_serialized_lobby_packet(
    packet: On<SerializedLobbyPacket>,
    steam_client: Res<Client>,
    lobby_query: Query<(&LobbySteamId, Option<&Host>, Option<&LobbyHostSteamId>), With<Lobby>>,
    pending_lobby_query: Query<
        (&LobbySteamId, Option<&Host>, Option<&LobbyHostSteamId>),
        (With<PendingLobby>, Without<Lobby>),
    >,
    lobby_client_query: Query<&LobbyClientSteamId>,
) {
    // The only backend where `ReliableNoDelay` differs from `Reliable`, because it is the only one
    // that coalesces: bare `RELIABLE` runs Steam's Nagle timer, which holds a small message ~5 ms
    // hoping to pack it with the next. See `SendMode` for when that is worth paying and when it is
    // pure loss.
    let send_flags = match packet.send_mode {
        bevy_ensemble::SendMode::Reliable => SendFlags::RELIABLE,
        bevy_ensemble::SendMode::ReliableNoDelay => SendFlags::RELIABLE_NO_NAGLE,
        bevy_ensemble::SendMode::Unreliable => SendFlags::UNRELIABLE_NO_NAGLE,
    };

    if let Ok((lobby_id, host, pinned_host)) = lobby_query.get(packet.entity) {
        send_to_lobby(
            &steam_client,
            lobby_id,
            host,
            pinned_host,
            &packet.packet,
            send_flags,
        );
        return;
    }

    if let Ok((lobby_id, host, pinned_host)) = pending_lobby_query.get(packet.entity) {
        send_to_lobby(
            &steam_client,
            lobby_id,
            host,
            pinned_host,
            &packet.packet,
            send_flags,
        );
        return;
    }

    if let Ok(client_steam_id) = lobby_client_query.get(packet.entity) {
        send_message(&steam_client, client_steam_id.0, &packet.packet, send_flags);
        return;
    }

    error!(
        "Serialized lobby packet was triggered for unsupported entity {:?}",
        packet.entity
    );
}

/// This peer's identity is its SteamID, known from the first frame — so say so before any lobby
/// exists, rather than leaving the core to guess a placeholder when hosting starts.
fn announce_local_identity(mut commands: Commands, steam_client: Res<Client>) {
    commands.insert_resource(LocalMultiplayerPlayerId(u128::from(
        steam_client.user().steam_id().raw(),
    )));
}

/// Accept a P2P session only from a member of the lobby this peer is in; see
/// [`accept_session_request`].
///
/// The callback is Steam's, not the schedule's: it gets a clone of the client and of the shared
/// lobby cell, and nothing else.
fn setup_join_policy(steam_client: Res<Client>, current_lobby: Res<CurrentSteamLobby>) {
    info!("Setting up join policy");
    let client = Client::clone(&steam_client);
    let current_lobby = CurrentSteamLobby::clone(&current_lobby);
    steam_client
        .networking_messages()
        .session_request_callback(move |request| {
            let requester = request.remote().steam_id();
            let lobby = current_lobby.get();
            let members = lobby
                .map(|lobby| client.matchmaking().lobby_members(lobby))
                .unwrap_or_default();
            match requester {
                Some(requester) if accept_session_request(&members, requester) => {
                    let accepted = request.accept();
                    info!(
                        "Accepted a session request from lobby member {requester:?} \
                         (accept returned {accepted})"
                    );
                }
                _ => {
                    info!(
                        "Refused a session request from {requester:?}: not a member of the \
                         current lobby {lobby:?}"
                    );
                    request.reject();
                }
            }
        });
    steam_client
        .networking_messages()
        .session_failed_callback(|args| {
            info!("Session failed: {:?}", args);
        });
}

/// The Steam lobby type a [`LobbyVisibility`] is hosted as.
///
/// `Public` is Steam's `Public`: in Steam's lobby search, which is this backend's discovery
/// ([`SteamLobbies`], friends' lobbies first), and joinable from a friend's profile. `Private` is
/// Steam's `Private`: in no search, friends do not see it, and it is joined through an invite.
fn steam_lobby_type(visibility: LobbyVisibility) -> LobbyType {
    match visibility {
        LobbyVisibility::Public => LobbyType::Public,
        LobbyVisibility::Private => LobbyType::Private,
    }
}

fn create_lobby(
    steam_client: Res<Client>,
    max_lobby_players: Res<MaxLobbyPlayers>,
    lobbies: Query<Option<&LobbyVisibility>, (Added<RequestLobby>, With<Host>)>,
) {
    for visibility in lobbies.iter() {
        steam_client.matchmaking().create_lobby(
            steam_lobby_type(visibility.copied().unwrap_or_default()),
            steam_lobby_size(*max_lobby_players),
            |_| {},
        );
    }
}

/// Carry a change to the hosted lobby's [`LobbyVisibility`] to Steam.
///
/// Only the host has the component on Steam: a member is not told the lobby's type, so a member
/// promoted to host has none until the game writes `SetLobbyVisibility`, and the lobby keeps the
/// type Steam already has for it.
fn publish_lobby_visibility(
    lobbies: Query<
        (&LobbySteamId, &LobbyVisibility),
        (With<Host>, With<Lobby>, Changed<LobbyVisibility>),
    >,
) {
    for (lobby, visibility) in lobbies.iter() {
        if !set_lobby_type(lobby.0, *visibility) {
            warn!(
                "Steam refused to change lobby {:?} to {visibility:?}",
                lobby.0
            );
        }
    }
}

/// Raw FFI, like [`close_session`]: the safe wrapper has no `SetLobbyType`.
fn set_lobby_type(lobby_id: LobbyId, visibility: LobbyVisibility) -> bool {
    let lobby_type = match visibility {
        LobbyVisibility::Public => steamworks_sys::ELobbyType::k_ELobbyTypePublic,
        LobbyVisibility::Private => steamworks_sys::ELobbyType::k_ELobbyTypePrivate,
    };
    unsafe {
        let mm = steamworks_sys::SteamAPI_SteamMatchmaking_v009();
        steamworks_sys::SteamAPI_ISteamMatchmaking_SetLobbyType(mm, lobby_id.raw(), lobby_type)
    }
}

/// Start a lobby search when there is no list and none is on its way: at startup, and after
/// every [`RefreshLobbies`](bevy_ensemble::RefreshLobbies).
fn search_lobbies(
    mut commands: Commands,
    steam_client: Res<Client>,
    game: Res<SteamGame>,
    existing_list: Option<Res<SteamLobbies>>,
    pending: Option<Res<PendingLobbySearch>>,
) {
    if existing_list.is_some() || pending.is_some() {
        return;
    }
    let matchmaking = steam_client.matchmaking();
    let filter = LobbyListFilter {
        string: (!game.0.is_empty()).then(|| {
            vec![StringFilter(
                LobbyKey::new(GAME_LOBBY_KEY),
                &game.0,
                StringFilterKind::Equal,
            )]
        }),
        distance: Some(DistanceFilter::Worldwide),
        count: Some(LOBBY_SEARCH_RESULTS),
        ..Default::default()
    };
    let search = PendingLobbySearch::default();
    let answer = search.0.clone();
    matchmaking
        .set_lobby_list_filter(filter)
        .request_lobby_list(move |result| {
            let lobbies = result.unwrap_or_else(|error| {
                warn!("Steam lobby search failed: {error}");
                Vec::new()
            });
            *answer.lock().unwrap() = Some(lobbies);
        });
    commands.insert_resource(search);
}

/// Turn a finished search into [`SteamLobbies`]. Steam has the data of every lobby a search
/// returns by the time it answers, so the summaries are read at once.
fn collect_lobby_search(
    mut commands: Commands,
    steam_client: Res<Client>,
    pending: Option<Res<PendingLobbySearch>>,
) {
    let Some(pending) = pending else { return };
    let Some(found) = pending.0.lock().unwrap().take() else {
        return;
    };
    let matchmaking = steam_client.matchmaking();
    let friends = steam_client.friends();
    let lobbies = found
        .into_iter()
        .map(|lobby_id| {
            let owner = friends.get_friend(matchmaking.lobby_owner(lobby_id));
            SteamLobbySummary {
                lobby_id,
                host_name: matchmaking
                    .lobby_data(lobby_id, HOST_NAME_LOBBY_KEY)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| owner.name()),
                member_count: matchmaking.lobby_member_count(lobby_id),
                member_limit: matchmaking.lobby_member_limit(lobby_id),
                friend: owner.has_friend(FriendFlags::IMMEDIATE),
                metadata: matchmaking
                    .lobby_data(lobby_id, METADATA_LOBBY_KEY)
                    .map_or_else(LobbyMetadata::default, |json| metadata_from_json(&json)),
            }
        })
        .collect();
    commands.remove_resource::<PendingLobbySearch>();
    commands.insert_resource(SteamLobbies(friends_first(lobbies)));
}

/// A Steam lobby this peer has just started hosting.
type NewlyHosted<'w, 's> = Query<
    'w,
    's,
    &'static LobbySteamId,
    (
        With<Host>,
        With<Lobby>,
        Or<(Added<LobbySteamId>, Added<Host>)>,
    ),
>;

/// What a lobby this peer hosts says about itself, written when it starts hosting it — created,
/// or handed over by Steam when the host before left: which game it is (for the search) and
/// whose it is (for the listing).
fn publish_lobby_data(steam_client: Res<Client>, game: Res<SteamGame>, hosted: NewlyHosted) {
    for lobby in hosted.iter() {
        let matchmaking = steam_client.matchmaking();
        matchmaking.set_lobby_data(lobby.0, GAME_LOBBY_KEY, &game.0);
        matchmaking.set_lobby_data(lobby.0, HOST_NAME_LOBBY_KEY, &steam_client.friends().name());
    }
}

/// Carry this peer's [`LobbyMetadata`] to the lobby it hosts, when it starts hosting it and whenever
/// it changes.
fn publish_lobby_metadata(
    steam_client: Res<Client>,
    metadata: Res<LobbyMetadata>,
    newly_hosted: NewlyHosted,
    hosted: Query<&LobbySteamId, (With<Host>, With<Lobby>)>,
) {
    if !metadata.is_changed() && newly_hosted.is_empty() {
        return;
    }
    let matchmaking = steam_client.matchmaking();
    let json = metadata_to_json(&metadata);
    for lobby in hosted.iter() {
        // A game may write the resource every frame; Steam is told only of a change.
        if matchmaking
            .lobby_data(lobby.0, METADATA_LOBBY_KEY)
            .as_deref()
            != Some(json.as_str())
            && !matchmaking.set_lobby_data(lobby.0, METADATA_LOBBY_KEY, &json)
        {
            warn!("Steam refused the metadata of lobby {:?}", lobby.0);
        }
    }
}

fn join_requested_lobbies(
    mut commands: Commands,
    steam_client: Res<Client>,
    mut join_requests: MessageReader<JoinSteamLobby>,
    lobbies: Query<(), Or<(With<Lobby>, With<PendingLobby>)>>,
) {
    let Some(join_request) = join_requests.read().last().copied() else {
        return;
    };
    if !lobbies.is_empty() {
        warn!("Ignoring join request while a lobby is already active or pending");
        return;
    }

    commands.spawn((PendingLobby, JoiningSteamLobby(join_request.0)));
    steam_client
        .matchmaking()
        .join_lobby(join_request.0, |_| {});
}

/// Join the lobby of an [`AcceptedInvite`], leaving the one this peer hosts or is in first.
///
/// The player asked for the other lobby in Steam's own window, so this is not refused the way a
/// [`JoinSteamLobby`] is. The leave is an ordinary one ([`LeaveLobby`](bevy_ensemble::LeaveLobby)),
/// and the join waits until a whole frame has passed with no lobby, so that everything that ends
/// with a lobby has seen this one end before the next begins.
fn follow_invite(
    mut invite: ResMut<AcceptedInvite>,
    lobbies: Query<
        (Option<&LobbySteamId>, Option<&JoiningSteamLobby>),
        Or<(With<Lobby>, With<PendingLobby>)>,
    >,
    mut was_out: Local<bool>,
    mut leave: MessageWriter<bevy_ensemble::LeaveLobby>,
    mut join: MessageWriter<JoinSteamLobby>,
) {
    let out = lobbies.is_empty();
    let was_out = std::mem::replace(&mut *was_out, out);
    let Some(target) = invite.0 else {
        return;
    };
    if lobbies.iter().any(|(entered, joining)| {
        entered.is_some_and(|entered| entered.0 == target)
            || joining.is_some_and(|joining| joining.0 == target)
    }) {
        info!("already in the lobby of the invite");
        invite.0 = None;
    } else if !out {
        info!("leaving this lobby for the one of the invite");
        leave.write(bevy_ensemble::LeaveLobby);
    } else if was_out {
        invite.0 = None;
        join.write(JoinSteamLobby(target));
    }
}

/// A client-side lobby entity that has entered its Steam lobby: pending or promoted (`Has<Lobby>`).
type ClientLobbies<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static LobbySteamId,
        &'static LobbyHostSteamId,
        Has<Lobby>,
    ),
    (Or<(With<Lobby>, With<PendingLobby>)>, Without<Host>),
>;

fn react_to_events(
    mut commands: Commands,
    steam_client: Res<Client>,
    current_lobby: Res<CurrentSteamLobby>,
    mut invite: ResMut<AcceptedInvite>,
    mut events: MessageReader<SteamworksEvent>,
    mut join_failed: MessageWriter<LobbyJoinFailed>,
    host_lobby: Option<Single<Entity, (With<Lobby>, With<Host>)>>,
    pending_host_lobbies: Query<Entity, (With<RequestLobby>, With<Host>)>,
    client_lobbies: ClientLobbies,
    joining_lobbies: Query<
        (Entity, &JoiningSteamLobby),
        (With<PendingLobby>, Without<Host>, Without<LobbySteamId>),
    >,
    lobby_clients: Query<
        (
            Entity,
            &LobbyClientSteamId,
            &LobbyClientPlayerUuid,
            Option<&PendingSteamLobbyClient>,
        ),
        Or<(With<LobbyClient>, With<PendingSteamLobbyClient>)>,
    >,
    migratable: Query<(), With<HostMigratable>>,
) {
    let local_steam_id = steam_client.user().steam_id();

    for event in events.read() {
        match event {
            SteamworksEvent::CallbackResult(event) => match event {
                CallbackResult::LobbyCreated(lobby) => {
                    info!("Lobby created: {:?}", lobby);
                    if lobby.result != STEAM_RESULT_OK {
                        error!("Lobby creation failed with result: {}", lobby.result);
                        for entity in pending_host_lobbies.iter() {
                            commands.entity(entity).try_despawn();
                        }
                        join_failed.write(LobbyJoinFailed {
                            reason: format!("Steam could not create the lobby ({})", lobby.result),
                        });
                        continue;
                    }
                    let Some(entity) = pending_host_lobbies.iter().next() else {
                        // Given up on before Steam answered. Nothing here knows of it, so
                        // nothing else would leave it.
                        steam_client.matchmaking().leave_lobby(lobby.lobby);
                        continue;
                    };
                    // The identity was announced at startup; re-saying it here costs nothing and
                    // covers a game (or the core's kick path) having removed it in between.
                    let own_uuid = u128::from(local_steam_id.raw());
                    commands.insert_resource(LocalMultiplayerPlayerId(own_uuid));
                    commands.insert_resource(HostUuid(own_uuid));
                    current_lobby.set(Some(lobby.lobby));
                    commands
                        .entity(entity)
                        .remove::<(PendingLobby, RequestLobby)>()
                        .insert((Lobby, LobbySteamId(lobby.lobby), STEAM_HOST_MIGRATION));
                }
                CallbackResult::LobbyEnter(enter) => {
                    info!("Lobby entered: {:?}", enter.lobby);
                    // Only handle for client joins; host is handled by LobbyCreated.
                    let Some((entity, _)) = joining_lobbies
                        .iter()
                        .find(|(_, joining)| joining.0 == enter.lobby)
                    else {
                        // A join given up on before Steam answered: leave it, or this player
                        // stays a member of a lobby the game is not in.
                        let matchmaking = steam_client.matchmaking();
                        if current_lobby.get() != Some(enter.lobby)
                            && matchmaking.lobby_owner(enter.lobby) != local_steam_id
                        {
                            matchmaking.leave_lobby(enter.lobby);
                        }
                        continue;
                    };
                    match enter.chat_room_enter_response {
                        ChatRoomEnterResponse::Success => {
                            // Pin the host now, before the first handshake can arrive: the
                            // core takes host-only messages from `HostUuid` and nobody else,
                            // and `read_messages` decodes packets from this SteamID and nobody
                            // else.
                            let host = steam_client.matchmaking().lobby_owner(enter.lobby);
                            commands.insert_resource(LocalMultiplayerPlayerId(u128::from(
                                local_steam_id.raw(),
                            )));
                            commands.insert_resource(HostUuid(u128::from(host.raw())));
                            current_lobby.set(Some(enter.lobby));
                            commands.entity(entity).insert((
                                LobbySteamId(enter.lobby),
                                LobbyHostSteamId(host),
                                STEAM_HOST_MIGRATION,
                            ));
                        }
                        other => {
                            error!("Failed to enter lobby: {:?}", other);
                            commands.entity(entity).try_despawn();
                            join_failed.write(LobbyJoinFailed {
                                reason: format!("Steam refused the join: {other:?}"),
                            });
                        }
                    }
                }
                CallbackResult::GameLobbyJoinRequested(request) => {
                    info!("Game lobby join requested: {:?}", request.lobby_steam_id);
                    invite.0 = Some(request.lobby_steam_id);
                }
                CallbackResult::LobbyDataUpdate(data) => {
                    debug!(
                        "Lobby member count: {:?}",
                        steam_client.matchmaking().lobby_member_count(data.lobby)
                    );
                }
                CallbackResult::LobbyChatUpdate(update) => {
                    debug!("Lobby chat updated: {:?}", update);

                    match update.member_state_change {
                        ChatMemberStateChange::Left
                        | ChatMemberStateChange::Disconnected
                        | ChatMemberStateChange::Kicked
                        | ChatMemberStateChange::Banned => {
                            info!("Lobby member left: {:?}", update.user_changed);
                            if update.user_changed == local_steam_id {
                                // We are still holding a lobby entity for a lobby Steam says we
                                // are no longer in: a voluntary leave despawned it before this
                                // arrived, so this is Steam's doing.
                                let reason = match update.member_state_change {
                                    ChatMemberStateChange::Kicked
                                    | ChatMemberStateChange::Banned => LobbyLeftReason::Kicked,
                                    _ => LobbyLeftReason::HostGone,
                                };
                                if let Some(lobby) = client_lobbies
                                    .iter()
                                    .find(|(_, lobby_id, _, _)| lobby_id.0 == update.lobby)
                                {
                                    tear_down_client_lobby(
                                        &mut commands,
                                        &steam_client,
                                        lobby,
                                        reason,
                                    );
                                }
                            } else if let Some(lobby) = host_lobby.as_deref().copied() {
                                let connected = despawn_lobby_client_for_remote(
                                    &mut commands,
                                    &lobby_clients,
                                    update.user_changed,
                                );
                                // A connected seat's removal takes its participant with it. A
                                // member this host inherited and never reached has no seat to
                                // remove, but it may have a participant.
                                if !connected {
                                    let player_uuid = u128::from(update.user_changed.raw());
                                    commands.entity(lobby).trigger(move |entity| {
                                        ParticipantDeparted {
                                            entity,
                                            player_uuid,
                                        }
                                    });
                                }
                            } else if let Some(lobby) =
                                client_lobbies.iter().find(|(_, lobby_id, host, _)| {
                                    lobby_id.0 == update.lobby && host.0 == update.user_changed
                                })
                            {
                                info!("The host {:?} left the lobby", update.user_changed);
                                let (entity, lobby_id, host, promoted) = lobby;
                                if promoted
                                    && migratable.contains(entity)
                                    && !lobby_is_closed(&steam_client, lobby_id.0)
                                {
                                    // Steam is about to name a new owner, or already has, in which
                                    // case `follow_lobby_owner` follows it this frame.
                                    if steam_client.matchmaking().lobby_owner(lobby_id.0) == host.0
                                    {
                                        commands
                                            .entity(entity)
                                            .trigger(|entity| HostLost { entity });
                                    }
                                } else {
                                    tear_down_client_lobby(
                                        &mut commands,
                                        &steam_client,
                                        lobby,
                                        LobbyLeftReason::HostGone,
                                    );
                                }
                            } else if let Some((entity, _, _, _)) = client_lobbies
                                .iter()
                                .find(|(_, lobby_id, _, _)| lobby_id.0 == update.lobby)
                            {
                                // Another member. The core drops it from the roster only if no
                                // host is there to do so.
                                let player_uuid = u128::from(update.user_changed.raw());
                                commands.entity(entity).trigger(move |entity| {
                                    ParticipantDeparted {
                                        entity,
                                        player_uuid,
                                    }
                                });
                            }
                        }
                        ChatMemberStateChange::Entered => {
                            if update.user_changed != local_steam_id {
                                if let Some(lobby) = host_lobby.as_ref() {
                                    ensure_pending_lobby_client_for_remote(
                                        &mut commands,
                                        &lobby_clients,
                                        **lobby,
                                        update.user_changed,
                                    );
                                }
                            }
                        }
                    }
                }
                CallbackResult::NetworkingMessagesSessionFailed(failed) => {
                    debug!("Networking session failed: {:?}", failed);

                    let Some(remote_identity) = failed.info.identity_remote() else {
                        continue;
                    };
                    let Some(remote) = remote_identity.steam_id() else {
                        continue;
                    };

                    if host_lobby.is_some() {
                        despawn_lobby_client_for_remote(&mut commands, &lobby_clients, remote);
                    } else if let Some(lobby) = client_lobbies
                        .iter()
                        // Only a promoted lobby: while the join is still pending, a session that
                        // fails to open is retried by the handshake, not given up on.
                        .find(|(_, _, host, promoted)| *promoted && host.0 == remote)
                    {
                        let (entity, lobby_id, _, _) = lobby;
                        if migratable.contains(entity) {
                            // The next send opens a new session. While the host is still in the
                            // lobby it may answer on it, so the liveness check decides, and a
                            // pong can still take it back. A host that left is lost.
                            let still_member = steam_client
                                .matchmaking()
                                .lobby_members(lobby_id.0)
                                .contains(&remote);
                            if !still_member {
                                commands
                                    .entity(entity)
                                    .trigger(|entity| HostLost { entity });
                            }
                            continue;
                        }
                        tear_down_client_lobby(
                            &mut commands,
                            &steam_client,
                            lobby,
                            LobbyLeftReason::HostGone,
                        );
                    }
                }
                CallbackResult::PersonaStateChange(_) => {}
                CallbackResult::UserStatsReceived(_) => {}
                e => {
                    debug!("Unhandled event: {:?}", e);
                }
            },
        }
    }
}

/// Follow Steam's choice of lobby owner.
///
/// Read from `lobby_owner()` every frame. It is a read of Steam's local cache, so it costs nothing,
/// and it does not depend on the order in which Steam delivers the member-left and data-update
/// callbacks. On a client whose pinned host is no longer the owner, this peer is promoted or
/// follows the new owner. Either way the pin changes and `NewHostNamed` is triggered in the same
/// frame, with Steam's member list. A host that Steam no longer names as owner was replaced, and
/// its session ends.
fn follow_lobby_owner(
    mut commands: Commands,
    steam_client: Res<Client>,
    mut lobby_left: MessageWriter<LobbyLeft>,
    client_lobbies: Query<
        (
            Entity,
            &LobbySteamId,
            &LobbyHostSteamId,
            Option<&AwaitingHost>,
            Has<Lobby>,
        ),
        (
            Or<(With<Lobby>, With<PendingLobby>)>,
            Without<Host>,
            With<HostMigratable>,
        ),
    >,
    host_lobbies: Query<(Entity, &LobbySteamId), (With<Lobby>, With<Host>, With<HostMigratable>)>,
    lobby_clients: Query<
        (
            Entity,
            &LobbyClientSteamId,
            &LobbyClientPlayerUuid,
            Option<&PendingSteamLobbyClient>,
        ),
        Or<(With<LobbyClient>, With<PendingSteamLobbyClient>)>,
    >,
) {
    let local = steam_client.user().steam_id();
    let matchmaking = steam_client.matchmaking();

    for (entity, lobby_id, pinned, awaiting, promoted) in client_lobbies.iter() {
        let owner = matchmaking.lobby_owner(lobby_id.0);
        let change = owner_change(pinned.0, owner, local);
        if change == OwnerChange::None {
            continue;
        }
        if lobby_is_closed(&steam_client, lobby_id.0) {
            info!("the host closed the lobby; leaving rather than following {owner:?}");
            tear_down_client_lobby(
                &mut commands,
                &steam_client,
                (entity, lobby_id, pinned, promoted),
                LobbyLeftReason::HostGone,
            );
            continue;
        }
        let previous = pinned.0;
        match awaiting {
            Some(awaiting) => info!(
                "Steam named {owner:?} owner in place of {previous:?}, {:.1}s after the host was \
                 lost",
                awaiting.waited.as_secs_f64()
            ),
            None => info!("Steam named {owner:?} owner in place of {previous:?}"),
        }
        let members: Vec<SteamId> = matchmaking
            .lobby_members(lobby_id.0)
            .into_iter()
            .filter(|member| *member != previous)
            .collect();
        close_session(previous);
        if change == OwnerChange::Promote {
            // A host opens a seat for every member, as it does for each one that enters.
            commands.entity(entity).remove::<LobbyHostSteamId>();
            for member in members.iter().copied().filter(|member| *member != local) {
                ensure_pending_lobby_client_for_remote(
                    &mut commands,
                    &lobby_clients,
                    entity,
                    member,
                );
            }
        } else {
            commands.entity(entity).insert(LobbyHostSteamId(owner));
        }
        let (previous, new_host) = (u128::from(previous.raw()), u128::from(owner.raw()));
        let members: Vec<u128> = members
            .iter()
            .map(|member| u128::from(member.raw()))
            .collect();
        commands.entity(entity).trigger(move |entity| NewHostNamed {
            entity,
            previous,
            new_host,
            members: Some(members),
        });
    }

    for (entity, lobby_id) in host_lobbies.iter() {
        let owner = matchmaking.lobby_owner(lobby_id.0);
        if !replaced_as_host(owner, local) {
            continue;
        }
        warn!(
            "Steam handed the lobby this peer hosts to {owner:?}: this peer's connection to Steam \
             was lost, and the members follow the new owner; ending the session"
        );
        for (_, seat, _, _) in lobby_clients.iter() {
            close_session(seat.0);
        }
        // The seats go with the lobby, after it, so none of them is told it was kicked.
        commands.entity(entity).try_despawn();
        lobby_left.write(LobbyLeft {
            reason: LobbyLeftReason::SignallingLost,
        });
    }
}

/// Who this peer decodes packets from this frame; see [`accept_packet`].
struct PacketGate {
    role: PeerRole,
    /// The pinned host, on a client.
    owner: Option<SteamId>,
    /// The lobby's members, on a host. Read once per frame, not once per packet.
    members: Vec<SteamId>,
}

fn packet_gate(world: &mut World) -> Option<PacketGate> {
    let steam_client = world.resource::<Client>().clone();
    let mut lobbies = world.query_filtered::<
        (&LobbySteamId, Has<Host>, Option<&LobbyHostSteamId>),
        Or<(With<Lobby>, With<PendingLobby>)>,
    >();
    let (lobby_id, is_host, pinned_host) = lobbies.iter(world).next()?;
    Some(if is_host {
        PacketGate {
            role: PeerRole::Host,
            owner: None,
            members: steam_client.matchmaking().lobby_members(lobby_id.0),
        }
    } else {
        PacketGate {
            role: PeerRole::Client,
            owner: Some(host_of(&steam_client, lobby_id.0, pinned_host)),
            members: Vec::new(),
        }
    })
}

fn refuse_packet(refused: &mut u64, from: SteamId, why: &str) {
    *refused += 1;
    if *refused <= REFUSALS_LOGGED_LOUDLY {
        warn!(
            "dropped a packet from {from:?} unread: {why} ({refused} so far, later ones at \
             debug level)"
        );
    } else {
        debug!("dropped a packet from {from:?} unread: {why} ({refused} so far)");
    }
}

fn read_messages(world: &mut World, mut refused: Local<u64>) {
    const BATCH_SIZE: usize = 64;

    let gate = packet_gate(world);

    loop {
        let messages = {
            let steam_client = world.resource::<Client>();
            steam_client
                .networking_messages()
                .receive_messages_on_channel(0, BATCH_SIZE)
        };
        // Steam is polled, so this is the earliest point the bytes are known to have
        // arrived: one stamp for the whole drained batch.
        let received_at = Instant::now();

        let count = messages.len();

        for msg in &messages {
            let Some(steam_id) = msg.identity_peer().steam_id() else {
                continue;
            };
            let Some(gate) = &gate else {
                refuse_packet(&mut refused, steam_id, "this peer is not in a lobby");
                continue;
            };
            if !accept_packet(gate.role, gate.owner, &gate.members, steam_id) {
                let why = match gate.role {
                    PeerRole::Host => "not a member of the hosted lobby",
                    PeerRole::Client => "not the host this client joined",
                };
                refuse_packet(&mut refused, steam_id, why);
                continue;
            }
            if gate.role == PeerRole::Host {
                ensure_pending_lobby_client_for_remote_world(world, steam_id);
            }
            decode_ensemble_packet(
                world,
                Some(u128::from(steam_id.raw())),
                msg.data(),
                received_at,
            );
        }

        if count < BATCH_SIZE {
            break;
        }
    }
}

/// How often the ready handshake is said again.
///
/// Retried because the peer's `PendingLobby` / `PendingSteamLobbyClient` entity may not exist yet
/// when the first handshake arrives. Messages are sent reliably so loss isn't the concern — only
/// the entity-readiness race.
///
/// Sent while joining, and again while following a new host: the new host seats this peer when
/// this handshake arrives, as it does for a joiner.
const HANDSHAKE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

fn send_client_handshakes(
    steam_client: Res<Client>,
    registry: Res<bevy_ensemble::EnsembleMessageRegistry>,
    client_lobbies: Query<
        (
            &LobbySteamId,
            Option<&LobbyHostSteamId>,
            Has<Lobby>,
            Option<&AwaitingHost>,
        ),
        (Or<(With<PendingLobby>, With<Lobby>)>, Without<Host>),
    >,
    time: Res<Time>,
    mut cadence: Local<bevy_ensemble::Cadence>,
) {
    if !cadence.tick(time.delta(), HANDSHAKE_INTERVAL) {
        return;
    }

    let packet = encode_ensemble_message(&registry, &SteamReadyHandshake { from_host: false });
    for (lobby_id, pinned_host, promoted, awaiting) in client_lobbies.iter() {
        let reaching_new_host = awaiting.is_some_and(|awaiting| awaiting.successor.is_some());
        if promoted && !reaching_new_host {
            continue;
        }
        let host = host_of(&steam_client, lobby_id.0, pinned_host);
        send_message(&steam_client, host, &packet, SendFlags::RELIABLE);
    }
}

fn send_host_handshakes(
    steam_client: Res<Client>,
    registry: Res<bevy_ensemble::EnsembleMessageRegistry>,
    host_lobbies: Query<&LobbySteamId, (With<Lobby>, With<Host>)>,
    time: Res<Time>,
    mut cadence: Local<bevy_ensemble::Cadence>,
) {
    if !cadence.tick(time.delta(), HANDSHAKE_INTERVAL) {
        return;
    }

    let Some(lobby_id) = host_lobbies.iter().next() else {
        return;
    };

    let packet = encode_ensemble_message(&registry, &SteamReadyHandshake { from_host: true });
    let local_steam_id = steam_client.user().steam_id();
    for remote in steam_client.matchmaking().lobby_members(lobby_id.0) {
        if remote == local_steam_id {
            continue;
        }
        send_message(&steam_client, remote, &packet, SendFlags::RELIABLE);
    }
}

fn promote_client_lobby_on_host_handshake(
    mut commands: Commands,
    steam_client: Res<Client>,
    mut messages: MessageReader<bevy_ensemble::ReceivedEnsembleMessage<SteamReadyHandshake>>,
    pending_client_lobbies: Query<
        (Entity, &LobbySteamId, Option<&LobbyHostSteamId>),
        (With<PendingLobby>, Without<Lobby>, Without<Host>),
    >,
) {
    for message in messages.read() {
        if !message.message.from_host {
            continue;
        }

        let Some(sender) = message.sender else {
            continue;
        };

        let Some((entity, _, _)) =
            pending_client_lobbies
                .iter()
                .find(|(_, lobby_steam_id, pinned_host)| {
                    u128::from(host_of(&steam_client, lobby_steam_id.0, *pinned_host).raw())
                        == sender
                })
        else {
            continue;
        };

        commands
            .entity(entity)
            .remove::<PendingLobby>()
            .insert(Lobby);
    }
}

fn promote_host_client_on_client_handshake(
    mut commands: Commands,
    host_lobby: Option<Single<Entity, (With<Lobby>, With<Host>)>>,
    mut messages: MessageReader<bevy_ensemble::ReceivedEnsembleMessage<SteamReadyHandshake>>,
    pending_clients: Query<
        (Entity, &LobbyClientPlayerUuid, &LobbyParticipantOf),
        (With<PendingSteamLobbyClient>, With<LobbyClientSteamId>),
    >,
) {
    let Some(host_lobby) = host_lobby else {
        return;
    };

    for message in messages.read() {
        if message.message.from_host {
            continue;
        }

        let Some(sender) = message.sender else {
            continue;
        };

        let Some((entity, _, _)) =
            pending_clients
                .iter()
                .find(|(_, player_uuid, participant_of)| {
                    participant_of.0 == *host_lobby && player_uuid.0 == sender
                })
        else {
            continue;
        };

        commands
            .entity(entity)
            .remove::<PendingSteamLobbyClient>()
            .insert(LobbyClient);
    }
}

fn ensure_pending_lobby_client_for_remote_world(world: &mut World, steam_id: SteamId) {
    let remote_player_uuid = u128::from(steam_id.raw());
    let host_lobby = {
        let mut host_lobbies = world.query_filtered::<Entity, (With<Lobby>, With<Host>)>();
        host_lobbies.iter(world).next()
    };
    let Some(host_lobby) = host_lobby else {
        return;
    };

    let already_known = {
        let mut lobby_clients = world.query::<(
            Option<&LobbyClient>,
            &LobbyClientSteamId,
            &LobbyClientPlayerUuid,
            Option<&PendingSteamLobbyClient>,
        )>();
        lobby_clients
            .iter(world)
            .any(|(_, client_steam_id, player_uuid, _)| {
                client_steam_id.0 == steam_id || player_uuid.0 == remote_player_uuid
            })
    };
    if already_known {
        return;
    }

    world.commands().spawn((
        PendingSteamLobbyClient,
        LobbyParticipantOf(host_lobby),
        LobbyClientSteamId(steam_id),
        LobbyClientPlayerUuid(remote_player_uuid),
    ));
}

fn ensure_pending_lobby_client_for_remote(
    commands: &mut Commands,
    lobby_clients: &Query<
        (
            Entity,
            &LobbyClientSteamId,
            &LobbyClientPlayerUuid,
            Option<&PendingSteamLobbyClient>,
        ),
        Or<(With<LobbyClient>, With<PendingSteamLobbyClient>)>,
    >,
    host_lobby: Entity,
    remote: SteamId,
) {
    let remote_player_uuid = u128::from(remote.raw());
    let already_known = lobby_clients
        .iter()
        .any(|(_, client_steam_id, player_uuid, _)| {
            client_steam_id.0 == remote || player_uuid.0 == remote_player_uuid
        });
    if already_known {
        return;
    }

    commands.spawn((
        PendingSteamLobbyClient,
        LobbyParticipantOf(host_lobby),
        LobbyClientSteamId(remote),
        LobbyClientPlayerUuid(remote_player_uuid),
    ));
}

/// Despawn `remote`'s seat, and say whether it was a connected one: a `LobbyClient`, whose removal
/// takes its participant with it, rather than a seat still waiting for its first handshake.
fn despawn_lobby_client_for_remote(
    commands: &mut Commands,
    lobby_clients: &Query<
        (
            Entity,
            &LobbyClientSteamId,
            &LobbyClientPlayerUuid,
            Option<&PendingSteamLobbyClient>,
        ),
        Or<(With<LobbyClient>, With<PendingSteamLobbyClient>)>,
    >,
    remote: SteamId,
) -> bool {
    let Some((client_entity, _, _, pending)) = lobby_clients
        .iter()
        .find(|(_, client_steam_id, _, _)| client_steam_id.0 == remote)
    else {
        return false;
    };
    commands.entity(client_entity).try_despawn();
    pending.is_none()
}

/// Tear down a client-side lobby this peer did not choose to leave, and say why.
///
/// Sessions first, then the Steam lobby, then the entity — the same order as
/// [`session::leave_lobby`], for the same reason. A promoted lobby ends with a [`LobbyLeft`];
/// one still pending never opened, so it ends with a [`LobbyJoinFailed`] instead.
///
/// The entity goes, and the reason is written, when the command is applied: the core can end the
/// same session in the same frame (the host's `LobbyClosed` arriving with Steam's word that the
/// host left), and only whichever is applied first says so.
fn tear_down_client_lobby(
    commands: &mut Commands,
    steam_client: &Client,
    (entity, lobby_id, host, promoted): (Entity, &LobbySteamId, &LobbyHostSteamId, bool),
    reason: LobbyLeftReason,
) {
    close_session(host.0);
    steam_client.matchmaking().leave_lobby(lobby_id.0);

    commands.queue(move |world: &mut World| {
        let Ok(lobby) = world.get_entity_mut(entity) else {
            return;
        };
        lobby.despawn();
        if promoted {
            world.write_message(LobbyLeft { reason });
        } else {
            let reason = match reason {
                LobbyLeftReason::Kicked => "the host removed this player before the session opened",
                LobbyLeftReason::HostGone => "the host left before the session opened",
                _ => "the lobby closed before the session opened",
            };
            world.write_message(LobbyJoinFailed {
                reason: reason.to_owned(),
            });
        }
    });
}

/// Lobby data a host sets when it closes its lobby, so members know not to take it over.
///
/// The core tells members over P2P too, but the host closes its sessions and leaves the Steam lobby
/// one frame later, which can drop the message; Steam then hands the lobby to a member. Lobby data
/// goes through Steam's servers ahead of the host's departure, so a member that sees the host go
/// can check it first.
pub(crate) const CLOSED_LOBBY_KEY: &str = "bevy_ensemble_closed";

fn lobby_is_closed(steam_client: &Client, lobby: LobbyId) -> bool {
    steam_client
        .matchmaking()
        .lobby_data(lobby, CLOSED_LOBBY_KEY)
        .is_some()
}

/// A lobby entity is going: whoever despawned it — this crate, the core's kick path, the game —
/// the host it named is no longer this peer's host, and the session-request callback must stop
/// admitting its members.
///
/// And this peer leaves the Steam lobby, whoever despawned it. The paths in this crate leave on
/// their own, but the core's do not know Steam exists: a client the core removed — kicked, timed
/// out on pings, refused on protocol — used to stay a member of the Steam lobby, still listed to
/// everyone, still admitted by their session callbacks, and a member Steam could hand the lobby
/// to. Leaving twice is harmless.
fn forget_lobby(
    trigger: On<Remove<LobbySteamId>>,
    mut commands: Commands,
    steam_client: Res<Client>,
    current_lobby: Res<CurrentSteamLobby>,
    lobbies: Query<(&LobbySteamId, Option<&LobbyHostSteamId>)>,
) {
    if let Ok((lobby_id, host)) = lobbies.get(trigger.event_target()) {
        // The core's teardowns -- a host that never came back, a closed lobby -- leave the session
        // with the host open otherwise, until Steam times it out.
        if let Some(host) = host {
            close_session(host.0);
        }
        steam_client.matchmaking().leave_lobby(lobby_id.0);
        if current_lobby.get() == Some(lobby_id.0) {
            current_lobby.set(None);
        }
    }
    commands.remove_resource::<HostUuid>();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(raw: u64, friend: bool) -> SteamLobbySummary {
        SteamLobbySummary {
            lobby_id: LobbyId::from_raw(raw),
            host_name: String::new(),
            member_count: 1,
            member_limit: Some(16),
            friend,
            metadata: LobbyMetadata::default(),
        }
    }

    #[test]
    fn friends_lobbies_come_first_each_group_in_steams_order() {
        let listed = friends_first(vec![
            summary(1, false),
            summary(2, true),
            summary(3, false),
            summary(4, true),
        ]);
        let order: Vec<u64> = listed.iter().map(|l| l.lobby_id.raw()).collect();
        assert_eq!(order, [2, 4, 1, 3]);
    }

    #[test]
    fn metadata_survives_steams_lobby_data() {
        let metadata: LobbyMetadata = [("map", "l'arène \"2\""), ("mode", "4v4")]
            .into_iter()
            .collect();
        let json = metadata_to_json(&metadata);
        assert_eq!(metadata_from_json(&json), metadata);
        // Steam takes up to 8192 bytes, and a full one of the worst characters is under it.
        let worst = [("k", "\u{1}".repeat(LobbyMetadata::MAX_BYTES - 1))];
        assert!(metadata_to_json(&worst.into_iter().collect()).len() < 8192);
        assert!(metadata_from_json("").is_empty());
        assert!(metadata_from_json("[1]").is_empty());
    }

    #[test]
    fn a_public_lobby_is_public_on_steam_and_a_private_one_invite_only() {
        assert_eq!(steam_lobby_type(LobbyVisibility::Public), LobbyType::Public);
        assert_eq!(
            steam_lobby_type(LobbyVisibility::Private),
            LobbyType::Private
        );
    }

    #[test]
    fn a_steam_lobby_is_the_games_size_up_to_steams_limit() {
        assert_eq!(steam_lobby_size(MaxLobbyPlayers(16)), 16);
        assert_eq!(steam_lobby_size(MaxLobbyPlayers::default()), 8);
        assert_eq!(
            steam_lobby_size(MaxLobbyPlayers(10_000)),
            STEAM_MAX_LOBBY_MEMBERS
        );
        assert_eq!(
            steam_lobby_size(MaxLobbyPlayers(0)),
            STEAM_MAX_LOBBY_MEMBERS
        );
    }

    fn id(raw: u64) -> SteamId {
        SteamId::from_raw(raw)
    }

    #[test]
    fn a_session_request_from_a_non_member_is_refused() {
        assert!(!accept_session_request(&[id(1), id(2)], id(3)));
        assert!(
            !accept_session_request(&[], id(3)),
            "with no lobby there are no members, so nobody gets a session"
        );
    }

    #[test]
    fn a_session_request_from_a_member_is_accepted() {
        assert!(accept_session_request(&[id(1), id(2)], id(2)));
    }

    #[test]
    fn a_client_decodes_only_the_lobby_owner() {
        let members = [id(1), id(2), id(3)];
        assert!(accept_packet(
            PeerRole::Client,
            Some(id(1)),
            &members,
            id(1)
        ));
        assert!(
            !accept_packet(PeerRole::Client, Some(id(1)), &members, id(2)),
            "a fellow member is not the host, even though it is in the lobby"
        );
        assert!(
            !accept_packet(PeerRole::Client, None, &members, id(1)),
            "a client that does not know its host yet trusts nobody"
        );
    }

    #[test]
    fn an_unchanged_owner_is_not_a_migration() {
        assert_eq!(owner_change(id(1), id(1), id(2)), OwnerChange::None);
    }

    #[test]
    fn an_owner_of_zero_names_nobody() {
        assert_eq!(owner_change(id(1), id(0), id(2)), OwnerChange::None);
        assert!(
            !replaced_as_host(id(0), id(2)),
            "a host whose lobby Steam has no owner for is not replaced by nobody"
        );
    }

    #[test]
    fn this_peer_named_owner_promotes() {
        assert_eq!(owner_change(id(1), id(2), id(2)), OwnerChange::Promote);
    }

    #[test]
    fn another_member_named_owner_is_followed() {
        assert_eq!(
            owner_change(id(1), id(3), id(2)),
            OwnerChange::Follow(id(3))
        );
    }

    #[test]
    fn after_repinning_only_the_new_owner_is_decoded() {
        let members = [id(2), id(3)];
        let OwnerChange::Follow(new_owner) = owner_change(id(1), id(3), id(2)) else {
            panic!("another member named owner is followed");
        };
        assert!(accept_packet(
            PeerRole::Client,
            Some(new_owner),
            &members,
            id(3)
        ));
        assert!(
            !accept_packet(PeerRole::Client, Some(new_owner), &members, id(1)),
            "the old host's packets are dropped once the pin moves"
        );
    }

    #[test]
    fn a_host_steam_names_someone_else_owner_of_was_replaced() {
        assert!(replaced_as_host(id(3), id(2)));
        assert!(!replaced_as_host(id(2), id(2)));
    }

    #[test]
    fn without_steam_the_game_starts_and_a_host_or_a_join_says_why() {
        let mut app = App::new();
        app.add_plugins((bevy::time::TimePlugin, bevy_ensemble::EnsemblePlugin));
        start_without_steam(&mut app, SteamAPIInitError::NoSteamClient("no IPC".into()));
        app.add_message::<JoinSteamLobby>();
        let failures = |app: &mut App| {
            app.update();
            app.update();
            app.world_mut()
                .resource_mut::<Messages<LobbyJoinFailed>>()
                .drain()
                .map(|failed| failed.reason)
                .collect::<Vec<_>>()
        };
        assert!(failures(&mut app).is_empty());

        app.world_mut()
            .write_message(bevy_ensemble::StartHosting::private());
        let why = failures(&mut app);
        assert_eq!(why.len(), 1);
        assert!(why[0].contains("Steam"), "{why:?}");
        assert_eq!(lobbies(&mut app), 0);

        app.world_mut().write_message(bevy_ensemble::JoinLobby(7));
        assert_eq!(failures(&mut app).len(), 1);
    }

    /// The messages [`follow_invite`] writes over frames in an app with `lobby` already there,
    /// and the lobby carried off on a leave as `session::leave_lobby` does.
    fn invite_app() -> App {
        let mut app = App::new();
        app.init_resource::<AcceptedInvite>()
            .add_message::<bevy_ensemble::LeaveLobby>()
            .add_message::<JoinSteamLobby>()
            .add_systems(
                Update,
                (
                    follow_invite,
                    |mut commands: Commands,
                     mut leaves: MessageReader<bevy_ensemble::LeaveLobby>,
                     lobbies: Query<Entity, Or<(With<Lobby>, With<PendingLobby>)>>| {
                        if leaves.read().last().is_some() {
                            for lobby in &lobbies {
                                commands.entity(lobby).despawn();
                            }
                        }
                    },
                )
                    .chain(),
            );
        app.update();
        app
    }

    fn joined(app: &mut App) -> Vec<u64> {
        app.update();
        app.world_mut()
            .resource_mut::<Messages<JoinSteamLobby>>()
            .drain()
            .map(|join| join.0.raw())
            .collect()
    }

    fn lobbies(app: &mut App) -> usize {
        app.world_mut()
            .query_filtered::<(), Or<(With<Lobby>, With<PendingLobby>)>>()
            .iter(app.world())
            .count()
    }

    fn accept_invite(app: &mut App, lobby: u64) {
        app.world_mut().resource_mut::<AcceptedInvite>().0 = Some(LobbyId::from_raw(lobby));
    }

    #[test]
    fn an_invite_accepted_while_hosting_leaves_the_hosted_lobby_then_joins() {
        for hosted in [true, false] {
            let mut app = invite_app();
            let mut lobby = app.world_mut().spawn(Host);
            if hosted {
                lobby.insert((Lobby, LobbySteamId(LobbyId::from_raw(1))));
            } else {
                lobby.insert((PendingLobby, RequestLobby));
            }
            app.update();
            accept_invite(&mut app, 2);
            assert!(joined(&mut app).is_empty(), "joined while still hosting");
            assert_eq!(lobbies(&mut app), 0);
            assert!(
                joined(&mut app).is_empty(),
                "no whole frame without a lobby"
            );
            assert_eq!(joined(&mut app), [2]);
            assert!(joined(&mut app).is_empty(), "joined twice");
        }
    }

    #[test]
    fn an_invite_accepted_in_the_menu_joins_at_once() {
        let mut app = invite_app();
        accept_invite(&mut app, 2);
        assert_eq!(joined(&mut app), [2]);
    }

    #[test]
    fn an_invite_to_the_lobby_this_peer_is_in_changes_nothing() {
        let mut app = invite_app();
        app.world_mut()
            .spawn((Lobby, LobbySteamId(LobbyId::from_raw(2))));
        app.world_mut()
            .spawn((PendingLobby, JoiningSteamLobby(LobbyId::from_raw(3))));
        for target in [2, 3] {
            accept_invite(&mut app, target);
            assert!(joined(&mut app).is_empty());
            assert!(joined(&mut app).is_empty());
            assert_eq!(lobbies(&mut app), 2);
        }
    }

    #[test]
    fn a_host_decodes_only_members() {
        let members = [id(1), id(2)];
        assert!(accept_packet(PeerRole::Host, None, &members, id(2)));
        assert!(!accept_packet(PeerRole::Host, None, &members, id(3)));
        assert!(!accept_packet(PeerRole::Host, None, &[], id(1)));
    }
}
