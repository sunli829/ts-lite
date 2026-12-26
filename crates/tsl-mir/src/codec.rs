//! A compact binary form of the program formats, through their serde
//! implementations: LEB128 varints and raw floats, without field names (the
//! reader must be of the same build, see `SCHEMA_HASH`).

use std::fmt;

use serde::{de, ser, Deserialize, Serialize};

/// Appends `value` to `out`.
pub fn encode<T: Serialize + ?Sized>(value: &T, out: &mut Vec<u8>) -> Result<(), BinError> {
    let mut enc = BinEncoder {
        out: std::mem::take(out),
    };
    let done = value.serialize(&mut enc);
    *out = enc.out;
    done
}

/// The value written at the start of `input`, and what follows it.
pub fn decode<'de, T: Deserialize<'de>>(input: &'de [u8]) -> Result<(T, &'de [u8]), BinError> {
    let mut dec = BinDecoder::new(input);
    let value = T::deserialize(&mut dec)?;
    Ok((value, dec.input))
}

/// Why data could not be written or read.
#[derive(Debug)]
pub struct BinError(String);

impl fmt::Display for BinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BinError {}

impl ser::Error for BinError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

impl de::Error for BinError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

type BinResult<T> = std::result::Result<T, BinError>;

struct BinEncoder {
    out: Vec<u8>,
}

impl BinEncoder {
    fn write_varint(&mut self, mut v: u64) {
        loop {
            let mut byte = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            self.out.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    fn write_zigzag(&mut self, v: i64) {
        let encoded = ((v << 1) ^ (v >> 63)) as u64;
        self.write_varint(encoded);
    }
}

impl ser::Serializer for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn serialize_bool(self, v: bool) -> BinResult<()> {
        self.out.push(v as u8);
        Ok(())
    }

    fn serialize_i8(self, v: i8) -> BinResult<()> {
        self.out.push(v as u8);
        Ok(())
    }

    fn serialize_i16(self, v: i16) -> BinResult<()> {
        self.write_zigzag(v as i64);
        Ok(())
    }

    fn serialize_i32(self, v: i32) -> BinResult<()> {
        self.write_zigzag(v as i64);
        Ok(())
    }

    fn serialize_i64(self, v: i64) -> BinResult<()> {
        self.write_zigzag(v);
        Ok(())
    }

    fn serialize_u8(self, v: u8) -> BinResult<()> {
        self.out.push(v);
        Ok(())
    }

    fn serialize_u16(self, v: u16) -> BinResult<()> {
        self.write_varint(v as u64);
        Ok(())
    }

    fn serialize_u32(self, v: u32) -> BinResult<()> {
        self.write_varint(v as u64);
        Ok(())
    }

    fn serialize_u64(self, v: u64) -> BinResult<()> {
        self.write_varint(v);
        Ok(())
    }

    fn serialize_f32(self, v: f32) -> BinResult<()> {
        self.out.extend_from_slice(&v.to_bits().to_le_bytes());
        Ok(())
    }

    fn serialize_f64(self, v: f64) -> BinResult<()> {
        self.out.extend_from_slice(&v.to_bits().to_le_bytes());
        Ok(())
    }

    fn serialize_char(self, v: char) -> BinResult<()> {
        self.write_varint(v as u64);
        Ok(())
    }

    fn serialize_str(self, v: &str) -> BinResult<()> {
        self.write_varint(v.len() as u64);
        self.out.extend_from_slice(v.as_bytes());
        Ok(())
    }

    fn serialize_bytes(self, v: &[u8]) -> BinResult<()> {
        self.write_varint(v.len() as u64);
        self.out.extend_from_slice(v);
        Ok(())
    }

    fn serialize_none(self) -> BinResult<()> {
        self.out.push(0);
        Ok(())
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> BinResult<()> {
        self.out.push(1);
        value.serialize(self)
    }

    fn serialize_unit(self) -> BinResult<()> {
        Ok(())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> BinResult<()> {
        Ok(())
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
    ) -> BinResult<()> {
        self.write_varint(variant_index as u64);
        Ok(())
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> BinResult<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        value: &T,
    ) -> BinResult<()> {
        self.write_varint(variant_index as u64);
        value.serialize(self)
    }

    fn serialize_seq(self, len: Option<usize>) -> BinResult<Self::SerializeSeq> {
        let len = len.ok_or_else(|| BinError("sequence without known length".into()))?;
        self.write_varint(len as u64);
        Ok(self)
    }

    fn serialize_tuple(self, _len: usize) -> BinResult<Self::SerializeTuple> {
        Ok(self)
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> BinResult<Self::SerializeTupleStruct> {
        Ok(self)
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> BinResult<Self::SerializeTupleVariant> {
        self.write_varint(variant_index as u64);
        Ok(self)
    }

    fn serialize_map(self, len: Option<usize>) -> BinResult<Self::SerializeMap> {
        let len = len.ok_or_else(|| BinError("map without known length".into()))?;
        self.write_varint(len as u64);
        Ok(self)
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> BinResult<Self::SerializeStruct> {
        Ok(self)
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> BinResult<Self::SerializeStructVariant> {
        self.write_varint(variant_index as u64);
        Ok(self)
    }
}

impl ser::SerializeSeq for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> BinResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> BinResult<()> {
        Ok(())
    }
}

impl ser::SerializeTuple for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> BinResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> BinResult<()> {
        Ok(())
    }
}

impl ser::SerializeTupleStruct for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> BinResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> BinResult<()> {
        Ok(())
    }
}

impl ser::SerializeTupleVariant for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> BinResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> BinResult<()> {
        Ok(())
    }
}

impl ser::SerializeMap for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> BinResult<()> {
        key.serialize(&mut **self)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> BinResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> BinResult<()> {
        Ok(())
    }
}

impl ser::SerializeStruct for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        _key: &'static str,
        value: &T,
    ) -> BinResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> BinResult<()> {
        Ok(())
    }
}

impl ser::SerializeStructVariant for &mut BinEncoder {
    type Ok = ();
    type Error = BinError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        _key: &'static str,
        value: &T,
    ) -> BinResult<()> {
        value.serialize(&mut **self)
    }
    fn end(self) -> BinResult<()> {
        Ok(())
    }
}

struct BinDecoder<'de> {
    input: &'de [u8],
}

impl<'de> BinDecoder<'de> {
    fn new(input: &'de [u8]) -> Self {
        Self { input }
    }

    fn take(&mut self, n: usize) -> BinResult<&'de [u8]> {
        if self.input.len() < n {
            return Err(BinError("unexpected end of stream".into()));
        }
        let (head, rest) = self.input.split_at(n);
        self.input = rest;
        Ok(head)
    }

    fn read_u8(&mut self) -> BinResult<u8> {
        Ok(self.take(1)?[0])
    }

    fn read_varint(&mut self) -> BinResult<u64> {
        let mut out = 0u64;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            if shift >= 64 || (shift == 63 && b > 1) {
                return Err(BinError("varint overflow".into()));
            }
            out |= ((b & 0x7f) as u64) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
    }

    fn read_zigzag(&mut self) -> BinResult<i64> {
        let v = self.read_varint()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }

    fn read_len(&mut self) -> BinResult<usize> {
        let n = self.read_varint()?;
        usize::try_from(n).map_err(|_| BinError("length overflow".into()))
    }
}

impl<'de> de::Deserializer<'de> for &mut BinDecoder<'de> {
    type Error = BinError;

    fn deserialize_any<V: de::Visitor<'de>>(self, _visitor: V) -> BinResult<V::Value> {
        Err(BinError(
            "self-describing deserialization is not supported".into(),
        ))
    }

    fn deserialize_bool<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        match self.read_u8()? {
            0 => visitor.visit_bool(false),
            1 => visitor.visit_bool(true),
            b => Err(BinError(format!("invalid bool byte {b}"))),
        }
    }

    fn deserialize_i8<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        visitor.visit_i8(self.read_u8()? as i8)
    }

    fn deserialize_i16<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let v = i16::try_from(self.read_zigzag()?).map_err(|_| BinError("i16 overflow".into()))?;
        visitor.visit_i16(v)
    }

    fn deserialize_i32<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let v = i32::try_from(self.read_zigzag()?).map_err(|_| BinError("i32 overflow".into()))?;
        visitor.visit_i32(v)
    }

    fn deserialize_i64<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        visitor.visit_i64(self.read_zigzag()?)
    }

    fn deserialize_u8<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        visitor.visit_u8(self.read_u8()?)
    }

    fn deserialize_u16<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let v = u16::try_from(self.read_varint()?).map_err(|_| BinError("u16 overflow".into()))?;
        visitor.visit_u16(v)
    }

    fn deserialize_u32<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let v = u32::try_from(self.read_varint()?).map_err(|_| BinError("u32 overflow".into()))?;
        visitor.visit_u32(v)
    }

    fn deserialize_u64<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        visitor.visit_u64(self.read_varint()?)
    }

    fn deserialize_f32<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        visitor.visit_f32(f32::from_bits(u32::from_le_bytes(b)))
    }

    fn deserialize_f64<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        visitor.visit_f64(f64::from_bits(u64::from_le_bytes(b)))
    }

    fn deserialize_char<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let code =
            u32::try_from(self.read_varint()?).map_err(|_| BinError("char overflow".into()))?;
        let c = char::from_u32(code).ok_or_else(|| BinError("invalid char".into()))?;
        visitor.visit_char(c)
    }

    fn deserialize_str<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let len = self.read_len()?;
        let bytes = self.take(len)?;
        let s = std::str::from_utf8(bytes).map_err(|_| BinError("invalid UTF-8 string".into()))?;
        visitor.visit_borrowed_str(s)
    }

    fn deserialize_string<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let len = self.read_len()?;
        let bytes = self.take(len)?;
        visitor.visit_borrowed_bytes(bytes)
    }

    fn deserialize_byte_buf<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        match self.read_u8()? {
            0 => visitor.visit_none(),
            1 => visitor.visit_some(self),
            b => Err(BinError(format!("invalid option tag {b}"))),
        }
    }

    fn deserialize_unit<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> BinResult<V::Value> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> BinResult<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let len = self.read_len()?;
        visitor.visit_seq(BinSeq {
            dec: self,
            remaining: len,
        })
    }

    fn deserialize_tuple<V: de::Visitor<'de>>(self, len: usize, visitor: V) -> BinResult<V::Value> {
        visitor.visit_seq(BinSeq {
            dec: self,
            remaining: len,
        })
    }

    fn deserialize_tuple_struct<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        len: usize,
        visitor: V,
    ) -> BinResult<V::Value> {
        self.deserialize_tuple(len, visitor)
    }

    fn deserialize_map<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        let len = self.read_len()?;
        visitor.visit_map(BinSeq {
            dec: self,
            remaining: len,
        })
    }

    fn deserialize_struct<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> BinResult<V::Value> {
        self.deserialize_tuple(fields.len(), visitor)
    }

    fn deserialize_enum<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> BinResult<V::Value> {
        visitor.visit_enum(BinEnum { dec: self })
    }

    fn deserialize_identifier<V: de::Visitor<'de>>(self, visitor: V) -> BinResult<V::Value> {
        self.deserialize_u32(visitor)
    }

    fn deserialize_ignored_any<V: de::Visitor<'de>>(self, _visitor: V) -> BinResult<V::Value> {
        Err(BinError("ignored_any is not supported".into()))
    }
}

struct BinSeq<'a, 'de> {
    dec: &'a mut BinDecoder<'de>,
    remaining: usize,
}

impl<'de> de::SeqAccess<'de> for BinSeq<'_, 'de> {
    type Error = BinError;

    fn next_element_seed<T: de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> BinResult<Option<T::Value>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        seed.deserialize(&mut *self.dec).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        // Bound preallocation by remaining bytes so malformed inputs cannot
        // OOM.
        Some(self.remaining.min(self.dec.input.len()))
    }
}

impl<'de> de::MapAccess<'de> for BinSeq<'_, 'de> {
    type Error = BinError;

    fn next_key_seed<K: de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> BinResult<Option<K::Value>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        seed.deserialize(&mut *self.dec).map(Some)
    }

    fn next_value_seed<V: de::DeserializeSeed<'de>>(&mut self, seed: V) -> BinResult<V::Value> {
        seed.deserialize(&mut *self.dec)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.remaining.min(self.dec.input.len()))
    }
}

struct BinEnum<'a, 'de> {
    dec: &'a mut BinDecoder<'de>,
}

impl<'de> de::EnumAccess<'de> for BinEnum<'_, 'de> {
    type Error = BinError;
    type Variant = Self;

    fn variant_seed<V: de::DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> BinResult<(V::Value, Self::Variant)> {
        let v = seed.deserialize(&mut *self.dec)?;
        Ok((v, self))
    }
}

impl<'de> de::VariantAccess<'de> for BinEnum<'_, 'de> {
    type Error = BinError;

    fn unit_variant(self) -> BinResult<()> {
        Ok(())
    }

    fn newtype_variant_seed<T: de::DeserializeSeed<'de>>(self, seed: T) -> BinResult<T::Value> {
        seed.deserialize(&mut *self.dec)
    }

    fn tuple_variant<V: de::Visitor<'de>>(self, len: usize, visitor: V) -> BinResult<V::Value> {
        de::Deserializer::deserialize_tuple(&mut *self.dec, len, visitor)
    }

    fn struct_variant<V: de::Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> BinResult<V::Value> {
        de::Deserializer::deserialize_tuple(&mut *self.dec, fields.len(), visitor)
    }
}
