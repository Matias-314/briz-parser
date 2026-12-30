//! Optional Serde deserialization directly from Briz's borrowed values.

use std::{borrow::Cow, fmt};

use ::serde::de::{
    self, DeserializeSeed, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor,
};
use ::serde::{Deserialize, Deserializer};
use ulp_core::Span;

use crate::{Kind, Options, Value};

#[derive(Debug)]
pub enum Error {
    Json(crate::Error),
    Data { message: String, span: Option<Span> },
}

impl Error {
    /// Byte range in the original input, when known.
    pub fn span(&self) -> Option<Span> {
        match self {
            Self::Json(error) => Some(error.span()),
            Self::Data { span, .. } => *span,
        }
    }

    fn at(mut self, span: Span) -> Self {
        if let Self::Data { span: location, .. } = &mut self {
            location.get_or_insert(span);
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => error.fmt(formatter),
            Self::Data { message, span } => {
                formatter.write_str(message)?;
                if let Some(span) = span {
                    write!(formatter, " at bytes {}..{}", span.start, span.end)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Data { .. } => None,
        }
    }
}

impl de::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::Data {
            message: message.to_string(),
            span: None,
        }
    }
}

/// Validates the entire input and deserializes the root value. Plain strings
/// can borrow from `bytes`. Escaped strings need owned storage.
pub fn from_slice<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, Error> {
    from_slice_with_options(bytes, Options::default())
}

pub fn from_str<'de, T: Deserialize<'de>>(text: &'de str) -> Result<T, Error> {
    from_slice(text.as_bytes())
}

pub fn from_slice_with_options<'de, T: Deserialize<'de>>(
    bytes: &'de [u8],
    options: Options,
) -> Result<T, Error> {
    let document = crate::parse_with_options(bytes, options).map_err(Error::Json)?;
    from_value(document.root())
}

/// Deserializes an already validated value without rebuilding its tape.
pub fn from_value<'de, T: Deserialize<'de>>(value: Value<'de, '_>) -> Result<T, Error> {
    T::deserialize(Tape::value(value)).map_err(|error| error.at(value.span()))
}

#[derive(Clone, Copy)]
struct Tape<'de, 'tape> {
    value: Value<'de, 'tape>,
    key: bool,
}

impl<'de, 'tape> Tape<'de, 'tape> {
    fn value(value: Value<'de, 'tape>) -> Self {
        Self { value, key: false }
    }

    fn key(value: Value<'de, 'tape>) -> Self {
        Self { value, key: true }
    }

    fn expected(self, expected: &str) -> Error {
        de::Error::custom(format!(
            "expected {expected}, found {:?}",
            self.value.kind()
        ))
    }

    fn number(self) -> Result<Cow<'de, str>, Error> {
        if self.key {
            return Ok(self.value.as_str().unwrap());
        }
        if self.value.kind() == Kind::Number {
            return Ok(Cow::Borrowed(self.value.raw()));
        }
        Err(self.expected("a number"))
    }
}

macro_rules! deserialize_integer {
    ($method:ident, $visit:ident, $ty:ty) => {
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            let result = self.number().and_then(|raw| {
                let number = raw.parse::<$ty>().map_err(|_| {
                    de::Error::custom(concat!("number does not fit ", stringify!($ty)))
                })?;
                visitor.$visit(number)
            });
            result.map_err(|error: Error| error.at(self.value.span()))
        }
    };
}

macro_rules! deserialize_float {
    ($method:ident, $visit:ident, $ty:ty) => {
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            let result = self.number().and_then(|raw| {
                let number = raw
                    .parse::<$ty>()
                    .ok()
                    .filter(|number| number.is_finite())
                    .ok_or_else(|| {
                        de::Error::custom(concat!("number does not fit finite ", stringify!($ty)))
                    })?;
                visitor.$visit(number)
            });
            result.map_err(|error: Error| error.at(self.value.span()))
        }
    };
}

impl<'de> Deserializer<'de> for Tape<'de, '_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let result = match self.value.kind() {
            Kind::Null => visitor.visit_unit(),
            Kind::Bool => return self.deserialize_bool(visitor),
            Kind::String => return self.deserialize_str(visitor),
            Kind::Array => return self.deserialize_seq(visitor),
            Kind::Object => return self.deserialize_map(visitor),
            Kind::Number => {
                if let Some(number) = self.value.as_i64() {
                    visitor.visit_i64(number)
                } else if let Some(number) = self.value.as_u64() {
                    visitor.visit_u64(number)
                } else {
                    return self.deserialize_f64(visitor);
                }
            }
        };
        result.map_err(|error: Error| error.at(self.value.span()))
    }

    deserialize_integer!(deserialize_i8, visit_i8, i8);
    deserialize_integer!(deserialize_i16, visit_i16, i16);
    deserialize_integer!(deserialize_i32, visit_i32, i32);
    deserialize_integer!(deserialize_i64, visit_i64, i64);
    deserialize_integer!(deserialize_i128, visit_i128, i128);
    deserialize_integer!(deserialize_u8, visit_u8, u8);
    deserialize_integer!(deserialize_u16, visit_u16, u16);
    deserialize_integer!(deserialize_u32, visit_u32, u32);
    deserialize_integer!(deserialize_u64, visit_u64, u64);
    deserialize_integer!(deserialize_u128, visit_u128, u128);
    deserialize_float!(deserialize_f32, visit_f32, f32);
    deserialize_float!(deserialize_f64, visit_f64, f64);

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let boolean = if self.key {
            self.value.as_str().unwrap().parse().ok()
        } else {
            self.value.as_bool()
        };
        boolean
            .ok_or_else(|| self.expected("a boolean"))
            .and_then(|value| visitor.visit_bool(value))
            .map_err(|error: Error| error.at(self.value.span()))
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let result = match self.value.as_str() {
            Some(Cow::Borrowed(text)) => visitor.visit_borrowed_str(text),
            Some(Cow::Owned(text)) => visitor.visit_string(text),
            None => Err(self.expected("a string")),
        };
        result.map_err(|error: Error| error.at(self.value.span()))
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let result = match self.value.as_str() {
            Some(Cow::Borrowed(text)) => visitor.visit_borrowed_bytes(text.as_bytes()),
            Some(Cow::Owned(text)) => visitor.visit_byte_buf(text.into_bytes()),
            None => return self.deserialize_seq(visitor),
        };
        result.map_err(|error: Error| error.at(self.value.span()))
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let result = if self.value.kind() == Kind::Null {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        };
        result.map_err(|error: Error| error.at(self.value.span()))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor
            .visit_newtype_struct(self)
            .map_err(|error: Error| error.at(self.value.span()))
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let mut items = self
            .value
            .elements()
            .ok_or_else(|| self.expected("an array").at(self.value.span()))?;
        let value = visitor
            .visit_seq(Sequence(&mut items))
            .map_err(|error: Error| error.at(self.value.span()))?;
        if let Some(extra) = items.next() {
            return Err(
                <Error as de::Error>::custom("unexpected extra array element").at(extra.span()),
            );
        }
        Ok(value)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.value
            .member_values()
            .ok_or_else(|| self.expected("an object"))
            .and_then(|members| {
                visitor.visit_map(Mapping {
                    members,
                    pending: None,
                })
            })
            .map_err(|error: Error| error.at(self.value.span()))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let variant = match self.value.kind() {
            Kind::String => Some(Variant {
                tag: self.value,
                payload: None,
            }),
            Kind::Object => {
                let mut members = self.value.member_values().unwrap();
                let first = members.next();
                if members.next().is_none() {
                    first.map(|(tag, payload)| Variant {
                        tag,
                        payload: Some(payload),
                    })
                } else {
                    None
                }
            }
            _ => None,
        };
        variant
            .ok_or_else(|| self.expected("an enum string or a single-member object"))
            .and_then(|variant| visitor.visit_enum(variant))
            .map_err(|error: Error| error.at(self.value.span()))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor
            .visit_unit()
            .map_err(|error: Error| error.at(self.value.span()))
    }

    ::serde::forward_to_deserialize_any! {
        char string unit unit_struct tuple tuple_struct struct identifier
    }
}

struct Sequence<I>(I);

impl<'de, 'tape, I: Iterator<Item = Value<'de, 'tape>>> SeqAccess<'de> for Sequence<I> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0
            .next()
            .map(|value| {
                seed.deserialize(Tape::value(value))
                    .map_err(|error| error.at(value.span()))
            })
            .transpose()
    }
}

struct Mapping<'de, 'tape, I> {
    members: I,
    pending: Option<Value<'de, 'tape>>,
}

impl<'de, 'tape, I: Iterator<Item = (Value<'de, 'tape>, Value<'de, 'tape>)>> MapAccess<'de>
    for Mapping<'de, 'tape, I>
{
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        self.members
            .next()
            .map(|(key, value)| {
                self.pending = Some(value);
                seed.deserialize(Tape::key(key))
                    .map_err(|error| error.at(key.span()))
            })
            .transpose()
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let value = self
            .pending
            .take()
            .ok_or_else(|| de::Error::custom("missing map value"))?;
        seed.deserialize(Tape::value(value))
            .map_err(|error| error.at(value.span()))
    }
}

struct Variant<'de, 'tape> {
    tag: Value<'de, 'tape>,
    payload: Option<Value<'de, 'tape>>,
}

impl<'de, 'tape> Variant<'de, 'tape> {
    fn payload(&self) -> Result<Value<'de, 'tape>, Error> {
        self.payload
            .ok_or_else(|| <Error as de::Error>::custom("missing enum payload").at(self.tag.span()))
    }
}

impl<'de> EnumAccess<'de> for Variant<'de, '_> {
    type Error = Error;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), Error> {
        let variant = seed
            .deserialize(Tape::key(self.tag))
            .map_err(|error| error.at(self.tag.span()))?;
        Ok((variant, self))
    }
}

impl<'de> VariantAccess<'de> for Variant<'de, '_> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        self.payload.map(from_value::<()>).transpose().map(|_| ())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        let value = self.payload()?;
        seed.deserialize(Tape::value(value))
            .map_err(|error| error.at(value.span()))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Error> {
        Tape::value(self.payload()?).deserialize_seq(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        Tape::value(self.payload()?).deserialize_map(visitor)
    }
}
