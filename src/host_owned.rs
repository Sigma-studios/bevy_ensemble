//! Values the host owns and everybody has: [`HostOwnedPlugin`].

use std::any::type_name;
use std::marker::PhantomData;

use bevy::{ecs::component::Mutable, prelude::*};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    EnsembleAppExt, EnsembleSet, Host, Lobby, LobbyClient, LobbyClientMessage, LobbyMessage,
    MessageAuthority, PendingLobby, ReceivedEnsembleMessage,
};

/// Keeps the resource `T` the same on every peer of a lobby: the host's.
///
/// For what the host decides outside the simulation: the lobby's settings, the map that was
/// picked. The host writes the resource like any other, and the plugin sends it to everybody when
/// it changes and to each player who joins. Everybody reads `Res<T>`.
///
/// ```rust,ignore
/// #[derive(Resource, Clone, Default, PartialEq, Serialize, Deserialize)]
/// struct LobbySettings { friendly_fire: bool, rounds: u8 }
///
/// app.add_plugins(HostOwnedPlugin::<LobbySettings>::default());
///
/// fn set_rounds(mut settings: ResMut<LobbySettings>) {
///     settings.set_if_neq(LobbySettings { rounds: 5, ..settings.clone() });
/// }
/// ```
///
/// - Sent reliably, at the end of a frame in which the resource changed. Bevy counts any mutable
///   access as a change, so a system that writes every frame should use `set_if_neq`.
/// - A client takes the value before its `Update`, from its host only. What a client writes itself
///   changes nothing for anybody else, and the host's next value replaces it.
/// - A client has the host's value **on loan**: when it is out of the lobby, its resource is put
///   back to what it was before the host's first value. So a player's own settings survive a visit
///   to somebody else's lobby.
/// - When the lobby changes host, the new host keeps the value it has and says it from then on. A
///   game whose sessions start over with a new host resets the resource on `HostChanged`.
///
/// Every peer must have the plugin: it registers a message, which the join handshake compares.
pub struct HostOwnedPlugin<T>(PhantomData<T>);

impl<T> Default for HostOwnedPlugin<T> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<T> Plugin for HostOwnedPlugin<T>
where
    T: Resource<Mutability = Mutable> + Serialize + DeserializeOwned + Default + Clone,
{
    fn build(&self, app: &mut App) {
        app.register_control_message_type::<HostOwned<T>>(
            // One name per type, or two of these plugins would collide.
            type_name::<HostOwned<T>>(),
            MessageAuthority::HostOnly,
        )
        .init_resource::<T>()
        .insert_resource(Own::<T>(None))
        .add_systems(
            PreUpdate,
            (give_back::<T>, take::<T>)
                .chain()
                .after(EnsembleSet::ReceivePackets),
        )
        .add_systems(PostUpdate, send::<T>);
    }
}

/// The host's value, to a client.
#[derive(Message, Clone, Debug, Serialize, Deserialize)]
struct HostOwned<T>(T);

/// What this peer had before its host's first value, for when the lobby is over.
#[derive(Resource)]
struct Own<T>(Option<T>);

fn send<T: Resource + Serialize + DeserializeOwned + Clone>(
    mut commands: Commands,
    value: Res<T>,
    hosted: Query<(Entity, Ref<Host>), With<Lobby>>,
    joined: Query<Entity, Added<LobbyClient>>,
) {
    let Ok((lobby, host)) = hosted.single() else {
        return;
    };
    // `Added<Host>`: promoted, so what this peer had been told is now its own to say.
    if value.is_changed() || host.is_added() {
        let message = HostOwned(value.clone());
        commands
            .entity(lobby)
            .trigger(|entity| LobbyMessage::new(entity, message));
        return;
    }
    for client in &joined {
        let message = HostOwned(value.clone());
        commands
            .entity(client)
            .trigger(|entity| LobbyClientMessage::new(entity, message));
    }
}

fn take<T: Resource<Mutability = Mutable> + Serialize + DeserializeOwned + Clone>(
    mut messages: MessageReader<ReceivedEnsembleMessage<HostOwned<T>>>,
    visiting: Query<(), (Or<(With<Lobby>, With<PendingLobby>)>, Without<Host>)>,
    mut value: ResMut<T>,
    mut own: ResMut<Own<T>>,
) {
    let Some(heard) = messages.read().last() else {
        return;
    };
    // A host takes nobody's word for it.
    if visiting.is_empty() {
        return;
    }
    if own.0.is_none() {
        own.0 = Some(value.clone());
    }
    *value = heard.message.0.clone();
}

fn give_back<T: Resource<Mutability = Mutable> + Clone>(
    lobbies: Query<(), Or<(With<Lobby>, With<PendingLobby>)>>,
    mut value: ResMut<T>,
    mut own: ResMut<Own<T>>,
) {
    if lobbies.is_empty()
        && own.0.is_some()
        && let Some(mine) = own.0.take()
    {
        *value = mine;
    }
}
