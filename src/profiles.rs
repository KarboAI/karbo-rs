use crate::{AvatarFrame, KarboBot, Result, User};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::OnceCell;

/// Cosmetic fields only. An entry cannot be used to authorize an action.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayProfile {
    pub user_id: String,
    pub nickname: String,
    pub avatar: String,
    pub level: i64,
    pub panel_color: Option<String>,
    pub nickname_color: Option<String>,
    pub nickname_emoji: Option<String>,
    pub avatar_frame: Option<AvatarFrame>,
    pub bubble_id: Option<String>,
}
impl From<User> for DisplayProfile {
    fn from(u: User) -> Self {
        Self {
            user_id: u.user_id,
            nickname: u.nickname,
            avatar: u.avatar,
            level: u.level,
            panel_color: u.panel_color,
            nickname_color: u.nickname_color,
            nickname_emoji: u.nickname_emoji,
            avatar_frame: u.avatar_frame,
            bubble_id: u.bubble_id,
        }
    }
}

type Key = (String, Option<i64>);
type Entry = Arc<OnceCell<(Instant, Arc<DisplayProfile>)>>;
pub(crate) struct Profiles {
    capacity: usize,
    ttl: Duration,
    entries: Mutex<HashMap<Key, Entry>>,
}
impl Profiles {
    pub fn new(capacity: usize, ttl: Duration) -> Self {
        Self {
            capacity,
            ttl,
            entries: Mutex::new(HashMap::new()),
        }
    }
    pub fn clear(&self) {
        self.entries.lock().unwrap().clear()
    }
    pub fn invalidate(&self, user: &str, community: Option<i64>) {
        self.entries
            .lock()
            .unwrap()
            .remove(&(user.to_owned(), community));
    }
    // Never hold the map's mutex across await. OnceCell releases cancelled or failed loads.
    fn entry(&self, key: Key) -> (Entry, bool) {
        let mut entries = self.entries.lock().unwrap();
        if let Some(item) = entries.get(&key) {
            if item.get().is_none_or(|(time, _)| time.elapsed() < self.ttl) {
                return (item.clone(), true);
            }
            entries.remove(&key);
        }
        let entry = Arc::new(OnceCell::new());
        if entries.len() >= self.capacity {
            let oldest = entries
                .iter()
                .filter_map(|(k, e)| match e.get() {
                    Some((t, _)) => Some((k, Some(*t))),
                    None if Arc::strong_count(e) == 1 => Some((k, None)),
                    _ => None,
                })
                .min_by_key(|(_, t)| *t)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                entries.remove(&k);
            }
        }
        if entries.len() < self.capacity {
            entries.insert(key, entry.clone());
        }
        (entry, false)
    }
    pub async fn load(
        &self,
        bot: &KarboBot,
        user: &str,
        community: Option<i64>,
    ) -> Result<Arc<DisplayProfile>> {
        bot.ensure_open()?;
        let (entry, existing) = self.entry((user.to_owned(), community));
        let mut loaded = false;
        let (_, v) = entry
            .get_or_try_init(|| async {
                loaded = true;
                let info = match community {
                    Some(id) => bot.get_user_in_community(user, id).await?,
                    None => bot.get_user(user).await?,
                };
                Ok::<_, crate::KarboError>((Instant::now(), Arc::new(DisplayProfile::from(info))))
            })
            .await?;
        if existing && !loaded {
            bot.profile_hit();
        }
        Ok(v.clone())
    }
}
