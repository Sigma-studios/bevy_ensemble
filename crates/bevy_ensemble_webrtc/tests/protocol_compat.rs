//! The signalling protocol, against the build that shipped before host migration.
//!
//! The server is shared by games pinned to different commits, so a message has to mean the same
//! bytes to every one of them. Postcard encodes an enum as a variant index and the fields in order:
//! appending a variant changes nothing for the ones before it, and inserting one renumbers them all
//! with no error of any kind. The enums below are frozen copies of `protocol.rs` at `9f7f245`,
//! the last commit before any variant was appended. They are never edited.

use bevy_ensemble_webrtc::protocol::{
    CAPABILITY_HOST_MIGRATION, ClientMessage, LobbyInfo, ServerMessage, SignallingError, decode,
    encode,
};
use serde::{Deserialize, Serialize};

mod pre_e5 {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Serialize, Deserialize)]
    pub enum ClientMessage {
        Authenticate { display_name: String },
        CreateLobby { max_players: u32 },
        JoinLobby { lobby_id: u64 },
        JoinLobbyByCode { code: String },
        LeaveLobby,
        ListLobbies,
        Signal { receiver_uuid: u128, data: String },
        KeepAlive,
        SetDisplayName { display_name: String },
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub enum ServerMessage {
        Welcome {
            player_uuid: u128,
        },
        LobbyCreated {
            lobby_id: u64,
            code: String,
        },
        LobbyJoined {
            lobby_id: u64,
            host_uuid: u128,
            existing_members: Vec<u128>,
        },
        LobbyError {
            reason: String,
        },
        PlayerJoined {
            player_uuid: u128,
        },
        PlayerLeft {
            player_uuid: u128,
        },
        LobbyList {
            lobbies: Vec<LobbyInfo>,
        },
        Disconnected {
            reason: String,
        },
        Signal {
            sender_uuid: u128,
            data: String,
        },
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct LobbyInfo {
        pub lobby_id: u64,
        pub code: String,
        pub host_name: String,
        pub player_count: u32,
        pub max_players: u32,
    }
}

fn bytes(message: &impl Serialize) -> Vec<u8> {
    encode(message).expect("encode")
}

fn decodes_as<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> bool {
    decode::<T>(bytes).is_ok()
}

const UUID: u128 = 0x0123_4567_89ab_cdef_0123_4567_89ab_cdef;

#[test]
fn every_pre_e5_client_message_encodes_to_the_same_bytes() {
    let name = || "name".to_owned();
    let pairs: [(Vec<u8>, Vec<u8>); 9] = [
        (
            bytes(&ClientMessage::Authenticate {
                display_name: name(),
            }),
            bytes(&pre_e5::ClientMessage::Authenticate {
                display_name: name(),
            }),
        ),
        (
            bytes(&ClientMessage::CreateLobby { max_players: 7 }),
            bytes(&pre_e5::ClientMessage::CreateLobby { max_players: 7 }),
        ),
        (
            bytes(&ClientMessage::JoinLobby { lobby_id: 99 }),
            bytes(&pre_e5::ClientMessage::JoinLobby { lobby_id: 99 }),
        ),
        (
            bytes(&ClientMessage::JoinLobbyByCode { code: name() }),
            bytes(&pre_e5::ClientMessage::JoinLobbyByCode { code: name() }),
        ),
        (
            bytes(&ClientMessage::LeaveLobby),
            bytes(&pre_e5::ClientMessage::LeaveLobby),
        ),
        (
            bytes(&ClientMessage::ListLobbies),
            bytes(&pre_e5::ClientMessage::ListLobbies),
        ),
        (
            bytes(&ClientMessage::Signal {
                receiver_uuid: UUID,
                data: name(),
            }),
            bytes(&pre_e5::ClientMessage::Signal {
                receiver_uuid: UUID,
                data: name(),
            }),
        ),
        (
            bytes(&ClientMessage::KeepAlive),
            bytes(&pre_e5::ClientMessage::KeepAlive),
        ),
        (
            bytes(&ClientMessage::SetDisplayName {
                display_name: name(),
            }),
            bytes(&pre_e5::ClientMessage::SetDisplayName {
                display_name: name(),
            }),
        ),
    ];
    for (index, (now, then)) in pairs.iter().enumerate() {
        assert_eq!(now, then, "client variant {index} changed its encoding");
    }
}

#[test]
fn every_pre_e5_server_message_encodes_to_the_same_bytes() {
    let text = || "text".to_owned();
    let info = LobbyInfo {
        lobby_id: 5,
        code: text(),
        host_name: text(),
        player_count: 2,
        max_players: 8,
    };
    let old_info = pre_e5::LobbyInfo {
        lobby_id: 5,
        code: text(),
        host_name: text(),
        player_count: 2,
        max_players: 8,
    };
    let pairs: [(Vec<u8>, Vec<u8>); 9] = [
        (
            bytes(&ServerMessage::Welcome { player_uuid: UUID }),
            bytes(&pre_e5::ServerMessage::Welcome { player_uuid: UUID }),
        ),
        (
            bytes(&ServerMessage::LobbyCreated {
                lobby_id: 5,
                code: text(),
            }),
            bytes(&pre_e5::ServerMessage::LobbyCreated {
                lobby_id: 5,
                code: text(),
            }),
        ),
        (
            bytes(&ServerMessage::LobbyJoined {
                lobby_id: 5,
                host_uuid: UUID,
                existing_members: vec![UUID, 1],
            }),
            bytes(&pre_e5::ServerMessage::LobbyJoined {
                lobby_id: 5,
                host_uuid: UUID,
                existing_members: vec![UUID, 1],
            }),
        ),
        (
            bytes(&ServerMessage::LobbyError { reason: text() }),
            bytes(&pre_e5::ServerMessage::LobbyError { reason: text() }),
        ),
        (
            bytes(&ServerMessage::PlayerJoined { player_uuid: UUID }),
            bytes(&pre_e5::ServerMessage::PlayerJoined { player_uuid: UUID }),
        ),
        (
            bytes(&ServerMessage::PlayerLeft { player_uuid: UUID }),
            bytes(&pre_e5::ServerMessage::PlayerLeft { player_uuid: UUID }),
        ),
        (
            bytes(&ServerMessage::LobbyList {
                lobbies: vec![info],
            }),
            bytes(&pre_e5::ServerMessage::LobbyList {
                lobbies: vec![old_info],
            }),
        ),
        (
            bytes(&ServerMessage::Disconnected { reason: text() }),
            bytes(&pre_e5::ServerMessage::Disconnected { reason: text() }),
        ),
        (
            bytes(&ServerMessage::Signal {
                sender_uuid: UUID,
                data: text(),
            }),
            bytes(&pre_e5::ServerMessage::Signal {
                sender_uuid: UUID,
                data: text(),
            }),
        ),
    ];
    for (index, (now, then)) in pairs.iter().enumerate() {
        assert_eq!(now, then, "server variant {index} changed its encoding");
    }
}

/// What a server from before this change does with a newer client's additions: fails to decode
/// them — which it logs and skips — rather than reading them as something it knows.
#[test]
fn a_new_client_message_fails_to_decode_on_a_pre_e5_server_rather_than_misreading() {
    for message in [
        ClientMessage::DeclareCapabilities {
            capabilities: CAPABILITY_HOST_MIGRATION,
        },
        ClientMessage::CloseLobby,
        ClientMessage::DeclareGame {
            game: "a-game".into(),
        },
        ClientMessage::CreateLobbyRequest {
            request: 1,
            max_players: 8,
        },
        ClientMessage::JoinLobbyRequest {
            request: 1,
            lobby_id: 5,
        },
        ClientMessage::JoinLobbyByCodeRequest {
            request: 1,
            code: "ABCD".into(),
        },
        ClientMessage::CancelRequest { request: 1 },
        ClientMessage::Signals {
            request: 1,
            receiver_uuid: UUID,
            signals: vec!["x".into()],
        },
    ] {
        assert!(
            !decodes_as::<pre_e5::ClientMessage>(&bytes(&message)),
            "{message:?} reads as a pre-E5 message"
        );
    }
}

/// The same from the other side, for a client that was never going to be sent these anyway.
#[test]
fn a_new_server_message_fails_to_decode_on_a_pre_e5_client_rather_than_misreading() {
    for message in [
        ServerMessage::LobbyMigratable {
            lobby_id: 5,
            idle_timeout_secs: 60,
        },
        ServerMessage::HostChanged {
            lobby_id: 5,
            previous_host: UUID,
            new_host: 1,
            code: "ABCD".into(),
            members: vec![1],
        },
        ServerMessage::ServerHello {
            capabilities: CAPABILITY_HOST_MIGRATION,
        },
        ServerMessage::Refused {
            request: Some(1),
            error: SignallingError::LobbyFull,
        },
        ServerMessage::LobbyCreatedFor {
            request: 1,
            lobby_id: 5,
            code: "ABCD".into(),
        },
        ServerMessage::LobbyJoinedFor {
            request: 1,
            lobby_id: 5,
            host_uuid: UUID,
            existing_members: vec![1],
            code: "ABCD".into(),
        },
        ServerMessage::Signals {
            sender_uuid: UUID,
            signals: vec!["x".into()],
        },
    ] {
        assert!(
            !decodes_as::<pre_e5::ServerMessage>(&bytes(&message)),
            "{message:?} reads as a pre-E5 message"
        );
    }
}

/// Every typed refusal is sent to a client from before the type as the text it has always been
/// sent, which such a client may compare against.
#[test]
fn every_signalling_error_keeps_its_legacy_reason() {
    for (error, reason) in [
        (SignallingError::RateLimited, "rate limited"),
        (SignallingError::NotAuthenticated, "Not authenticated"),
        (
            SignallingError::AlreadyAuthenticated,
            "Already authenticated",
        ),
        (SignallingError::AlreadyInLobby, "Already in a lobby"),
        (SignallingError::LobbyNotFound, "Lobby not found"),
        (SignallingError::LobbyFull, "Lobby is full"),
    ] {
        assert_eq!(error.legacy_reason(), reason);
    }
}

/// The protocol at `e0bb23e`, the last commit before lobby visibility: what games pinned to it
/// speak to a server built from this one. Frozen like `pre_e5`, and never edited.
mod pre_visibility {
    use bevy_ensemble_webrtc::protocol::{LobbyInfo, SignallingError};
    use serde::{Deserialize, Serialize};

    type RequestId = u32;

    #[derive(Debug, Serialize, Deserialize)]
    pub enum ClientMessage {
        Authenticate {
            display_name: String,
        },
        CreateLobby {
            max_players: u32,
        },
        JoinLobby {
            lobby_id: u64,
        },
        JoinLobbyByCode {
            code: String,
        },
        LeaveLobby,
        ListLobbies,
        Signal {
            receiver_uuid: u128,
            data: String,
        },
        KeepAlive,
        SetDisplayName {
            display_name: String,
        },
        DeclareCapabilities {
            capabilities: u64,
        },
        CloseLobby,
        DeclareGame {
            game: String,
        },
        CreateLobbyRequest {
            request: RequestId,
            max_players: u32,
        },
        JoinLobbyRequest {
            request: RequestId,
            lobby_id: u64,
        },
        JoinLobbyByCodeRequest {
            request: RequestId,
            code: String,
        },
        CancelRequest {
            request: RequestId,
        },
        Signals {
            request: RequestId,
            receiver_uuid: u128,
            signals: Vec<String>,
        },
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub enum ServerMessage {
        Welcome {
            player_uuid: u128,
        },
        LobbyCreated {
            lobby_id: u64,
            code: String,
        },
        LobbyJoined {
            lobby_id: u64,
            host_uuid: u128,
            existing_members: Vec<u128>,
        },
        LobbyError {
            reason: String,
        },
        PlayerJoined {
            player_uuid: u128,
        },
        PlayerLeft {
            player_uuid: u128,
        },
        LobbyList {
            lobbies: Vec<LobbyInfo>,
        },
        Disconnected {
            reason: String,
        },
        Signal {
            sender_uuid: u128,
            data: String,
        },
        LobbyMigratable {
            lobby_id: u64,
            idle_timeout_secs: u32,
        },
        HostChanged {
            lobby_id: u64,
            previous_host: u128,
            new_host: u128,
            code: String,
            members: Vec<u128>,
        },
        ServerHello {
            capabilities: u64,
        },
        Refused {
            request: Option<RequestId>,
            error: SignallingError,
        },
        LobbyCreatedFor {
            request: RequestId,
            lobby_id: u64,
            code: String,
        },
        LobbyJoinedFor {
            request: RequestId,
            lobby_id: u64,
            host_uuid: u128,
            existing_members: Vec<u128>,
            code: String,
        },
        Signals {
            sender_uuid: u128,
            signals: Vec<String>,
        },
    }
}

/// Decoded by the frozen enum and encoded again, `bytes` come out unchanged: the same variant,
/// the same fields, in the same order.
fn round_trips_as<T: Serialize + for<'de> Deserialize<'de>>(bytes: &[u8]) -> bool {
    decode::<T>(bytes).is_ok_and(|old| encode(&old).as_deref() == Some(bytes))
}

/// Every message a client from `e0bb23e` can send or be sent means the same bytes to this build.
#[test]
fn every_pre_visibility_message_is_read_the_same() {
    let text = || "text".to_owned();
    for message in [
        ClientMessage::Authenticate {
            display_name: text(),
        },
        ClientMessage::CreateLobby { max_players: 7 },
        ClientMessage::JoinLobby { lobby_id: 99 },
        ClientMessage::JoinLobbyByCode { code: text() },
        ClientMessage::LeaveLobby,
        ClientMessage::ListLobbies,
        ClientMessage::Signal {
            receiver_uuid: UUID,
            data: text(),
        },
        ClientMessage::KeepAlive,
        ClientMessage::SetDisplayName {
            display_name: text(),
        },
        ClientMessage::DeclareCapabilities { capabilities: 3 },
        ClientMessage::CloseLobby,
        ClientMessage::DeclareGame { game: text() },
        ClientMessage::CreateLobbyRequest {
            request: 1,
            max_players: 8,
        },
        ClientMessage::JoinLobbyRequest {
            request: 1,
            lobby_id: 5,
        },
        ClientMessage::JoinLobbyByCodeRequest {
            request: 1,
            code: text(),
        },
        ClientMessage::CancelRequest { request: 1 },
        ClientMessage::Signals {
            request: 1,
            receiver_uuid: UUID,
            signals: vec![text()],
        },
    ] {
        assert!(
            round_trips_as::<pre_visibility::ClientMessage>(&bytes(&message)),
            "{message:?} reads differently on an e0bb23e peer"
        );
    }
    let info = || LobbyInfo {
        lobby_id: 5,
        code: text(),
        host_name: text(),
        player_count: 2,
        max_players: 8,
    };
    for message in [
        ServerMessage::Welcome { player_uuid: UUID },
        ServerMessage::LobbyCreated {
            lobby_id: 5,
            code: text(),
        },
        ServerMessage::LobbyJoined {
            lobby_id: 5,
            host_uuid: UUID,
            existing_members: vec![1],
        },
        ServerMessage::LobbyError { reason: text() },
        ServerMessage::PlayerJoined { player_uuid: UUID },
        ServerMessage::PlayerLeft { player_uuid: UUID },
        ServerMessage::LobbyList {
            lobbies: vec![info()],
        },
        ServerMessage::Disconnected { reason: text() },
        ServerMessage::Signal {
            sender_uuid: UUID,
            data: text(),
        },
        ServerMessage::LobbyMigratable {
            lobby_id: 5,
            idle_timeout_secs: 60,
        },
        ServerMessage::HostChanged {
            lobby_id: 5,
            previous_host: UUID,
            new_host: 1,
            code: text(),
            members: vec![1],
        },
        ServerMessage::ServerHello {
            capabilities: CAPABILITY_HOST_MIGRATION,
        },
        ServerMessage::Refused {
            request: Some(1),
            error: SignallingError::LobbyFull,
        },
        ServerMessage::LobbyCreatedFor {
            request: 1,
            lobby_id: 5,
            code: text(),
        },
        ServerMessage::LobbyJoinedFor {
            request: 1,
            lobby_id: 5,
            host_uuid: UUID,
            existing_members: vec![1],
            code: text(),
        },
        ServerMessage::Signals {
            sender_uuid: UUID,
            signals: vec![text()],
        },
    ] {
        assert!(
            round_trips_as::<pre_visibility::ServerMessage>(&bytes(&message)),
            "{message:?} reads differently on an e0bb23e peer"
        );
    }
}

/// Lobby visibility on a peer from `e0bb23e`: the server cannot decode the requests — and a new
/// client never sends them to it, since its hello lacks the bit — and the client cannot decode
/// `LobbyListed`, which a new server never sends it, since it never declared the bit.
#[test]
fn the_visibility_messages_fail_to_decode_on_a_pre_visibility_peer() {
    for message in [
        ClientMessage::CreateLobbyWithVisibility {
            request: 1,
            max_players: 8,
            listed: false,
        },
        ClientMessage::SetLobbyListed {
            request: 1,
            listed: false,
        },
    ] {
        assert!(
            !decodes_as::<pre_visibility::ClientMessage>(&bytes(&message)),
            "{message:?} reads as an e0bb23e message"
        );
        assert!(!decodes_as::<pre_e5::ClientMessage>(&bytes(&message)));
    }
    let listed = ServerMessage::LobbyListed {
        lobby_id: 5,
        listed: false,
    };
    assert!(!decodes_as::<pre_visibility::ServerMessage>(&bytes(
        &listed
    )));
    assert!(!decodes_as::<pre_e5::ServerMessage>(&bytes(&listed)));
    // The capability is a bit neither older build gives a meaning to.
    assert_eq!(
        bevy_ensemble_webrtc::protocol::CAPABILITY_LOBBY_VISIBILITY
            & (CAPABILITY_HOST_MIGRATION
                | bevy_ensemble_webrtc::protocol::CAPABILITY_TYPED_REQUESTS),
        0
    );
}
