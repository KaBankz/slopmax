//! The API's `_tag`ged unions, read without serde's buffered path.
//!
//! `#[serde(tag = "_tag")]` reads an object into serde's private `Content`
//! before it knows the variant, then decodes the variant's fields from
//! that, so every type inside a tagged union gets a second decoder, a large
//! one for `Event::Status`'s whole report. [`tagged!`] keeps that
//! attribute for writing, where it costs little, and reads in two passes
//! over the object's text instead: one for the `_tag`, then the variant's
//! fields through the same `serde_json` decoder every other type is read
//! with. The wire format is unchanged.
//!
//! The text is the object read into a [`Raw`] and written back compactly,
//! not the original bytes: those would need `serde_json`'s `raw_value`
//! feature, which, once on, is on for every crate in the build and changes
//! how the proxy reads clients' JSON (an object whose first key is that
//! feature's private marker reads as something else). A [`Raw`] keeps every
//! key as it came, a doubled one too, and integers whole. A float is read
//! twice, and `serde_json`'s quick float reading may land a step off the
//! written value each time: measured over 20 million values in [0, 100),
//! within one step of what the daemon wrote, as a single reading is, but a
//! tiny value can end two steps off. The CLI and TUI only show these.

use std::fmt;

use serde::de::{
    self, DeserializeSeed, Deserializer, EnumAccess, IgnoredAny, MapAccess, VariantAccess, Visitor,
};

/// A `_tag`ged union: the enum, written with `#[serde(tag = "_tag")]`, and
/// a `Deserialize` that reads the same JSON through [`decode`]. Lead with
/// `deny_unknown_fields;` to refuse keys a variant does not know.
macro_rules! tagged {
    (deny_unknown_fields; $($enum:tt)*) => {
        $crate::tagged::tagged!(@ [, deny_unknown_fields] [#[serde(deny_unknown_fields)]] $($enum)*);
    };
    (@ [$($strict:tt)*] [$($mirror:tt)*]
        $(#[$attr:meta])*
        $vis:vis enum $name:ident { $($body:tt)* }
    ) => {
        $(#[$attr])*
        #[derive(::serde::Serialize)]
        #[serde(tag = "_tag" $($strict)*)]
        $vis enum $name { $($body)* }

        const _: () = {
            type Remote = $name;

            /// The same variants, externally tagged, which serde reads
            /// without buffering; `Remote` is the enum they build.
            #[allow(dead_code)]
            #[derive(::serde::Deserialize)]
            #[serde(remote = "Remote")]
            $($mirror)*
            enum Mirror { $($body)* }

            impl<'de> ::serde::Deserialize<'de> for $name {
                fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    $crate::tagged::decode(d, stringify!($name), |v| Mirror::deserialize(v))
                }
            }
        };
    };
    ($($enum:tt)*) => {
        $crate::tagged::tagged!(@ [] [] $($enum)*);
    };
}
pub(crate) use tagged;

/// Reads a `_tag`ged object: its text, then its `_tag`, then the variant
/// that names, through `variant`.
pub(crate) fn decode<'de, D, T>(
    d: D,
    name: &'static str,
    variant: impl FnOnce(Tagged<'_>) -> serde_json::Result<T>,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
{
    let object = d.deserialize_map(Object(name))?;
    let json = &serde_json::to_vec(&object).map_err(<D::Error as de::Error>::custom)?;
    read_all(json, |de| de.deserialize_map(FindTag(name)))
        .and_then(|tag| variant(Tagged { tag: &tag, json }))
        .map_err(|e| <D::Error as de::Error>::custom(bare(&e)))
}

/// A tagged union's object, buffered: its keys and values in their order,
/// a key given twice kept twice, so the variant's own reading refuses a
/// doubled field (and [`FindTag`] a doubled `_tag`) as serde's did. One
/// buffering serves every union.
struct Object(&'static str);

impl<'de> Visitor<'de> for Object {
    type Value = Raw;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "internally tagged enum {}", self.0)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Raw, A::Error> {
        RawVisitor.visit_map(map)
    }
}

/// JSON as it was read, to be written back: like a `Value`, but a map is
/// its entries in order, doubled keys and all.
enum Raw {
    Null,
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(String),
    Seq(Vec<Raw>),
    Map(Vec<(String, Raw)>),
}

impl<'de> serde::Deserialize<'de> for Raw {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Raw, D::Error> {
        d.deserialize_any(RawVisitor)
    }
}

struct RawVisitor;

impl<'de> Visitor<'de> for RawVisitor {
    type Value = Raw;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_unit<E>(self) -> Result<Raw, E> {
        Ok(Raw::Null)
    }

    fn visit_none<E>(self) -> Result<Raw, E> {
        Ok(Raw::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Raw, D::Error> {
        serde::Deserialize::deserialize(d)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Raw, E> {
        Ok(Raw::Bool(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Raw, E> {
        Ok(Raw::U64(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Raw, E> {
        Ok(Raw::I64(v))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Raw, E> {
        Ok(Raw::F64(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<Raw, E> {
        Ok(Raw::Str(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Raw, E> {
        Ok(Raw::Str(v))
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Raw, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Raw::Seq(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Raw, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry()? {
            entries.push(entry);
        }
        Ok(Raw::Map(entries))
    }
}

impl serde::Serialize for Raw {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Raw::Null => s.serialize_unit(),
            Raw::Bool(v) => s.serialize_bool(*v),
            Raw::U64(v) => s.serialize_u64(*v),
            Raw::I64(v) => s.serialize_i64(*v),
            Raw::F64(v) => s.serialize_f64(*v),
            Raw::Str(v) => s.serialize_str(v),
            Raw::Seq(items) => s.collect_seq(items),
            Raw::Map(entries) => s.collect_map(entries.iter().map(|(k, v)| (k, v))),
        }
    }
}

/// Reads `json` to its end with one decoder.
fn read_all<'a, T>(
    json: &'a [u8],
    f: impl FnOnce(
        &mut serde_json::Deserializer<serde_json::de::SliceRead<'a>>,
    ) -> serde_json::Result<T>,
) -> serde_json::Result<T> {
    let mut de = serde_json::Deserializer::from_slice(json);
    let value = f(&mut de)?;
    de.end()?;
    Ok(value)
}

/// The message without the position within the object, which the outer
/// decoder adds again, as it would for any other field.
fn bare(error: &serde_json::Error) -> String {
    let text = error.to_string();
    let at = format!(" at line {} column {}", error.line(), error.column());
    match text.strip_suffix(&at) {
        Some(bare) if error.line() > 0 => bare.to_owned(),
        _ => text,
    }
}

/// The `_tag` of an object, read past everything else.
struct FindTag(&'static str);

impl<'de> Visitor<'de> for FindTag {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "internally tagged enum {}", self.0)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<String, A::Error> {
        let mut tag = None;
        while let Some(is_tag) = map.next_key_seed(IsTag)? {
            if !is_tag {
                map.next_value::<IgnoredAny>()?;
            } else if tag.is_some() {
                return Err(de::Error::duplicate_field("_tag"));
            } else {
                tag = Some(map.next_value()?);
            }
        }
        tag.ok_or_else(|| de::Error::missing_field("_tag"))
    }
}

/// Whether a key is `_tag`.
struct IsTag;

impl<'de> DeserializeSeed<'de> for IsTag {
    type Value = bool;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
        d.deserialize_str(self)
    }
}

impl Visitor<'_> for IsTag {
    type Value = bool;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a key")
    }

    fn visit_str<E>(self, key: &str) -> Result<bool, E> {
        Ok(key == "_tag")
    }
}

/// A tagged object as an externally tagged enum: the variant its `_tag`
/// names, holding the object's other keys.
pub(crate) struct Tagged<'a> {
    tag: &'a str,
    json: &'a [u8],
}

impl<'de> Deserializer<'de> for Tagged<'de> {
    type Error = serde_json::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> serde_json::Result<V::Value> {
        visitor.visit_enum(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> EnumAccess<'de> for Tagged<'de> {
    type Error = serde_json::Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> serde_json::Result<(V::Value, Self)> {
        let tag = de::value::StrDeserializer::new(self.tag);
        Ok((seed.deserialize(tag)?, self))
    }
}

impl<'de> VariantAccess<'de> for Tagged<'de> {
    type Error = serde_json::Error;

    /// Keys besides the `_tag` are ignored, as serde's own reading does.
    fn unit_variant(self) -> serde_json::Result<()> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> serde_json::Result<T::Value> {
        read_all(self.json, |de| seed.deserialize(Fields(de)))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> serde_json::Result<V::Value> {
        read_all(self.json, |de| Fields(de).deserialize_any(visitor))
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> serde_json::Result<V::Value> {
        read_all(self.json, |de| Fields(de).deserialize_any(visitor))
    }
}

/// The object's keys but its `_tag`, read with the decoder every other type
/// is.
struct Fields<'a, 'de>(&'a mut serde_json::Deserializer<serde_json::de::SliceRead<'de>>);

impl<'de> Deserializer<'de> for Fields<'_, 'de> {
    type Error = serde_json::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> serde_json::Result<V::Value> {
        self.0.deserialize_map(SkipTag(visitor))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

struct SkipTag<V>(V);

impl<'de, V: Visitor<'de>> Visitor<'de> for SkipTag<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.expecting(f)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        self.0.visit_map(SkipTagMap(map))
    }
}

struct SkipTagMap<A>(A);

impl<'de, A: MapAccess<'de>> MapAccess<'de> for SkipTagMap<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        let mut seed = seed;
        loop {
            match self.0.next_key_seed(OrTag(seed))? {
                None => return Ok(None),
                Some(Key::Field(key)) => return Ok(Some(key)),
                Some(Key::Tag(again)) => {
                    self.0.next_value::<IgnoredAny>()?;
                    seed = again;
                }
            }
        }
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, A::Error> {
        self.0.next_value_seed(seed)
    }
}

/// A key: the `_tag`, handing the seed back for the next, or a field.
enum Key<K, F> {
    Tag(K),
    Field(F),
}

struct OrTag<K>(K);

impl<'de, K: DeserializeSeed<'de>> DeserializeSeed<'de> for OrTag<K> {
    type Value = Key<K, K::Value>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de, K: DeserializeSeed<'de>> Visitor<'de> for OrTag<K> {
    type Value = Key<K, K::Value>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a key")
    }

    fn visit_str<E: de::Error>(self, key: &str) -> Result<Self::Value, E> {
        if key == "_tag" {
            return Ok(Key::Tag(self.0));
        }
        let key = de::value::StrDeserializer::<E>::new(key);
        self.0.deserialize(key).map(Key::Field)
    }
}

#[cfg(test)]
mod tests {
    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use crate::ApiError;
    use crate::events::{Event, LoginEvent};
    use crate::ledger::RequestPage;
    use crate::report::{Condition, Note, Report};
    use crate::requests::{AddAccount, ImportOutcome};

    fn fixture(name: &str) -> Value {
        let path = format!(
            "{}/../../contract/fixtures/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).expect(&path);
        serde_json::from_str::<Value>(&text).unwrap()["body"].take()
    }

    /// Read from text, as the client reads, and written back the same.
    fn round_trip<T: Serialize + DeserializeOwned>(wire: &Value) -> T {
        let read: T = serde_json::from_str(&wire.to_string()).unwrap();
        assert_eq!(&serde_json::to_value(&read).unwrap(), wire);
        read
    }

    #[test]
    fn the_contract_fixtures_read_back_as_they_were_written() {
        round_trip::<Vec<Event>>(&fixture("events.watch.ok"));
        round_trip::<Report>(&fixture("system.status.ok"));
        round_trip::<RequestPage>(&fixture("usage.requests.ok"));
        round_trip::<ApiError>(&fixture("accounts.check.notFound"));
        round_trip::<ApiError>(&fixture("system.status.unauthorized"));
    }

    #[test]
    fn every_shape_of_variant_reads() {
        let account = fixture("system.status.ok")["accounts"][0].take();
        round_trip::<LoginEvent>(&json!({ "_tag": "Done", "account": account, "isNew": true }));
        round_trip::<ImportOutcome>(&json!({
            "_tag": "Saved", "source": "claude-code", "origin": "~/.claude", "account": account, "isNew": false
        }));
        round_trip::<Event>(&json!({ "_tag": "Ping" }));
        round_trip::<Condition>(&json!({ "_tag": "Disabled" }));
        round_trip::<Condition>(&json!({ "_tag": "Throttled" }));
        round_trip::<Note>(&json!({ "_tag": "Served", "requests": 3, "tokens": 40 }));
        round_trip::<AddAccount>(&json!({
            "_tag": "Endpoint", "url": "http://localhost:1234/v1", "dialect": "chat", "models": []
        }));
    }

    #[test]
    fn the_tag_may_come_anywhere_and_other_keys_beside_a_unit_are_ignored() {
        let read: Event = serde_json::from_str(r#"{"version":"1.0","_tag":"Hello"}"#).unwrap();
        assert_eq!(
            read,
            Event::Hello {
                version: "1.0".into()
            }
        );
        let read: Condition = serde_json::from_str(r#"{"until":1,"_tag":"Ready"}"#).unwrap();
        assert_eq!(read, Condition::Ready);
        let escaped: Event =
            serde_json::from_str(r#"{"\u005ftag":"Hello","vers\u0069on":"1.0"}"#).unwrap();
        assert_eq!(
            escaped,
            Event::Hello {
                version: "1.0".into()
            }
        );
    }

    #[test]
    fn a_missing_doubled_or_unknown_tag_is_refused() {
        let error = |text: &str| serde_json::from_str::<Event>(text).unwrap_err().to_string();
        assert!(error(r#"{"version":"1.0"}"#).starts_with("missing field `_tag`"));
        assert!(error(r#"{"_tag":"Hello","_tag":"Ping"}"#).starts_with("duplicate field `_tag`"));
        assert!(error(r#"{"_tag":"Nope"}"#).starts_with("unknown variant `Nope`, expected one of"));
        assert!(error(r#""Hello""#).contains("expected internally tagged enum Event"));
        assert!(error(r#"{"_tag":"Hello"}"#).starts_with("missing field `version`"));
        // At the top, no position, as serde's buffered reading gave none;
        // within a document, one: the outer decoder's.
        assert_eq!(
            error(r#"{"_tag":"Hello","version":1}"#),
            "invalid type: integer `1`, expected a string"
        );
        let within = serde_json::from_str::<Vec<Event>>(r#"[{"_tag":"Hello","version":1}]"#);
        assert_eq!(
            within.unwrap_err().to_string(),
            "invalid type: integer `1`, expected a string at line 1 column 30"
        );
    }

    #[test]
    fn a_doubled_field_is_refused_as_before() {
        let text = r#"{"_tag":"Endpoint","url":"http://a/v1","url":"http://b/v1","dialect":"chat","models":[]}"#;
        let error = serde_json::from_str::<AddAccount>(text)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("duplicate field `url`"), "{error}");
    }

    #[test]
    fn floats_read_back_within_a_step_as_a_single_reading_does() {
        super::tagged! {
            enum Probe {
                V { x: f64 },
            }
        }
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..100_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let x = (state >> 11) as f64 / (1u64 << 53) as f64 * 100.0;
            let text = format!(
                r#"{{"_tag":"V","x":{}}}"#,
                serde_json::to_string(&x).unwrap()
            );
            let Probe::V { x: read } = serde_json::from_str::<Probe>(&text).unwrap();
            assert!(
                read.to_bits().abs_diff(x.to_bits()) <= 1,
                "{x} read as {read}"
            );
        }
    }

    #[test]
    fn an_account_to_add_refuses_keys_it_does_not_know() {
        let read = |wire: Value| serde_json::from_value::<AddAccount>(wire);
        assert!(read(json!({ "_tag": "Key", "provider": "claude", "key": "x" })).is_ok());
        let error = read(json!({ "_tag": "Key", "provider": "claude", "key": "x", "lable": "y" }))
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("unknown field `lable`"), "{error}");
    }
}
