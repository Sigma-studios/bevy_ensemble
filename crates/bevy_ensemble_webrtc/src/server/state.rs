use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::mpsc;

use crate::protocol::{RequestId, ServerMessage};

/// What one connection is allowed to do, and how long it may stay silent.
///
/// The defaults are what a deployment gets from [`ServerState::new`]. They are generous for a
/// game client — one that sends twenty signalling messages a second sustained is misbehaving —
/// and tight enough that a flood costs the flooder its connection rather than everyone their
/// server.
#[derive(Debug, Clone)]
pub struct Limits {
    /// A connection that sends nothing for this long is closed and its player leaves its lobby.
    /// `KeepAlive` counts as sending something; that is what it is for.
    pub idle_timeout: Duration,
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
}

impl ConnectionHandle {
    /// Whether this connection declared `capability`, and so can decode what belongs to it.
    pub fn declares(&self, capability: u64) -> bool {
        self.capabilities & capability == capability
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
