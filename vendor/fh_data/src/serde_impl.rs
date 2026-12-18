use crate::doc::{Doc, DocView, NodeView};
use crate::node::ValueTag;
use crate::DocBuilder;
use core::fmt;
use serde::de::{
    self, Deserialize, DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor,
};
use serde::ser::{self, Serialize, SerializeMap, SerializeSeq, Serializer};

struct MapKey<'a>(&'a [u8]);

impl Serialize for MapKey<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match core::str::from_utf8(self.0) {
            Ok(s) => serializer.serialize_str(s),
            Err(_) => serializer.serialize_bytes(self.0),
        }
    }
}

impl Serialize for NodeView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.tag() {
            ValueTag::Null => serializer.serialize_unit(),
            ValueTag::Bool => serializer.serialize_bool(self.as_bool().unwrap_or(false)),
            ValueTag::Int => serializer.serialize_i64(self.as_i64().unwrap_or(0)),
            ValueTag::Dec => serializer.serialize_f64(self.as_f64().unwrap_or(0.0)),
            ValueTag::Text => {
                let s = self
                    .as_str()
                    .map_err(|e| ser::Error::custom(format_args!("{e}")))?;
                serializer.serialize_str(s)
            }
            ValueTag::Bin => {
                let bytes = self.as_bytes().unwrap_or(&[]);
                serializer.serialize_bytes(bytes)
            }
            ValueTag::Array => {
                let mut seq = serializer.serialize_seq(Some(self.len()))?;
                for child in self.iter() {
                    seq.serialize_element(&child)?;
                }
                seq.end()
            }
            ValueTag::Object => {
                let mut map = serializer.serialize_map(Some(self.len()))?;
                for (k, v) in self.entries() {
                    map.serialize_entry(&MapKey(k), &v)?;
                }
                map.end()
            }
        }
    }
}

impl Serialize for DocView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.root().serialize(serializer)
    }
}

impl Serialize for Doc<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.root().serialize(serializer)
    }
}

struct DocSeed<'b> {
    builder: &'b mut DocBuilder<'static>,
}

struct DocVisitor<'b> {
    builder: &'b mut DocBuilder<'static>,
}

struct KeySeed<'b> {
    builder: &'b mut DocBuilder<'static>,
}

struct KeyVisitor<'b> {
    builder: &'b mut DocBuilder<'static>,
}

fn custom<E: de::Error>(e: crate::Error) -> E {
    E::custom(format_args!("{e}"))
}

impl<'de, 'b> DeserializeSeed<'de> for DocSeed<'b> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(DocVisitor {
            builder: self.builder,
        })
    }
}

impl<'de, 'b> DeserializeSeed<'de> for KeySeed<'b> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(KeyVisitor {
            builder: self.builder,
        })
    }
}

impl<'de, 'b> Visitor<'de> for KeyVisitor<'b> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map key (string or bytes)")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<(), E> {
        self.builder.key(v.as_bytes()).map_err(custom)
    }

    fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<(), E> {
        self.builder.key(v.as_bytes()).map_err(custom)
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<(), E> {
        self.builder.key(v.as_bytes()).map_err(custom)
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<(), E> {
        self.builder.key(v).map_err(custom)
    }

    fn visit_borrowed_bytes<E: de::Error>(self, v: &'de [u8]) -> Result<(), E> {
        self.builder.key(v).map_err(custom)
    }

    fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<(), E> {
        self.builder.key(&v).map_err(custom)
    }

    fn visit_char<E: de::Error>(self, v: char) -> Result<(), E> {
        let mut buf = [0u8; 4];
        let s = v.encode_utf8(&mut buf);
        self.builder.key(s.as_bytes()).map_err(custom)
    }
}

impl<'de, 'b> Visitor<'de> for DocVisitor<'b> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any fh_data value")
    }

    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        self.builder.null().map_err(custom)
    }

    fn visit_none<E: de::Error>(self) -> Result<(), E> {
        self.builder.null().map_err(custom)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(DocVisitor {
            builder: self.builder,
        })
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<(), E> {
        self.builder.bool(v).map_err(custom)
    }

    fn visit_i8<E: de::Error>(self, v: i8) -> Result<(), E> {
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_i16<E: de::Error>(self, v: i16) -> Result<(), E> {
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_i32<E: de::Error>(self, v: i32) -> Result<(), E> {
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<(), E> {
        self.builder.int(v).map_err(custom)
    }

    fn visit_i128<E: de::Error>(self, v: i128) -> Result<(), E> {
        if v < i64::MIN as i128 || v > i64::MAX as i128 {
            return Err(E::custom("integer out of i64 range"));
        }
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_u8<E: de::Error>(self, v: u8) -> Result<(), E> {
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_u16<E: de::Error>(self, v: u16) -> Result<(), E> {
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_u32<E: de::Error>(self, v: u32) -> Result<(), E> {
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<(), E> {
        if v > i64::MAX as u64 {
            return Err(E::custom("integer out of i64 range"));
        }
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_u128<E: de::Error>(self, v: u128) -> Result<(), E> {
        if v > i64::MAX as u128 {
            return Err(E::custom("integer out of i64 range"));
        }
        self.builder.int(v as i64).map_err(custom)
    }

    fn visit_f32<E: de::Error>(self, v: f32) -> Result<(), E> {
        self.builder.dec(v as f64).map_err(custom)
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<(), E> {
        self.builder.dec(v).map_err(custom)
    }

    fn visit_char<E: de::Error>(self, v: char) -> Result<(), E> {
        let mut buf = [0u8; 4];
        let s = v.encode_utf8(&mut buf);
        self.builder.str(s).map_err(custom)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<(), E> {
        self.builder.str(v).map_err(custom)
    }

    fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<(), E> {
        self.builder.str(v).map_err(custom)
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<(), E> {
        self.builder.str(&v).map_err(custom)
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<(), E> {
        self.builder.bytes(v).map_err(custom)
    }

    fn visit_borrowed_bytes<E: de::Error>(self, v: &'de [u8]) -> Result<(), E> {
        self.builder.bytes(v).map_err(custom)
    }

    fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<(), E> {
        self.builder.bytes(&v).map_err(custom)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let b = self.builder;
        b.begin_array().map_err(A::Error::custom)?;
        while seq
            .next_element_seed(DocSeed { builder: &mut *b })?
            .is_some()
        {}
        b.end_array().map_err(A::Error::custom)?;
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let b = self.builder;
        b.begin_object().map_err(A::Error::custom)?;
        while map.next_key_seed(KeySeed { builder: &mut *b })?.is_some() {
            map.next_value_seed(DocSeed { builder: &mut *b })?;
        }
        b.end_object().map_err(A::Error::custom)?;
        Ok(())
    }
}

fn shorten_lifetime<'a>(doc: Doc<'static>) -> Doc<'a> {
    Doc { store: doc.store }
}

impl<'de, 'a> Deserialize<'de> for Doc<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut builder = DocBuilder::new();
        deserializer.deserialize_any(DocVisitor {
            builder: &mut builder,
        })?;
        let doc = builder.finish().map_err(D::Error::custom)?;
        // DocBuilder intentionally skips key uniqueness checks for speed, but
        // serde must never surface a document that violates BR-01.
        crate::validate::validate_object_keys_unique(&doc.view()).map_err(D::Error::custom)?;
        Ok(shorten_lifetime::<'a>(doc))
    }
}
