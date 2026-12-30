//! Models shared by Karbo's REST and Socket.IO transports.
//! Numeric fields accept the decimal strings returned by older API versions.
//! Unrecognized chat/message type numbers are preserved, not rejected.

use serde::{
    de::{
        self, value::MapAccessDeserializer, Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor,
    },
    Deserialize, Deserializer, Serialize,
};
use serde_json::Value;
use std::{fmt, marker::PhantomData};

pub const CHAT_TYPE_PUBLIC: i64 = 0;
/// Legacy bot chats. Most current direct messages use CHAT_TYPE_PM.
pub const CHAT_TYPE_BOT: i64 = 1;
pub const CHAT_TYPE_PM: i64 = 2;
pub const CHAT_TYPE_PRIVATE: i64 = 3;

pub const NORMAL_MESSAGE: i64 = 0;
pub const JOIN_CHAT_MESSAGE: i64 = 1;
pub const LEAVE_CHAT_MESSAGE: i64 = 2;
pub const KICK_CHAT_MESSAGE: i64 = 3;
pub const CREATE_CHAT_MESSAGE: i64 = 4;
pub const USER_DELETED_MESSAGE: i64 = 5;
pub const ADMIN_DELETED_MESSAGE: i64 = 6;
pub const VOICE_CHAT_STARTED: i64 = 7;
pub const VOICE_CHAT_ENDED: i64 = 8;
pub const BACKGROUND_CHANGED: i64 = 9;
pub const INVITED_USER_TO_CHAT: i64 = 10;
pub const INVITED_BOT_TO_CHAT: i64 = 11;

// Accept both JSON numbers and strings without buffering the enclosing event.
struct Integer {
    empty_is_zero: bool,
}

impl Visitor<'_> for Integer {
    type Value = i64;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("integer or a decimal integer string")
    }
    fn visit_i64<E: de::Error>(self, n: i64) -> Result<i64, E> {
        Ok(n)
    }
    fn visit_u64<E: de::Error>(self, n: u64) -> Result<i64, E> {
        n.try_into().map_err(E::custom)
    }
    fn visit_bool<E: de::Error>(self, b: bool) -> Result<i64, E> {
        Ok(i64::from(b))
    }
    fn visit_f64<E: de::Error>(self, n: f64) -> Result<i64, E> {
        if n >= i64::MIN as f64 && n < -(i64::MIN as f64) {
            Ok(n as i64)
        } else {
            Err(E::custom("integer out of range"))
        }
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<i64, E> {
        if self.empty_is_zero && s.is_empty() {
            return Ok(0);
        }
        let s = s.trim();
        if s.is_ascii() {
            return s.parse().map_err(E::custom);
        }
        // Python int() also accepts Arabic and Persian decimal digits.
        s.chars()
            .map(|c| match c {
                '٠'..='٩' => (b'0' + (c as u32 - '٠' as u32) as u8) as char,
                '۰'..='۹' => (b'0' + (c as u32 - '۰' as u32) as u8) as char,
                _ => c,
            })
            .collect::<String>()
            .parse()
            .map_err(E::custom)
    }
    fn visit_unit<E: de::Error>(self) -> Result<i64, E> {
        if self.empty_is_zero {
            Ok(0)
        } else {
            Err(E::custom("expected integer"))
        }
    }
}

fn number<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    d.deserialize_any(Integer {
        empty_is_zero: true,
    })
}

fn opt_number<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    struct MaybeInteger;
    impl<'de> Visitor<'de> for MaybeInteger {
        type Value = Option<i64>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("integer or null")
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_any(Integer {
                empty_is_zero: false,
            })
            .map(Some)
        }
    }
    d.deserialize_option(MaybeInteger)
}

fn truthy<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Null => false,
        Value::Bool(v) => v,
        Value::Number(v) => v.as_f64() != Some(0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    })
}

fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

// For optional nested objects, Karbo ignores non-object placeholders.
// Invalid fields inside an actual object still propagate a decoding error.
struct MaybeObject<T>(Option<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for MaybeObject<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        object_opt(d).map(Self)
    }
}

fn object_opt<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    struct Object<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = Option<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("optional object")
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map)).map(Some)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
        }
    }
    d.deserialize_any(Object(PhantomData))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotInfo {
    pub bot_id: String,
    pub name: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AvatarFrame {
    pub frame_id: Option<String>,
    pub file: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct MessageReaction {
    #[serde(deserialize_with = "nullable")]
    pub reaction: String,
    #[serde(deserialize_with = "truthy")]
    pub is_sticker: bool,
    #[serde(deserialize_with = "number")]
    pub count: i64,
    #[serde(deserialize_with = "truthy")]
    pub me: bool,
}

fn reactions<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<MessageReaction>, D::Error> {
    struct Reactions;
    impl<'de> Visitor<'de> for Reactions {
        type Value = Vec<MessageReaction>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of reactions or null")
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(MaybeObject(r)) = seq.next_element::<MaybeObject<MessageReaction>>()? {
                if let Some(item) = r {
                    out.push(item)
                }
            }
            Ok(out)
        }
    }
    d.deserialize_any(Reactions)
}

fn joined() -> String {
    "joined".into()
}
fn status<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(joined))
}
// A present but null avatar is empty; it does not select the legacy URL fallback.
fn present_avatar<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    nullable(d).map(Some)
}

// Keep separate avatar keys so receiving both is not a serde duplicate-field error.
#[derive(Deserialize)]
struct Profile {
    user_id: Option<String>,
    nickname: Option<String>,
    #[serde(default, deserialize_with = "present_avatar")]
    avatar: Option<String>,
    avatar_url: Option<String>,
    #[serde(default, deserialize_with = "number")]
    role: i64,
    #[serde(default, deserialize_with = "number")]
    app_role: i64,
    panel_color: Option<String>,
    #[serde(default, deserialize_with = "number")]
    level: i64,
    nickname_color: Option<String>,
    nickname_emoji: Option<String>,
    #[serde(default, deserialize_with = "object_opt")]
    avatar_frame: Option<AvatarFrame>,
    #[serde(default, deserialize_with = "truthy")]
    is_api_bot: bool,
    #[serde(default, deserialize_with = "nullable")]
    short_info: String,
    bubble_id: Option<String>,
    member_status: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "Profile")]
pub struct User {
    pub user_id: String,
    pub nickname: String,
    pub avatar: String,
    pub short_info: String,
    pub role: i64,
    pub app_role: i64,
    pub panel_color: Option<String>,
    pub level: i64,
    pub nickname_color: Option<String>,
    pub nickname_emoji: Option<String>,
    pub avatar_frame: Option<AvatarFrame>,
    pub bubble_id: Option<String>,
}

impl TryFrom<Profile> for User {
    type Error = &'static str;
    fn try_from(p: Profile) -> Result<Self, Self::Error> {
        Ok(Self {
            user_id: p.user_id.ok_or("missing user_id")?,
            nickname: p.nickname.ok_or("missing nickname")?,
            avatar: p.avatar.or(p.avatar_url).unwrap_or_default(),
            short_info: p.short_info,
            role: p.role,
            app_role: p.app_role,
            panel_color: p.panel_color,
            level: p.level,
            nickname_color: p.nickname_color,
            nickname_emoji: p.nickname_emoji,
            avatar_frame: p.avatar_frame,
            bubble_id: p.bubble_id,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "Profile")]
pub struct Member {
    pub user_id: String,
    pub nickname: String,
    pub avatar: String,
    pub role: i64,
    pub app_role: i64,
    pub panel_color: Option<String>,
    pub level: i64,
    pub nickname_color: Option<String>,
    pub nickname_emoji: Option<String>,
    pub avatar_frame: Option<AvatarFrame>,
    pub member_status: String,
    pub is_api_bot: bool,
}

impl TryFrom<Profile> for Member {
    type Error = &'static str;
    fn try_from(p: Profile) -> Result<Self, Self::Error> {
        Ok(Self {
            user_id: p.user_id.ok_or("missing user_id")?,
            nickname: p.nickname.ok_or("missing nickname")?,
            avatar: p.avatar.or(p.avatar_url).unwrap_or_default(),
            role: p.role,
            app_role: p.app_role,
            panel_color: p.panel_color,
            level: p.level,
            nickname_color: p.nickname_color,
            nickname_emoji: p.nickname_emoji,
            avatar_frame: p.avatar_frame,
            member_status: p.member_status.unwrap_or_else(joined),
            is_api_bot: p.is_api_bot,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "Profile")]
pub struct Author {
    pub user_id: String,
    pub nickname: String,
    pub avatar: String,
    pub role: i64,
    pub app_role: i64,
    pub panel_color: Option<String>,
    pub level: i64,
    pub nickname_color: Option<String>,
    pub nickname_emoji: Option<String>,
    pub avatar_frame: Option<AvatarFrame>,
    pub is_api_bot: bool,
}

impl From<Profile> for Author {
    fn from(p: Profile) -> Self {
        Self {
            user_id: p.user_id.unwrap_or_default(),
            nickname: p.nickname.unwrap_or_else(|| "User".into()),
            avatar: p.avatar.or(p.avatar_url).unwrap_or_default(),
            role: p.role,
            app_role: p.app_role,
            panel_color: p.panel_color,
            level: p.level,
            nickname_color: p.nickname_color,
            nickname_emoji: p.nickname_emoji,
            avatar_frame: p.avatar_frame,
            is_api_bot: p.is_api_bot,
        }
    }
}

/// A decoded new_message event. Use Message::from_rest to require REST fields.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Message {
    #[serde(deserialize_with = "nullable")]
    pub message_id: String,
    #[serde(deserialize_with = "nullable")]
    pub chat_id: String,
    #[serde(deserialize_with = "nullable")]
    pub user_id: String,
    #[serde(deserialize_with = "nullable")]
    pub content: String,
    #[serde(deserialize_with = "number")]
    pub created_time: i64,
    #[serde(deserialize_with = "number")]
    pub r#type: i64,
    #[serde(deserialize_with = "number")]
    pub community_id: i64,
    #[serde(deserialize_with = "opt_number")]
    pub chat_type: Option<i64>,
    pub reply_message_id: Option<String>,
    #[serde(deserialize_with = "object_opt")]
    pub author: Option<Author>,
    pub audio: Option<String>,
    #[serde(deserialize_with = "opt_number")]
    pub audio_duration_ms: Option<i64>,
    pub waveform: Option<Vec<f64>>,
    pub video_note: Option<String>,
    #[serde(deserialize_with = "opt_number")]
    pub video_note_duration_ms: Option<i64>,
    pub sticker: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub images: Vec<String>,
    #[serde(deserialize_with = "truthy")]
    pub transparent: bool,
    pub bubble_id: Option<String>,
    #[serde(deserialize_with = "number")]
    pub bubble_version: i64,
    #[serde(deserialize_with = "reactions")]
    pub reactions: Vec<MessageReaction>,
}
impl Message {
    pub fn from_rest(value: Value) -> Result<Self, serde_json::Error> {
        for key in [
            "message_id",
            "chat_id",
            "user_id",
            "content",
            "created_time",
            "type",
        ] {
            if value.get(key).is_none() {
                return Err(serde_json::Error::missing_field(key));
            }
        }
        serde_json::from_value(value)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SentMessage {
    pub message_id: String,
    #[serde(deserialize_with = "number")]
    pub created_time: i64,
}

fn tap() -> String {
    "tap".into()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ButtonPress {
    #[serde(default, deserialize_with = "nullable")]
    pub chat_id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub message_id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub button_id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub user_id: String,
    #[serde(default, deserialize_with = "number")]
    pub community_id: i64,
    #[serde(default = "tap")]
    pub interaction: String,
    #[serde(default, deserialize_with = "opt_number")]
    pub chat_type: Option<i64>,
}

/// What `ask_chat` returns. `status` is `pending` or `already_accepted`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AskChatResult {
    #[serde(default, deserialize_with = "nullable")]
    pub status: String,
    #[serde(default, deserialize_with = "number")]
    pub community_id: i64,
    pub chat_id: Option<String>,
    pub request_id: Option<String>,
    pub message_id: Option<String>,
    pub source_chat_id: Option<String>,
    #[serde(default, deserialize_with = "object_opt")]
    pub chat: Option<Chat>,
}
impl AskChatResult {
    /// The request was sent and the user has not answered yet.
    pub fn pending(&self) -> bool {
        self.status == "pending"
    }
    /// A DM already exists: `chat_id` can be used right away.
    pub fn already_accepted(&self) -> bool {
        self.status == "already_accepted"
    }
}

/// A user answered an `ask_chat` card. When accepted, `chat_id` is the DM.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DmRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub user_id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub source_chat_id: String,
    #[serde(default, deserialize_with = "number")]
    pub community_id: i64,
    pub chat_id: Option<String>,
    #[serde(default, deserialize_with = "object_opt")]
    pub chat: Option<Chat>,
}
impl DmRequest {
    pub fn accepted(&self) -> bool {
        self.status == "accepted"
    }
    pub fn declined(&self) -> bool {
        self.status == "declined"
    }
}

#[derive(Deserialize)]
struct PreviewAuthor {
    nickname: Option<String>,
    #[serde(default, deserialize_with = "present_avatar")]
    avatar_url: Option<String>,
    avatar: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Preview {
    #[serde(deserialize_with = "nullable")]
    message_id: String,
    #[serde(deserialize_with = "number")]
    created_time: i64,
    #[serde(deserialize_with = "nullable")]
    content: String,
    #[serde(deserialize_with = "number")]
    r#type: i64,
    #[serde(deserialize_with = "nullable")]
    user_id: String,
    #[serde(deserialize_with = "truthy")]
    has_images: bool,
    audio: Option<String>,
    sticker: Option<String>,
    video_note: Option<String>,
    #[serde(deserialize_with = "object_opt")]
    author: Option<PreviewAuthor>,
    author_nickname: Option<String>,
    author_avatar: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "Preview")]
pub struct LastMessagePreview {
    pub message_id: String,
    pub created_time: i64,
    pub content: String,
    pub r#type: i64,
    pub user_id: String,
    pub has_images: bool,
    pub audio: Option<String>,
    pub sticker: Option<String>,
    pub video_note: Option<String>,
    pub author_nickname: String,
    pub author_avatar: String,
}

impl From<Preview> for LastMessagePreview {
    fn from(p: Preview) -> Self {
        let (nickname, avatar) = match p.author {
            Some(a) => (a.nickname, a.avatar_url.or(a.avatar)),
            None => (p.author_nickname, p.author_avatar),
        };
        Self {
            message_id: p.message_id,
            created_time: p.created_time,
            content: p.content,
            r#type: p.r#type,
            user_id: p.user_id,
            has_images: p.has_images,
            audio: p.audio,
            sticker: p.sticker,
            video_note: p.video_note,
            author_nickname: nickname.unwrap_or_default(),
            author_avatar: avatar.unwrap_or_default(),
        }
    }
}

fn yes() -> bool {
    true
}

// Chat alone retains a copy of the complete payload for unknown fields. Decode
// the typed view by borrowing that Value, so large unknown properties are never
// cloned. Keep the two structs in sync from one list of fields.
macro_rules! chat_fields {
    ($($(#[$attr:meta])* $name:ident:$ty:ty),*$(,)?) => {
        #[derive(Clone,Debug,Serialize,PartialEq)]
        pub struct Chat {
            $(pub $name:$ty,)*
            /// Original server object, including unprojected fields.
            pub raw:Value,
        }

        impl<'de> Deserialize<'de> for Chat {
            fn deserialize<D:Deserializer<'de>>(d:D)->Result<Self,D::Error>{
                #[derive(Deserialize)]
                struct Projection {
                    $($(#[$attr])* $name:$ty,)*
                }
                let raw=Value::deserialize(d)?;
                if !raw.is_object(){return Err(D::Error::custom("expected a chat object"))}
                let typed=Projection::deserialize(&raw).map_err(D::Error::custom)?;
                Ok(Self{$($name:typed.$name,)*raw})
            }
        }
    };
}

chat_fields! {
    #[serde(default,deserialize_with="nullable")]
    chat_id:String,
    #[serde(default,deserialize_with="number")]
    r#type:i64,
    #[serde(default,deserialize_with="nullable")]
    title:String,
    #[serde(default,deserialize_with="number")]
    community_id:i64,
    #[serde(default,deserialize_with="number")]
    chatting_type:i64,
    background:Option<String>,
    icon:Option<String>,
    #[serde(default,deserialize_with="nullable")]
    chat_description:String,
    #[serde(default,deserialize_with="nullable")]
    pinned_message:String,
    #[serde(default="yes",deserialize_with="truthy")]
    everyone_can_invite:bool,
    #[serde(default,deserialize_with="truthy")]
    voice_invite_only:bool,
    #[serde(default,deserialize_with="truthy")]
    is_voice_active:bool,
    #[serde(default,deserialize_with="truthy")]
    is_cinema_active:bool,
    #[serde(default,deserialize_with="number")]
    is_hidden:i64,
    #[serde(default,deserialize_with="number")]
    created_time:i64,
    #[serde(default,deserialize_with="nullable")]
    creator_user_id:String,
    #[serde(default,deserialize_with="nullable")]
    creator_nickname:String,
    #[serde(default,deserialize_with="nullable")]
    creator_avatar_url:String,
    #[serde(default,deserialize_with="number")]
    users_count:i64,
    #[serde(default="yes",deserialize_with="truthy")]
    is_chat_member:bool,
    #[serde(default="joined",deserialize_with="status")]
    member_status:String,
    #[serde(default,deserialize_with="truthy")]
    is_muted_chat:bool,
    last_readed_message_id:Option<String>,
    #[serde(default,deserialize_with="nullable")]
    helper_ids:Vec<String>,
    #[serde(default,deserialize_with="nullable")]
    other_user_id:String,
    #[serde(default,deserialize_with="nullable")]
    other_user_nickname:String,
    #[serde(default,deserialize_with="nullable")]
    other_user_avatar_url:String,
    #[serde(default,deserialize_with="object_opt")]
    last_message:Option<LastMessagePreview>,
}
