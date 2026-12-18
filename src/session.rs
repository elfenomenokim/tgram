//! Session over the SQLite file, with an overlay for watchers.
use grammers_session::{
    BoxFuture, Session,
    storages::{SqliteSession, SqliteSessionError},
    types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState},
};
use std::{
    collections::HashMap,
    sync::RwLock,
    time::{Duration, Instant},
};

struct Overlay {
    home_dc: Option<i32>,
    dc_options: HashMap<i32, DcOption>,
    peers: HashMap<PeerId, PeerInfo>,
    updates: UpdatesState,
}

pub struct AppSession {
    sqlite: SqliteSession,
    overlay: RwLock<Option<Overlay>>,
}

fn locked(error: &SqliteSessionError) -> bool {
    let SqliteSessionError::Sql(error) = error else {
        return false;
    };
    if matches!(
        error,
        libsql::Error::SqliteFailure(code, message)
            if matches!(*code, 5 | 6)
                || message.to_ascii_lowercase().contains("locked")
                || message.to_ascii_lowercase().contains("busy")
    ) {
        return true;
    }
    let message = error.to_string().to_ascii_lowercase();
    message.contains("locked") || message.contains("busy")
}

fn apply_update(state: &mut UpdatesState, update: UpdateState) {
    match update {
        UpdateState::All(updates) => *state = updates,
        UpdateState::Primary { pts, date, seq } => {
            state.pts = pts;
            state.date = date;
            state.seq = seq;
        }
        UpdateState::Secondary { qts } => state.qts = qts,
        UpdateState::Channel { id, pts } => {
            state.channels.retain(|c| c.id != id);
            state.channels.push(ChannelState { id, pts });
        }
    }
}

impl AppSession {
    pub fn new(sqlite: SqliteSession) -> Self {
        Self {
            sqlite,
            overlay: RwLock::new(None),
        }
    }

    pub async fn apply_server_updates(
        &self,
        state: grammers_client::tl::types::updates::State,
    ) -> Result<(), SqliteSessionError> {
        self.set_update_state(UpdateState::All(UpdatesState {
            pts: state.pts,
            qts: state.qts,
            date: state.date,
            seq: state.seq,
            channels: Vec::new(),
        }))
        .await
    }

    pub async fn start_overlay(&self) -> Result<(), SqliteSessionError> {
        if self.is_overlay()? {
            return Ok(());
        }
        let updates = self.sqlite.updates_state().await?;
        let mut slot = self
            .overlay
            .write()
            .map_err(|_| SqliteSessionError::Poisoned)?;
        if slot.is_none() {
            *slot = Some(Overlay {
                home_dc: None,
                dc_options: HashMap::new(),
                peers: HashMap::new(),
                updates,
            });
        }
        Ok(())
    }

    fn is_overlay(&self) -> Result<bool, SqliteSessionError> {
        Ok(self
            .overlay
            .read()
            .map_err(|_| SqliteSessionError::Poisoned)?
            .is_some())
    }

    async fn file_peer(&self, peer_id: PeerId) -> Result<Option<PeerInfo>, SqliteSessionError> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match self.sqlite.peer(peer_id).await {
                Ok(peer) => return Ok(peer),
                Err(error) if locked(&error) && Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(error) if locked(&error) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
    }
}

impl Session for AppSession {
    type Error = SqliteSessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        let guard = self
            .overlay
            .read()
            .map_err(|_| SqliteSessionError::Poisoned)?;
        if let Some(overlay) = guard.as_ref() {
            if let Some(dc) = overlay.home_dc {
                return Ok(dc);
            }
            drop(guard);
            return self.sqlite.home_dc_id();
        }
        drop(guard);
        self.sqlite.home_dc_id()
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        match self.is_overlay() {
            Ok(false) => self.sqlite.set_home_dc_id(dc_id),
            Ok(true) => Box::pin(async move {
                let mut guard = self
                    .overlay
                    .write()
                    .map_err(|_| SqliteSessionError::Poisoned)?;
                let overlay = guard.as_mut().ok_or(SqliteSessionError::Poisoned)?;
                overlay.home_dc = Some(dc_id);
                Ok(())
            }),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        let guard = self
            .overlay
            .read()
            .map_err(|_| SqliteSessionError::Poisoned)?;
        if let Some(overlay) = guard.as_ref() {
            if let Some(option) = overlay.dc_options.get(&dc_id) {
                return Ok(Some(option.clone()));
            }
            drop(guard);
            return self.sqlite.dc_option(dc_id);
        }
        drop(guard);
        self.sqlite.dc_option(dc_id)
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        match self.is_overlay() {
            Ok(false) => self.sqlite.set_dc_option(dc_option),
            Ok(true) => {
                let option = dc_option.clone();
                Box::pin(async move {
                    let mut guard = self
                        .overlay
                        .write()
                        .map_err(|_| SqliteSessionError::Poisoned)?;
                    let overlay = guard.as_mut().ok_or(SqliteSessionError::Poisoned)?;
                    overlay.dc_options.insert(option.id, option);
                    Ok(())
                })
            }
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    fn peer(&self, peer_id: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        match self.is_overlay() {
            Ok(false) => self.sqlite.peer(peer_id),
            Ok(true) => Box::pin(async move {
                {
                    let guard = self
                        .overlay
                        .read()
                        .map_err(|_| SqliteSessionError::Poisoned)?;
                    let overlay = guard.as_ref().ok_or(SqliteSessionError::Poisoned)?;
                    if let Some(info) = overlay.peers.get(&peer_id) {
                        return Ok(Some(info.clone()));
                    }
                    if peer_id == PeerId::self_user()
                        && let Some(info) = overlay.peers.values().find(|info| {
                            matches!(
                                info,
                                PeerInfo::User {
                                    is_self: Some(true),
                                    ..
                                }
                            )
                        })
                    {
                        return Ok(Some(info.clone()));
                    }
                }
                self.file_peer(peer_id).await
            }),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        match self.is_overlay() {
            Ok(false) => self.sqlite.cache_peer(peer),
            Ok(true) => Box::pin(async move {
                let existing = {
                    let guard = self
                        .overlay
                        .read()
                        .map_err(|_| SqliteSessionError::Poisoned)?;
                    let overlay = guard.as_ref().ok_or(SqliteSessionError::Poisoned)?;
                    overlay.peers.get(&peer.id()).cloned()
                };
                let existing = match existing {
                    Some(info) => Some(info),
                    None => self.file_peer(peer.id()).await?,
                };
                let value = match existing {
                    Some(mut old) => {
                        old.extend_info(&peer);
                        old
                    }
                    None => peer,
                };
                let key = value.id();
                let mut guard = self
                    .overlay
                    .write()
                    .map_err(|_| SqliteSessionError::Poisoned)?;
                let overlay = guard.as_mut().ok_or(SqliteSessionError::Poisoned)?;
                overlay.peers.insert(key, value);
                Ok(())
            }),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    fn cache_peers(&self, peers: Vec<PeerInfo>) -> BoxFuture<'_, Result<(), Self::Error>> {
        match self.is_overlay() {
            Ok(false) => self.sqlite.cache_peers(peers),
            Ok(true) => Box::pin(async move {
                for peer in peers {
                    self.cache_peer(peer).await?;
                }
                Ok(())
            }),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        match self.is_overlay() {
            Ok(false) => self.sqlite.updates_state(),
            Ok(true) => Box::pin(async move {
                let guard = self
                    .overlay
                    .read()
                    .map_err(|_| SqliteSessionError::Poisoned)?;
                let overlay = guard.as_ref().ok_or(SqliteSessionError::Poisoned)?;
                Ok(overlay.updates.clone())
            }),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        match self.is_overlay() {
            Ok(false) => self.sqlite.set_update_state(update),
            Ok(true) => Box::pin(async move {
                let mut guard = self
                    .overlay
                    .write()
                    .map_err(|_| SqliteSessionError::Poisoned)?;
                let overlay = guard.as_mut().ok_or(SqliteSessionError::Poisoned)?;
                apply_update(&mut overlay.updates, update);
                Ok(())
            }),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_session::SessionData;

    #[test]
    fn locked_error_is_recognized() {
        assert!(locked(&SqliteSessionError::Sql(
            libsql::Error::SqliteFailure(5, "database is locked".into())
        )));
        assert!(!locked(&SqliteSessionError::Poisoned));
    }
    fn user(id: i64, is_self: Option<bool>) -> PeerInfo {
        PeerInfo::User {
            id,
            auth: None,
            bot: Some(false),
            is_self,
        }
    }

    #[tokio::test]
    async fn overlay_writes_stay_in_memory_and_file_peer_is_found() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("account.session");
        let file = SqliteSession::open(&path).await.unwrap();
        file.set_home_dc_id(2).await.unwrap();
        file.set_update_state(UpdateState::Primary {
            pts: 5,
            date: 1,
            seq: 2,
        })
        .await
        .unwrap();
        file.cache_peer(user(7, Some(true))).await.unwrap();
        let app = AppSession::new(file);
        app.start_overlay().await.unwrap();

        app.set_home_dc_id(4).await.unwrap();
        let option = SessionData::default().dc_options[&3].clone();
        let mut option = option;
        option.auth_key = Some([7; 256]);
        app.set_dc_option(&option).await.unwrap();
        app.cache_peer(user(8, Some(false))).await.unwrap();
        app.set_update_state(UpdateState::Primary {
            pts: 9,
            date: 3,
            seq: 4,
        })
        .await
        .unwrap();

        assert_eq!(app.home_dc_id().unwrap(), 4);
        assert_eq!(app.dc_option(3).unwrap().unwrap().auth_key, Some([7; 256]));
        assert_eq!(
            app.peer(PeerId::user(8).unwrap())
                .await
                .unwrap()
                .unwrap()
                .id(),
            PeerId::user(8).unwrap()
        );
        assert!(app.peer(PeerId::user(7).unwrap()).await.unwrap().is_some());
        assert_eq!(app.updates_state().await.unwrap().pts, 9);

        drop(app);
        let reopened = SqliteSession::open(&path).await.unwrap();
        assert_eq!(reopened.home_dc_id().unwrap(), 2);
        assert!(reopened.dc_option(3).unwrap().unwrap().auth_key.is_none());
        assert!(
            reopened
                .peer(PeerId::user(8).unwrap())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(reopened.updates_state().await.unwrap().pts, 5);
    }

    #[tokio::test]
    async fn overlay_self_lookup_uses_memory_and_second_writer_can_write() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("account.session");
        let file = SqliteSession::open(&path).await.unwrap();
        let app = AppSession::new(file);
        app.start_overlay().await.unwrap();
        app.cache_peer(user(42, Some(true))).await.unwrap();
        assert_eq!(
            app.peer(PeerId::self_user()).await.unwrap().unwrap().id(),
            PeerId::user(42).unwrap()
        );

        let other = SqliteSession::open(&path).await.unwrap();
        other.set_home_dc_id(5).await.unwrap();
        assert_eq!(other.home_dc_id().unwrap(), 5);
        drop(other);
        drop(app);
        let reopened = SqliteSession::open(&path).await.unwrap();
        assert_eq!(reopened.home_dc_id().unwrap(), 5);
    }

    #[tokio::test]
    async fn server_state_replaces_stale_file_state_for_live_updates() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("account.session");
        let file = SqliteSession::open(&path).await.unwrap();
        file.set_update_state(UpdateState::Primary {
            pts: 5,
            date: 1,
            seq: 2,
        })
        .await
        .unwrap();
        let app = AppSession::new(file);
        app.start_overlay().await.unwrap();
        assert_eq!(app.updates_state().await.unwrap().pts, 5);
        app.apply_server_updates(grammers_client::tl::types::updates::State {
            pts: 40,
            qts: 41,
            date: 42,
            seq: 43,
            unread_count: 0,
        })
        .await
        .unwrap();
        let fresh = app.updates_state().await.unwrap();
        assert_eq!(
            (fresh.pts, fresh.qts, fresh.date, fresh.seq),
            (40, 41, 42, 43)
        );
        drop(app);
        let reopened = SqliteSession::open(&path).await.unwrap();
        let old = reopened.updates_state().await.unwrap();
        assert_eq!((old.pts, old.qts, old.date, old.seq), (5, 0, 1, 2));
    }
}
