use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::protocol::{RequestId, ServerMessage};

/// What one connection is allowed to do, and how long it may stay silent.
///
/// The defaults are what a deployment gets from [`ServerState::new`]. They are generous for a
/// game client — one that sends twenty signalling messages a second sustained is misbehaving —
/// and tight enough that a flood costs the flooder its connection rather than everyone their
/// server.
///
/// # Two kinds of silence
///
/// A connection can be silent in two ways, and they mean different things:
///
/// - **Nothing at all** — not a frame, not a WebSocket Pong. The peer is dead, or its network is.
///   [`ping_after`](Self::ping_after) and [`idle_timeout`](Self::idle_timeout) deal with that.
/// - **No application message** — the socket answers Pings, but the game sends nothing, not even
///   `KeepAlive`. A browser and tungstenite both answer a Ping below the application, so this is
///   a client whose frame loop is frozen: a hidden browser tab, a minimised native build. It
///   might come back. [`unlist_after`](Self::unlist_after) and
///   [`app_silence_timeout`](Self::app_silence_timeout) deal with that.
///
/// The client's `KeepAlive` (every 20 s) is an application message, so a live game is never near
/// either; a hidden tab updating about once a second still sends one every ~80 s.
#[derive(Debug, Clone)]
pub struct Limits {
    /// A connection from which nothing at all arrives for this long — no message, and no Pong to
    /// the Ping sent at [`ping_after`](Self::ping_after) — is closed, and its player leaves its
    /// lobby. Any frame resets it: `KeepAlive`, any other message, or a Pong.
    ///
    /// Also what [`ServerMessage::LobbyMigratable`] announces, since it bounds how long a dead
    /// host keeps its lobby.
    pub idle_timeout: Duration,
    /// After this long with no frame from a connection, the server sends it a WebSocket Ping, so
    /// a client whose frame loop is frozen — and so is not sending `KeepAlive` — still has its
    /// socket answer and stays connected. Sent once per silence; the Pong (or anything else)
    /// starts the silence over.
    ///
    /// Not sent at all when it is not shorter than [`idle_timeout`](Self::idle_timeout), which is
    /// how a server gets the old behaviour: closed at the idle timeout, Pings or not.
    pub ping_after: Duration,
    /// A lobby whose host has sent no application message — anything but a Ping or Pong;
    /// `KeepAlive` counts — for this long is left out of [`ServerMessage::LobbyList`] until it
    /// sends one again. It stays joinable by code: a frozen host may come back.
    ///
    /// Does not touch the lobby's own `listed` flag, and nobody is told: it is a property of the
    /// listing, worked out each time a list is asked for.
    pub unlist_after: Duration,
    /// A connection that has sent no application message for this long is closed, however
    /// faithfully it answers Pings, exactly as one that hit the [`idle_timeout`](Self::idle_timeout)
    /// is. The hard cap on how long a fully frozen client can hold its lobby.
    pub app_silence_timeout: Duration,
    /// Sustained messages per second, over every kind of frame.
    pub messages_per_second: f64,
    /// How many messages may arrive at once before the sustained rate applies.
    pub message_burst: f64,
    /// Sustained rate for `CreateLobby` and `JoinLobbyByCode`, on top of the general one.
    ///
    /// A join by code is a guess at a four-letter code, and this is what makes guessing
    /// impractical; creating a lobby allocates server state, and this is what caps it.
    pub lobby_ops_per_second: f64,
    /// Burst for the lobby-operation limit. Two, so that a mistyped code retried straight away
    /// still gets a real answer.
    pub lobby_ops_burst: f64,
    /// Sustained WebRTC signals relayed per second, counted per signal rather than per frame, and
    /// instead of the general message limit rather than on top of it.
    ///
    /// Signalling has its own budget because its shape is nothing like the rest of the traffic.
    /// Everything else a client sends is a person pressing something, or a timer; signalling is
    /// the host's peer connections gathering ICE candidates, all of them at once, whenever a
    /// batch of connections opens together — seven players following a posted code, or the
    /// successor of a host migration opening a connection to every member in one frame. Charged
    /// to the general budget it was the host's own candidates that got refused, in exactly the
    /// moments that most needed them.
    ///
    /// A connection is a star around its host and each needs one offer, one answer and around
    /// ten candidates with public STUN (more with a relay, fewer on a LAN): some eighty for an
    /// eight-player lobby opening at once. The burst is several times that, and the sustained
    /// rate refills a whole lobby's worth in a couple of seconds, so an ICE restart straight after
    /// is covered too. What it still bounds is the only abuse the relay allows — a lobby member
    /// pushing data at its host, or a host at its members — to a rate nobody notices.
    pub signals_per_second: f64,
    /// Burst for the signalling limit, in signals. Also the most one frame may carry.
    pub signal_burst: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            idle_timeout: Duration::from_secs(60),
            ping_after: Duration::from_secs(45),
            unlist_after: Duration::from_secs(60),
            app_silence_timeout: Duration::from_secs(300),
            messages_per_second: 20.0,
            message_burst: 40.0,
            lobby_ops_per_second: 1.0,
            lobby_ops_burst: 2.0,
            signals_per_second: 64.0,
            signal_burst: 320.0,
        }
    }
}

pub struct ServerState {
    pub lobbies: DashMap<u64, LobbyState>,
    pub lobby_codes: DashMap<String, u64>,
    pub connections: DashMap<u128, ConnectionHandle>,
    pub limits: Limits,
}

pub struct LobbyState {
    pub lobby_id: u64,
    pub code: String,
    pub host_uuid: u128,
    pub host_name: String,
    /// Everyone in the lobby, the host included, in the order they joined.
    ///
    /// Ordered because the order decides something: when the host of a migratable lobby leaves,
    /// the member who has been in it longest takes over.
    pub members: Vec<u128>,
    pub max_players: u32,
    /// The game its host declared, and so the only game it is listed to and joinable from. Empty
    /// for a host that declared none. See [`ClientMessage::DeclareGame`].
    ///
    /// [`ClientMessage::DeclareGame`]: crate::protocol::ClientMessage::DeclareGame
    pub game: String,
    /// Whether this lobby outlives its host. Fixed at creation, from what the host declared: a
    /// host that cannot be told [`HostChanged`](ServerMessage::HostChanged) is running a build
    /// whose members cannot be told it either.
    pub host_migration: bool,
    /// Whether [`ServerMessage::LobbyList`] shows this lobby. A lobby that is not listed is
    /// joined only by its code. True unless the host asked otherwise, which is all a host older
    /// than [`CAPABILITY_LOBBY_VISIBILITY`](crate::protocol::CAPABILITY_LOBBY_VISIBILITY) can do.
    pub listed: bool,
    /// What its host says about it, shown to whoever can read it. See
    /// [`ClientMessage::SetLobbyMetadata`](crate::protocol::ClientMessage::SetLobbyMetadata).
    pub metadata: Vec<(String, String)>,
}

pub struct ConnectionHandle {
    pub display_name: String,
    pub lobby_id: Option<u64>,
    pub sender: mpsc::UnboundedSender<ServerMessage>,
    /// The `CAPABILITY_*` bits this connection declared; zero for a client older than the
    /// declaration.
    pub capabilities: u64,
    /// The game this connection declared; empty for a client older than the declaration.
    pub game: String,
    /// The request that put this connection in `lobby_id`, when it came in as a typed request.
    /// What [`ClientMessage::CancelRequest`] is checked against, so a cancel only ever takes back
    /// the lobby its own request made.
    ///
    /// [`ClientMessage::CancelRequest`]: crate::protocol::ClientMessage::CancelRequest
    pub entered_by: Option<RequestId>,
    /// When this connection last sent an application message — anything but a WebSocket Ping or
    /// Pong. What [`Limits::unlist_after`] is measured from.
    pub app_heard_at: Instant,
}

impl ConnectionHandle {
    /// Whether this connection declared `capability`, and so can decode what belongs to it.
    pub fn declares(&self, capability: u64) -> bool {
        self.capabilities & capability == capability
    }

    /// Whether this connection has gone quiet at the application level for `limits`, as of
    /// `now`: still connected, perhaps still answering Pings, but sending nothing of its own.
    pub fn app_quiet(&self, limits: &Limits, now: Instant) -> bool {
        now.saturating_duration_since(self.app_heard_at) >= limits.unlist_after
    }
}

impl Default for ServerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerState {
    pub fn new() -> Self {
        Self::with_limits(Limits::default())
    }

    pub fn with_limits(limits: Limits) -> Self {
        Self {
            lobbies: DashMap::new(),
            lobby_codes: DashMap::new(),
            connections: DashMap::new(),
            limits,
        }
    }

    /// A lobby id nothing currently uses.
    ///
    /// Random rather than sequential on purpose. Ids are handed to clients in `LobbyCreated` and
    /// accepted back in `JoinLobby`, so a counter starting at 1 made every lobby joinable by
    /// counting and the four-letter code decorative. A random `u64` cannot be enumerated.
    ///
    /// Only unused at the moment it is picked; the caller inserts through the map's entry API so
    /// a concurrent creation that lands on the same id is noticed rather than overwritten.
    pub fn next_lobby_id(&self) -> u64 {
        loop {
            let id: u64 = rand::random();
            // Zero is kept out so it can never be mistaken for "no lobby" by anything that
            // stores ids as plain integers.
            if id != 0 && !self.lobbies.contains_key(&id) {
                return id;
            }
        }
    }

    pub fn send_to(&self, player_uuid: u128, msg: ServerMessage) {
        if let Some(conn) = self.connections.get(&player_uuid) {
            let _ = conn.sender.send(msg);
        }
    }

    pub fn send_to_all_except(&self, members: &[u128], except: u128, msg: ServerMessage) {
        for &uuid in members {
            if uuid != except {
                self.send_to(uuid, msg.clone());
            }
        }
    }

    /// Whether the connection `uuid` declared `capability`. False for a connection that is gone.
    pub fn declares(&self, uuid: u128, capability: u64) -> bool {
        self.connections
            .get(&uuid)
            .is_some_and(|conn| conn.declares(capability))
    }
}
