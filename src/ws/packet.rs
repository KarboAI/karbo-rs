use super::{ButtonPress, DmRequest, Message, Result, Value, WsError};
use serde::de::{
    value::MapAccessDeserializer, DeserializeSeed, Error, MapAccess, SeqAccess, Visitor,
};
use serde::{Deserialize, Deserializer};
use std::{fmt, marker::PhantomData};

// Derived Serde structs also accept positional sequences. Socket.IO must
// deliver a dictionary for a typed event, otherwise [] could become a
// valid-looking command with default identifiers.
struct Object<T>(PhantomData<T>);
impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
    type Value = T;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Karbo JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
    }
}
impl<'de, T: Deserialize<'de>> DeserializeSeed<'de> for Object<T> {
    type Value = T;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<T, D::Error> {
        d.deserialize_map(self)
    }
}

/// JSON payloads from the Karbo Socket.IO default namespace.
#[derive(Debug, Clone)]
pub enum WsEvent {
    Message(Box<Message>),
    ButtonPressed(ButtonPress),
    DmRequest(Box<DmRequest>),
    Raw { name: String, data: Value },
}

struct Decode;
impl<'de> Visitor<'de> for Decode {
    type Value = WsEvent;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Karbo event array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<WsEvent, A::Error> {
        let name = seq
            .next_element::<String>()?
            .ok_or_else(|| A::Error::custom("missing event name"))?;
        let missing = || A::Error::custom("missing payload");
        match name.as_str() {
            "new_message" => Ok(WsEvent::Message(
                seq.next_element_seed(Object(PhantomData))?
                    .ok_or_else(missing)?,
            )),
            "button_pressed" => Ok(WsEvent::ButtonPressed(
                seq.next_element_seed(Object(PhantomData))?
                    .ok_or_else(missing)?,
            )),
            "dm_request" => Ok(WsEvent::DmRequest(
                seq.next_element_seed(Object(PhantomData))?
                    .ok_or_else(missing)?,
            )),
            "" => Err(A::Error::custom("empty name")),
            _ => {
                let mut data = seq.next_element()?.unwrap_or(Value::Null);
                if let Some(second) = seq.next_element()? {
                    let mut args = vec![data, second];
                    while let Some(arg) = seq.next_element()? {
                        args.push(arg);
                    }
                    data = Value::Array(args);
                }
                Ok(WsEvent::Raw { name, data })
            }
        }
    }
}

pub(super) fn split(frame: &str) -> Result<(Option<u64>, &str)> {
    let packet = frame
        .strip_prefix("42")
        .or_else(|| frame.strip_prefix('2'))
        .ok_or(WsError::InvalidPacket)?;
    if packet.starts_with('/') {
        return Err(WsError::Unsupported);
    }
    let digits = packet.bytes().take_while(u8::is_ascii_digit).count();
    let (id, body) = packet.split_at(digits);
    let id = if id.is_empty() {
        None
    } else {
        Some(id.parse::<u64>().map_err(|_| WsError::InvalidPacket)?)
    };
    Ok((id, body))
}

/// Offline event decoding. Accepts both a WebSocket text frame (42 prefix)
/// and a Socket.IO text event (2 prefix), including optional acknowledgement IDs.
/// Control packets are handled by the transport.
pub fn parse_packet(frame: &str) -> Result<WsEvent> {
    let (_, payload) = split(frame)?;
    decode(payload)
}

pub(super) fn decode(payload: &str) -> Result<WsEvent> {
    let mut de = serde_json::Deserializer::from_str(payload);
    let event = (&mut de)
        .deserialize_seq(Decode)
        .map_err(|_| WsError::InvalidPacket)?;
    de.end().map_err(|_| WsError::InvalidPacket)?;
    Ok(event)
}
