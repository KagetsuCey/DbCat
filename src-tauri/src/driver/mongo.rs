use std::collections::HashSet;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::{DateTime, Utc};
use ring::digest;
use ring::hmac;
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use serde_json::{Map, Number, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use zeroize::Zeroize;

use crate::driver::transfer::validate_output_path;
use crate::driver::{
    CellValue, ColumnInfo, ColumnMeta, ConnectionConfig, DatabaseObjects, FilterOp, IndexInfo,
    MongoCommandResponse, MongoFindResponse, MongoTransferResult, PingResult, ProcessInfo,
    QueryResultSet, SortDirection, TableFilter, TableInfo, TableMaintenanceAction,
    TablePageResponse, TableSort, TlsMode,
};
use crate::error::AppError;

const OP_MSG: i32 = 2013;
const MAX_BSON_DEPTH: usize = 64;
const MAX_MESSAGE_BYTES: usize = 48 * 1024 * 1024;
const PROTECTED_MONGO_DBS: &[&str] = &["admin", "local", "config"];

const READ_ONLY_COMMANDS: &[&str] = &[
    "ping",
    "hello",
    "ismaster",
    "buildinfo",
    "serverstatus",
    "hostinfo",
    "listdatabases",
    "listcollections",
    "listindexes",
    "find",
    "count",
    "distinct",
    "aggregate",
    "collstats",
    "dbstats",
    "explain",
    "validate",
    "currentop",
    "connectionstatus",
    "getparameter",
    "whatsmyuri",
];

const DESTRUCTIVE_COMMANDS: &[&str] = &[
    "drop",
    "dropdatabase",
    "dropindexes",
    "delete",
    "shutdown",
    "killop",
    "renamecollection",
    "fsync",
];

// ---------------------------------------------------------------------------
// BSON representation, binary codec, Extended JSON & CellValue conversion
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum BsonValue {
    Double(f64),
    String(String),
    Document(Vec<(String, BsonValue)>),
    Array(Vec<BsonValue>),
    Binary { subtype: u8, data: Vec<u8> },
    ObjectId([u8; 12]),
    Bool(bool),
    DateTime(i64),
    Null,
    Regex { pattern: String, options: String },
    Int32(i32),
    Timestamp { increment: u32, time: u32 },
    Int64(i64),
    Decimal128([u8; 16]),
    MinKey,
    MaxKey,
}

impl BsonValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Double(_) => "double",
            Self::String(_) => "string",
            Self::Document(_) => "object",
            Self::Array(_) => "array",
            Self::Binary { .. } => "binData",
            Self::ObjectId(_) => "objectId",
            Self::Bool(_) => "bool",
            Self::DateTime(_) => "date",
            Self::Null => "null",
            Self::Regex { .. } => "regex",
            Self::Int32(_) => "int",
            Self::Timestamp { .. } => "timestamp",
            Self::Int64(_) => "long",
            Self::Decimal128(_) => "decimal",
            Self::MinKey => "minKey",
            Self::MaxKey => "maxKey",
        }
    }

    fn as_doc(&self) -> Option<&[(String, BsonValue)]> {
        match self {
            Self::Document(entries) => Some(entries),
            _ => None,
        }
    }

    fn get<'a>(&'a self, key: &str) -> Option<&'a BsonValue> {
        self.as_doc()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int32(v) => Some(*v as i64),
            Self::Int64(v) => Some(*v),
            Self::Double(f) => Some(*f as i64),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::Int32(v) => Some(*v != 0),
            Self::Int64(v) => Some(*v != 0),
            Self::Double(f) => Some(*f != 0.0),
            _ => None,
        }
    }

    fn is_ok(&self) -> bool {
        match self.get("ok") {
            Some(BsonValue::Double(f)) => *f >= 0.5,
            Some(BsonValue::Int32(i)) => *i != 0,
            Some(BsonValue::Int64(i)) => *i != 0,
            Some(BsonValue::Bool(b)) => *b,
            _ => false,
        }
    }
}

fn doc(entries: Vec<(&str, BsonValue)>) -> BsonValue {
    BsonValue::Document(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn push_cstring(buf: &mut Vec<u8>, s: &str) -> Result<(), AppError> {
    if s.contains('\0') {
        return Err(AppError::InvalidInput(
            "BSON field name or cstring cannot contain NUL".into(),
        ));
    }
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    Ok(())
}

fn encode_doc_into(
    buf: &mut Vec<u8>,
    entries: &[(String, BsonValue)],
    depth: usize,
) -> Result<(), AppError> {
    if depth > MAX_BSON_DEPTH {
        return Err(AppError::InvalidInput("BSON nesting depth exceeds 64".into()));
    }
    let len_pos = buf.len();
    buf.extend_from_slice(&0i32.to_le_bytes());
    for (k, v) in entries {
        encode_element(buf, k, v, depth)?;
    }
    buf.push(0);
    let total = (buf.len() - len_pos) as i32;
    buf[len_pos..len_pos + 4].copy_from_slice(&total.to_le_bytes());
    Ok(())
}

fn encode_element(
    buf: &mut Vec<u8>,
    key: &str,
    val: &BsonValue,
    depth: usize,
) -> Result<(), AppError> {
    match val {
        BsonValue::Double(f) => {
            buf.push(0x01);
            push_cstring(buf, key)?;
            buf.extend_from_slice(&f.to_le_bytes());
        }
        BsonValue::String(s) => {
            buf.push(0x02);
            push_cstring(buf, key)?;
            let bytes = s.as_bytes();
            buf.extend_from_slice(&((bytes.len() + 1) as i32).to_le_bytes());
            buf.extend_from_slice(bytes);
            buf.push(0);
        }
        BsonValue::Document(sub) => {
            buf.push(0x03);
            push_cstring(buf, key)?;
            encode_doc_into(buf, sub, depth + 1)?;
        }
        BsonValue::Array(items) => {
            buf.push(0x04);
            push_cstring(buf, key)?;
            let sub: Vec<(String, BsonValue)> = items
                .iter()
                .enumerate()
                .map(|(i, item)| (i.to_string(), item.clone()))
                .collect();
            encode_doc_into(buf, &sub, depth + 1)?;
        }
        BsonValue::Binary { subtype, data } => {
            buf.push(0x05);
            push_cstring(buf, key)?;
            buf.extend_from_slice(&(data.len() as i32).to_le_bytes());
            buf.push(*subtype);
            buf.extend_from_slice(data);
        }
        BsonValue::ObjectId(oid) => {
            buf.push(0x07);
            push_cstring(buf, key)?;
            buf.extend_from_slice(oid);
        }
        BsonValue::Bool(b) => {
            buf.push(0x08);
            push_cstring(buf, key)?;
            buf.push(u8::from(*b));
        }
        BsonValue::DateTime(ms) => {
            buf.push(0x09);
            push_cstring(buf, key)?;
            buf.extend_from_slice(&ms.to_le_bytes());
        }
        BsonValue::Null => {
            buf.push(0x0A);
            push_cstring(buf, key)?;
        }
        BsonValue::Regex { pattern, options } => {
            buf.push(0x0B);
            push_cstring(buf, key)?;
            push_cstring(buf, pattern)?;
            push_cstring(buf, options)?;
        }
        BsonValue::Int32(i) => {
            buf.push(0x10);
            push_cstring(buf, key)?;
            buf.extend_from_slice(&i.to_le_bytes());
        }
        BsonValue::Timestamp { increment, time } => {
            buf.push(0x11);
            push_cstring(buf, key)?;
            buf.extend_from_slice(&increment.to_le_bytes());
            buf.extend_from_slice(&time.to_le_bytes());
        }
        BsonValue::Int64(i) => {
            buf.push(0x12);
            push_cstring(buf, key)?;
            buf.extend_from_slice(&i.to_le_bytes());
        }
        BsonValue::Decimal128(raw) => {
            buf.push(0x13);
            push_cstring(buf, key)?;
            buf.extend_from_slice(raw);
        }
        BsonValue::MinKey => {
            buf.push(0xFF);
            push_cstring(buf, key)?;
        }
        BsonValue::MaxKey => {
            buf.push(0x7F);
            push_cstring(buf, key)?;
        }
    }
    Ok(())
}

pub fn encode_bson_doc(entries: &[(String, BsonValue)]) -> Result<Vec<u8>, AppError> {
    let mut buf = Vec::with_capacity(64);
    encode_doc_into(&mut buf, entries, 0)?;
    Ok(buf)
}

pub fn decode_bson_doc(data: &[u8]) -> Result<(Vec<(String, BsonValue)>, usize), AppError> {
    decode_doc_at(data, 0, 0)
}

fn read_cstring(data: &[u8], pos: usize, limit: usize) -> Result<(String, usize), AppError> {
    let slice = &data[pos..limit];
    let Some(rel) = slice.iter().position(|&b| b == 0) else {
        return Err(AppError::Driver("Unterminated BSON cstring".into()));
    };
    let s = String::from_utf8_lossy(&slice[..rel]).into_owned();
    Ok((s, pos + rel + 1))
}

fn decode_doc_at(
    data: &[u8],
    start: usize,
    depth: usize,
) -> Result<(Vec<(String, BsonValue)>, usize), AppError> {
    if depth > MAX_BSON_DEPTH {
        return Err(AppError::Driver("BSON nesting depth exceeds 64".into()));
    }
    if start + 5 > data.len() {
        return Err(AppError::Driver("Truncated BSON document header".into()));
    }
    let raw_len = i32::from_le_bytes([
        data[start],
        data[start + 1],
        data[start + 2],
        data[start + 3],
    ]);
    let len = usize::try_from(raw_len)
        .map_err(|_| AppError::Driver("Negative BSON document length".into()))?;
    let end = start.checked_add(len).ok_or_else(|| AppError::Driver("BSON length overflow".into()))?;
    if len < 5 || end > data.len() || data[end - 1] != 0 {
        return Err(AppError::Driver("Invalid BSON document length or terminator".into()));
    }

    let mut pos = start + 4;
    let mut entries = Vec::new();
    while pos < end - 1 {
        let tag = data[pos];
        pos += 1;
        let (key, next_pos) = read_cstring(data, pos, end)?;
        pos = next_pos;

        let val = match tag {
            0x01 => {
                if pos + 8 > end {
                    return Err(AppError::Driver("Truncated BSON double".into()));
                }
                let mut a = [0u8; 8];
                a.copy_from_slice(&data[pos..pos + 8]);
                pos += 8;
                BsonValue::Double(f64::from_le_bytes(a))
            }
            0x02 | 0x0D | 0x0E => {
                if pos + 4 > end {
                    return Err(AppError::Driver("Truncated BSON string len".into()));
                }
                let raw_slen = i32::from_le_bytes([
                    data[pos],
                    data[pos + 1],
                    data[pos + 2],
                    data[pos + 3],
                ]);
                let slen = usize::try_from(raw_slen)
                    .map_err(|_| AppError::Driver("Negative BSON string length".into()))?;
                pos += 4;
                let s_end = pos
                    .checked_add(slen)
                    .ok_or_else(|| AppError::Driver("BSON string length overflow".into()))?;
                if slen == 0 || s_end > end {
                    return Err(AppError::Driver("Invalid BSON string length".into()));
                }
                let s = String::from_utf8_lossy(&data[pos..s_end - 1]).into_owned();
                pos = s_end;
                BsonValue::String(s)
            }
            0x03 => {
                let (sub, consumed) = decode_doc_at(data, pos, depth + 1)?;
                pos += consumed;
                BsonValue::Document(sub)
            }
            0x04 => {
                let (sub, consumed) = decode_doc_at(data, pos, depth + 1)?;
                pos += consumed;
                BsonValue::Array(sub.into_iter().map(|(_, v)| v).collect())
            }
            0x05 => {
                if pos + 5 > end {
                    return Err(AppError::Driver("Truncated BSON binary".into()));
                }
                let raw_blen = i32::from_le_bytes([
                    data[pos],
                    data[pos + 1],
                    data[pos + 2],
                    data[pos + 3],
                ]);
                let blen = usize::try_from(raw_blen)
                    .map_err(|_| AppError::Driver("Negative BSON binary length".into()))?;
                let subtype = data[pos + 4];
                pos += 5;
                let b_end = pos
                    .checked_add(blen)
                    .ok_or_else(|| AppError::Driver("BSON binary length overflow".into()))?;
                if b_end > end {
                    return Err(AppError::Driver("Invalid BSON binary length".into()));
                }
                let bytes = data[pos..b_end].to_vec();
                pos = b_end;
                BsonValue::Binary {
                    subtype,
                    data: bytes,
                }
            }
            0x06 | 0x0A => BsonValue::Null,
            0x07 => {
                if pos + 12 > end {
                    return Err(AppError::Driver("Truncated BSON ObjectId".into()));
                }
                let mut oid = [0u8; 12];
                oid.copy_from_slice(&data[pos..pos + 12]);
                pos += 12;
                BsonValue::ObjectId(oid)
            }
            0x08 => {
                if pos >= end {
                    return Err(AppError::Driver("Truncated BSON bool".into()));
                }
                let b = data[pos] != 0;
                pos += 1;
                BsonValue::Bool(b)
            }
            0x09 => {
                if pos + 8 > end {
                    return Err(AppError::Driver("Truncated BSON DateTime".into()));
                }
                let mut a = [0u8; 8];
                a.copy_from_slice(&data[pos..pos + 8]);
                pos += 8;
                BsonValue::DateTime(i64::from_le_bytes(a))
            }
            0x0B => {
                let (pattern, p1) = read_cstring(data, pos, end)?;
                let (options, p2) = read_cstring(data, p1, end)?;
                pos = p2;
                BsonValue::Regex { pattern, options }
            }
            0x10 => {
                if pos + 4 > end {
                    return Err(AppError::Driver("Truncated BSON int32".into()));
                }
                let v = i32::from_le_bytes([
                    data[pos],
                    data[pos + 1],
                    data[pos + 2],
                    data[pos + 3],
                ]);
                pos += 4;
                BsonValue::Int32(v)
            }
            0x11 => {
                if pos + 8 > end {
                    return Err(AppError::Driver("Truncated BSON timestamp".into()));
                }
                let increment = u32::from_le_bytes([
                    data[pos],
                    data[pos + 1],
                    data[pos + 2],
                    data[pos + 3],
                ]);
                let time = u32::from_le_bytes([
                    data[pos + 4],
                    data[pos + 5],
                    data[pos + 6],
                    data[pos + 7],
                ]);
                pos += 8;
                BsonValue::Timestamp { increment, time }
            }
            0x12 => {
                if pos + 8 > end {
                    return Err(AppError::Driver("Truncated BSON int64".into()));
                }
                let mut a = [0u8; 8];
                a.copy_from_slice(&data[pos..pos + 8]);
                pos += 8;
                BsonValue::Int64(i64::from_le_bytes(a))
            }
            0x13 => {
                if pos + 16 > end {
                    return Err(AppError::Driver("Truncated BSON decimal128".into()));
                }
                let mut raw = [0u8; 16];
                raw.copy_from_slice(&data[pos..pos + 16]);
                pos += 16;
                BsonValue::Decimal128(raw)
            }
            0xFF => BsonValue::MinKey,
            0x7F => BsonValue::MaxKey,
            other => {
                return Err(AppError::Driver(format!(
                    "Unsupported BSON type tag: 0x{other:02X}"
                )));
            }
        };
        entries.push((key, val));
    }
    Ok((entries, len))
}

/// Decodes IEEE 754-2008 Decimal128 (BID encoding) to decimal string.
pub fn decimal128_to_string(raw: &[u8; 16]) -> String {
    let lo = u64::from_le_bytes(raw[0..8].try_into().unwrap()) as u128;
    let hi = u64::from_le_bytes(raw[8..16].try_into().unwrap());
    let sign = if (hi >> 63) != 0 { "-" } else { "" };
    let comb = (hi >> 58) & 0x1F;
    if comb == 0x1F {
        return "NaN".into();
    }
    if comb == 0x1E {
        return format!("{sign}Infinity");
    }
    let (exp_biased, coeff_hi): (i32, u128) = if (comb >> 3) == 0x03 {
        let exp = ((hi >> 47) & 0x3FFF) as i32;
        let ch = (0b1000u64 << 46) | (hi & ((1u64 << 47) - 1));
        (exp, ch as u128)
    } else {
        let exp = ((hi >> 49) & 0x3FFF) as i32;
        let ch = hi & ((1u64 << 49) - 1);
        (exp, ch as u128)
    };
    let coeff = (coeff_hi << 64) | lo;
    let exp = exp_biased - 6176;
    let digits = coeff.to_string();
    if exp >= 0 {
        return format!("{sign}{digits}{}", "0".repeat(exp as usize));
    }
    let scale = (-exp) as usize;
    if digits.len() <= scale {
        format!("{sign}0.{}{digits}", "0".repeat(scale - digits.len()))
    } else {
        let split = digits.len() - scale;
        format!("{sign}{}.{}", &digits[..split], &digits[split..])
    }
}

pub fn bson_to_extjson(val: &BsonValue) -> Value {
    match val {
        BsonValue::Double(f) => {
            if let Some(n) = Number::from_f64(*f) {
                Value::Number(n)
            } else {
                let mut m = Map::new();
                m.insert("$numberDouble".into(), Value::String(f.to_string()));
                Value::Object(m)
            }
        }
        BsonValue::String(s) => Value::String(s.clone()),
        BsonValue::Document(entries) => {
            let mut m = Map::new();
            for (k, v) in entries {
                m.insert(k.clone(), bson_to_extjson(v));
            }
            Value::Object(m)
        }
        BsonValue::Array(items) => Value::Array(items.iter().map(bson_to_extjson).collect()),
        BsonValue::Binary { subtype, data } => {
            let mut inner = Map::new();
            inner.insert("base64".into(), Value::String(BASE64.encode(data)));
            inner.insert("subType".into(), Value::String(format!("{subtype:02x}")));
            let mut m = Map::new();
            m.insert("$binary".into(), Value::Object(inner));
            Value::Object(m)
        }
        BsonValue::ObjectId(oid) => {
            let mut m = Map::new();
            m.insert("$oid".into(), Value::String(hex::encode(oid)));
            Value::Object(m)
        }
        BsonValue::Bool(b) => Value::Bool(*b),
        BsonValue::DateTime(ms) => {
            let mut m = Map::new();
            if let Some(dt) = DateTime::<Utc>::from_timestamp_millis(*ms) {
                m.insert(
                    "$date".into(),
                    Value::String(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
                );
            } else {
                let mut inner = Map::new();
                inner.insert("$numberLong".into(), Value::String(ms.to_string()));
                m.insert("$date".into(), Value::Object(inner));
            }
            Value::Object(m)
        }
        BsonValue::Null => Value::Null,
        BsonValue::Regex { pattern, options } => {
            let mut inner = Map::new();
            inner.insert("pattern".into(), Value::String(pattern.clone()));
            inner.insert("options".into(), Value::String(options.clone()));
            let mut m = Map::new();
            m.insert("$regularExpression".into(), Value::Object(inner));
            Value::Object(m)
        }
        BsonValue::Int32(i) => Value::Number(Number::from(*i)),
        BsonValue::Timestamp { increment, time } => {
            let mut inner = Map::new();
            inner.insert("t".into(), Value::Number(Number::from(*time)));
            inner.insert("i".into(), Value::Number(Number::from(*increment)));
            let mut m = Map::new();
            m.insert("$timestamp".into(), Value::Object(inner));
            Value::Object(m)
        }
        BsonValue::Int64(i) => {
            if (*i > -(1i64 << 53)) && (*i < (1i64 << 53)) {
                Value::Number(Number::from(*i))
            } else {
                let mut m = Map::new();
                m.insert("$numberLong".into(), Value::String(i.to_string()));
                Value::Object(m)
            }
        }
        BsonValue::Decimal128(raw) => {
            let mut m = Map::new();
            m.insert(
                "$numberDecimal".into(),
                Value::String(decimal128_to_string(raw)),
            );
            Value::Object(m)
        }
        BsonValue::MinKey => {
            let mut m = Map::new();
            m.insert("$minKey".into(), Value::Number(Number::from(1)));
            Value::Object(m)
        }
        BsonValue::MaxKey => {
            let mut m = Map::new();
            m.insert("$maxKey".into(), Value::Number(Number::from(1)));
            Value::Object(m)
        }
    }
}

pub fn extjson_to_bson(val: &Value) -> Result<BsonValue, AppError> {
    match val {
        Value::Null => Ok(BsonValue::Null),
        Value::Bool(b) => Ok(BsonValue::Bool(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32v) = i32::try_from(i) {
                    Ok(BsonValue::Int32(i32v))
                } else {
                    Ok(BsonValue::Int64(i))
                }
            } else if let Some(f) = n.as_f64() {
                Ok(BsonValue::Double(f))
            } else {
                Err(AppError::InvalidInput(format!("Unsupported JSON number: {n}")))
            }
        }
        Value::String(s) => Ok(BsonValue::String(s.clone())),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(extjson_to_bson(item)?);
            }
            Ok(BsonValue::Array(out))
        }
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(Value::String(hex_str)) = map.get("$oid") {
                    let bytes = hex::decode(hex_str.trim()).map_err(|_| {
                        AppError::InvalidInput(format!("Invalid $oid hex string: {hex_str}"))
                    })?;
                    if bytes.len() != 12 {
                        return Err(AppError::InvalidInput(
                            "$oid must be exactly 24 hex characters".into(),
                        ));
                    }
                    let mut oid = [0u8; 12];
                    oid.copy_from_slice(&bytes);
                    return Ok(BsonValue::ObjectId(oid));
                }
                if let Some(dv) = map.get("$date") {
                    if let Some(s) = dv.as_str() {
                        let dt = DateTime::parse_from_rfc3339(s).map_err(|e| {
                            AppError::InvalidInput(format!("Invalid $date RFC3339 string: {e}"))
                        })?;
                        return Ok(BsonValue::DateTime(dt.timestamp_millis()));
                    }
                    if let Some(ms) = dv.as_i64() {
                        return Ok(BsonValue::DateTime(ms));
                    }
                    if let Some(long_s) = dv.get("$numberLong").and_then(Value::as_str) {
                        let ms = long_s.parse::<i64>().map_err(|_| {
                            AppError::InvalidInput(format!("Invalid $date.$numberLong: {long_s}"))
                        })?;
                        return Ok(BsonValue::DateTime(ms));
                    }
                }
                if let Some(Value::String(s)) = map.get("$numberLong") {
                    let v = s.parse::<i64>().map_err(|_| {
                        AppError::InvalidInput(format!("Invalid $numberLong: {s}"))
                    })?;
                    return Ok(BsonValue::Int64(v));
                }
                if let Some(Value::String(s)) = map.get("$numberInt") {
                    let v = s.parse::<i32>().map_err(|_| {
                        AppError::InvalidInput(format!("Invalid $numberInt: {s}"))
                    })?;
                    return Ok(BsonValue::Int32(v));
                }
                if let Some(Value::String(s)) = map.get("$numberDouble") {
                    let v = match s.as_str() {
                        "NaN" => f64::NAN,
                        "Infinity" => f64::INFINITY,
                        "-Infinity" => f64::NEG_INFINITY,
                        other => other.parse::<f64>().map_err(|_| {
                            AppError::InvalidInput(format!("Invalid $numberDouble: {other}"))
                        })?,
                    };
                    return Ok(BsonValue::Double(v));
                }
                if let Some(Value::String(s)) = map.get("$numberDecimal") {
                    return Ok(BsonValue::Decimal128(encode_decimal128_str(s)?));
                }
                if let Some(Value::Object(bin)) = map.get("$binary") {
                    if let Some(Value::String(b64)) = bin.get("base64") {
                        let data = BASE64.decode(b64).map_err(|e| {
                            AppError::InvalidInput(format!("Invalid $binary.base64: {e}"))
                        })?;
                        let subtype = bin
                            .get("subType")
                            .and_then(Value::as_str)
                            .and_then(|s| u8::from_str_radix(s, 16).ok())
                            .unwrap_or(0);
                        return Ok(BsonValue::Binary { subtype, data });
                    }
                }
                if let Some(Value::Object(rx)) = map.get("$regularExpression") {
                    if let Some(Value::String(pattern)) = rx.get("pattern") {
                        let options = rx
                            .get("options")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        return Ok(BsonValue::Regex {
                            pattern: pattern.clone(),
                            options,
                        });
                    }
                }
                if map.contains_key("$minKey") {
                    return Ok(BsonValue::MinKey);
                }
                if map.contains_key("$maxKey") {
                    return Ok(BsonValue::MaxKey);
                }
            } else if map.len() == 2 {
                if let (Some(Value::String(pattern)), Some(Value::String(options))) =
                    (map.get("$regex"), map.get("$options"))
                {
                    return Ok(BsonValue::Regex {
                        pattern: pattern.clone(),
                        options: options.clone(),
                    });
                }
            }

            let mut entries = Vec::with_capacity(map.len());
            for (k, v) in map {
                entries.push((k.clone(), extjson_to_bson(v)?));
            }
            Ok(BsonValue::Document(entries))
        }
    }
}

fn encode_decimal128_str(s: &str) -> Result<[u8; 16], AppError> {
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("nan") {
        let mut out = [0u8; 16];
        out[15] = 0x7C; // quiet NaN
        return Ok(out);
    }
    if trimmed.eq_ignore_ascii_case("infinity") || trimmed.eq_ignore_ascii_case("+infinity") {
        let mut out = [0u8; 16];
        out[15] = 0x78; // +Infinity
        return Ok(out);
    }
    if trimmed.eq_ignore_ascii_case("-infinity") {
        let mut out = [0u8; 16];
        out[15] = 0xF8; // -Infinity
        return Ok(out);
    }

    let (neg, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (false, r)
    } else {
        (false, trimmed)
    };
    let (mantissa, explicit_exp): (&str, i32) = if let Some((m, e)) = rest.split_once(['e', 'E']) {
        let parsed_e = e
            .trim()
            .parse::<i32>()
            .map_err(|_| AppError::InvalidInput(format!("Invalid $numberDecimal exponent: {s}")))?;
        (m, parsed_e)
    } else {
        (rest, 0)
    };
    let (digits_str, frac_len): (String, i32) = if let Some((int_p, frac_p)) = mantissa.split_once('.') {
        if int_p.is_empty() && frac_p.is_empty() {
            return Err(AppError::InvalidInput(format!("Invalid $numberDecimal: {s}")));
        }
        (format!("{int_p}{frac_p}"), frac_p.len() as i32)
    } else {
        (mantissa.to_string(), 0)
    };
    if digits_str.is_empty() || !digits_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AppError::InvalidInput(format!("Invalid $numberDecimal: {s}")));
    }
    let coeff = digits_str
        .parse::<u128>()
        .map_err(|_| AppError::InvalidInput(format!("Invalid $numberDecimal: {s}")))?;
    if coeff > 9_999_999_999_999_999_999_999_999_999_999_999u128 {
        return Err(AppError::InvalidInput(format!(
            "$numberDecimal exceeds 34-digit precision limit: {s}"
        )));
    }
    let exp = explicit_exp
        .checked_sub(frac_len)
        .ok_or_else(|| AppError::InvalidInput(format!("Invalid $numberDecimal exponent: {s}")))?;
    if !(-6176..=6111).contains(&exp) {
        return Err(AppError::InvalidInput(format!(
            "$numberDecimal exponent out of range (-6176..=6111): {s}"
        )));
    }
    let exp_biased = (6176 + exp) as u64;
    let lo = (coeff & 0xFFFF_FFFF_FFFF_FFFF) as u64;
    let coeff_hi = (coeff >> 64) as u64;
    let mut hi = if coeff >= (1u128 << 113) {
        // Combo bits 11 followed by 14-bit exponent and 47-bit implicit coefficient
        (0b11u64 << 61) | (exp_biased << 47) | (coeff_hi & ((1u64 << 47) - 1))
    } else {
        (exp_biased << 49) | (coeff_hi & ((1u64 << 49) - 1))
    };
    if neg {
        hi |= 1u64 << 63;
    }
    let mut out = [0u8; 16];
    out[0..8].copy_from_slice(&lo.to_le_bytes());
    out[8..16].copy_from_slice(&hi.to_le_bytes());
    Ok(out)
}

/// Extracts all top-level JSON object keys in exact source order before `serde_json`
/// reorders keys inside its default `BTreeMap`.
pub fn extract_top_level_json_keys(raw: &str) -> Vec<String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'{' {
        return Vec::new();
    }
    i += 1;

    fn read_json_string(raw: &str, start: usize) -> Option<(String, usize)> {
        let mut chars = raw[start..].char_indices();
        let (_, first) = chars.next()?;
        if first != '"' {
            return None;
        }
        let mut out = String::new();
        while let Some((rel, ch)) = chars.next() {
            match ch {
                '"' => return Some((out, start + rel + 1)),
                '\\' => {
                    let (_, esc) = chars.next()?;
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\x08'),
                        'f' => out.push('\x0C'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let mut hex_s = String::with_capacity(4);
                            for _ in 0..4 {
                                let (_, h) = chars.next()?;
                                hex_s.push(h);
                            }
                            let code = u32::from_str_radix(&hex_s, 16).ok()?;
                            out.push(char::from_u32(code)?);
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
        None
    }

    let mut keys = Vec::new();
    let mut depth = 0usize;
    let mut expecting_key = true;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if depth == 0 && b == b'}' {
            break;
        }
        if b == b'"' {
            let Some((s, next_i)) = read_json_string(raw, i) else {
                break;
            };
            i = next_i;
            if depth == 0 && expecting_key {
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b':' {
                    keys.push(s);
                    expecting_key = false;
                    i = j + 1;
                } else {
                    break;
                }
            }
            continue;
        }
        match b {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => expecting_key = true,
            _ => {}
        }
        i += 1;
    }
    keys
}

/// Extracts the exact first top-level JSON object key from raw text before `serde_json`
/// reorders keys inside its default `BTreeMap`.
#[cfg(test)]
pub fn extract_top_level_json_first_key(raw: &str) -> Option<String> {
    extract_top_level_json_keys(raw).into_iter().next()
}

fn parse_command_doc(raw: &str) -> Result<Vec<(String, BsonValue)>, AppError> {
    let ordered_keys = extract_top_level_json_keys(raw);
    let mut entries = parse_json_doc(raw, "command")?;
    if !ordered_keys.is_empty() {
        let mut reordered = Vec::with_capacity(entries.len());
        for key in ordered_keys {
            if let Some(pos) = entries.iter().position(|(k, _)| k == &key) {
                reordered.push(entries.remove(pos));
            }
        }
        reordered.extend(entries);
        entries = reordered;
    }
    Ok(entries)
}

fn parse_json_doc(raw: &str, label: &str) -> Result<Vec<(String, BsonValue)>, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_str(trimmed)
        .map_err(|e| AppError::InvalidInput(format!("Invalid {label} JSON: {e}")))?;
    let bson = extjson_to_bson(&val)?;
    match bson {
        BsonValue::Document(entries) => Ok(entries),
        _ => Err(AppError::InvalidInput(format!(
            "{label} must be a JSON object"
        ))),
    }
}

pub fn bson_to_cell(val: &BsonValue) -> CellValue {
    match val {
        BsonValue::Null => CellValue::Null,
        BsonValue::Bool(b) => CellValue::Bool(*b),
        BsonValue::Int32(i) => CellValue::Int(i.to_string()),
        BsonValue::Int64(i) => CellValue::Int(i.to_string()),
        BsonValue::Double(f) => CellValue::Float(*f),
        BsonValue::Decimal128(raw) => CellValue::Decimal(decimal128_to_string(raw)),
        BsonValue::String(s) => CellValue::Text(s.clone()),
        BsonValue::ObjectId(oid) => CellValue::Text(hex::encode(oid)),
        BsonValue::DateTime(ms) => match DateTime::<Utc>::from_timestamp_millis(*ms) {
            Some(dt) => CellValue::DateTime(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
            None => CellValue::Int(ms.to_string()),
        },
        BsonValue::Binary { data, .. } => CellValue::Bytes(hex::encode(data)),
        BsonValue::Regex { pattern, options } => CellValue::Text(format!("/{pattern}/{options}")),
        BsonValue::Timestamp { time, increment } => CellValue::Text(format!("{time}:{increment}")),
        BsonValue::Document(_) | BsonValue::Array(_) => {
            CellValue::Json(serde_json::to_string(&bson_to_extjson(val)).unwrap_or_default())
        }
        BsonValue::MinKey => CellValue::Text("MinKey".into()),
        BsonValue::MaxKey => CellValue::Text("MaxKey".into()),
    }
}

// ---------------------------------------------------------------------------
// Security / validation helpers
// ---------------------------------------------------------------------------

pub fn is_protected_database(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    PROTECTED_MONGO_DBS.contains(&lower.as_str())
}

pub fn validate_mongo_name(name: &str, label: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(AppError::InvalidInput(format!(
            "MongoDB {label} cannot be empty or contain NUL"
        )));
    }
    Ok(trimmed.to_string())
}

pub fn validate_mongo_db_name(name: &str) -> Result<String, AppError> {
    let trimmed = validate_mongo_name(name, "database name")?;
    if trimmed.len() > 63 {
        return Err(AppError::InvalidInput(
            "MongoDB database name cannot exceed 63 bytes".into(),
        ));
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, '/' | '\\' | '.' | '"' | '$' | '*' | '<' | '>' | ':' | '|' | '?'))
    {
        return Err(AppError::InvalidInput(format!(
            "MongoDB database name contains invalid characters: {trimmed}"
        )));
    }
    Ok(trimmed)
}

pub fn is_read_only_command(cmd_name: &str) -> bool {
    READ_ONLY_COMMANDS.contains(&cmd_name.trim().to_ascii_lowercase().as_str())
}

pub fn is_destructive_command(cmd_name: &str) -> bool {
    DESTRUCTIVE_COMMANDS.contains(&cmd_name.trim().to_ascii_lowercase().as_str())
}

fn pipeline_has_writes(pipeline: &[BsonValue]) -> bool {
    pipeline.iter().any(|stage| {
        stage
            .as_doc()
            .and_then(|d| d.first())
            .is_some_and(|(k, _)| k == "$out" || k == "$merge")
    })
}

fn scram_escape_username(user: &str) -> String {
    user.replace('=', "=3D").replace(',', "=2C")
}

fn parse_scram_kv(msg: &str) -> Vec<(String, String)> {
    msg.split(',')
        .filter_map(|part| {
            let (k, v) = part.split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// TLS helper
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct NoCertificateVerification(Arc<CryptoProvider>);

impl ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[allow(deprecated)]
fn build_tls_connector(config: &ConnectionConfig) -> Result<TlsConnector, AppError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_cfg = if config.options.accept_invalid_certs {
        ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| AppError::Driver(format!("MongoDB TLS init failed: {e}")))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertificateVerification(provider)))
            .with_no_client_auth()
    } else {
        let mut root_store = RootCertStore::empty();
        if let Some(ca_path) = config
            .options
            .ca_cert_path
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            let trimmed = ca_path.trim();
            if !Path::new(trimmed).is_file() {
                return Err(AppError::InvalidInput(format!(
                    "CA certificate file not found: {trimmed}"
                )));
            }
            let certs = CertificateDer::pem_file_iter(trimmed)
                .map_err(|e| AppError::Driver(format!("Failed to read CA certificate: {e}")))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Driver(format!("Failed to parse CA PEM: {e}")))?;
            if certs.is_empty() {
                return Err(AppError::InvalidInput(
                    "CA certificate file contains no valid certificates".into(),
                ));
            }
            for cert in certs {
                root_store
                    .add(cert)
                    .map_err(|e| AppError::Driver(format!("Failed to add CA certificate: {e}")))?;
            }
        } else {
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| AppError::Driver(format!("MongoDB TLS init failed: {e}")))?
            .with_root_certificates(root_store)
            .with_no_client_auth()
    };
    Ok(TlsConnector::from(Arc::new(tls_cfg)))
}

// ---------------------------------------------------------------------------
// OP_MSG Client & SCRAM-SHA-256
// ---------------------------------------------------------------------------

enum MongoStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl MongoStream {
    async fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), AppError> {
        match self {
            Self::Plain(s) => s
                .read_exact(buf)
                .await
                .map(|_| ())
                .map_err(|e| AppError::Driver(format!("MongoDB read failed: {e}"))),
            Self::Tls(s) => s
                .read_exact(buf)
                .await
                .map(|_| ())
                .map_err(|e| AppError::Driver(format!("MongoDB TLS read failed: {e}"))),
        }
    }

    async fn write_all(&mut self, buf: &[u8]) -> Result<(), AppError> {
        match self {
            Self::Plain(s) => {
                s.write_all(buf)
                    .await
                    .map_err(|e| AppError::Driver(format!("MongoDB write failed: {e}")))?;
                s.flush()
                    .await
                    .map_err(|e| AppError::Driver(format!("MongoDB flush failed: {e}")))
            }
            Self::Tls(s) => {
                s.write_all(buf)
                    .await
                    .map_err(|e| AppError::Driver(format!("MongoDB TLS write failed: {e}")))?;
                s.flush()
                    .await
                    .map_err(|e| AppError::Driver(format!("MongoDB TLS flush failed: {e}")))
            }
        }
    }

    async fn shutdown(&mut self) {
        match self {
            Self::Plain(s) => {
                let _ = s.shutdown().await;
            }
            Self::Tls(s) => {
                let _ = s.shutdown().await;
            }
        }
    }
}

struct MongoClient {
    stream: MongoStream,
    next_req_id: AtomicI32,
}

impl MongoClient {
    async fn send_command(
        &mut self,
        db: &str,
        mut cmd_entries: Vec<(String, BsonValue)>,
    ) -> Result<BsonValue, AppError> {
        if !cmd_entries.iter().any(|(k, _)| k == "$db") {
            cmd_entries.push(("$db".into(), BsonValue::String(db.to_string())));
        }
        let body = encode_bson_doc(&cmd_entries)?;
        let total_len = 16 + 4 + 1 + body.len();
        if total_len > MAX_MESSAGE_BYTES {
            return Err(AppError::InvalidInput(
                "MongoDB command exceeds 48 MB message limit".into(),
            ));
        }
        let req_id = self.next_req_id.fetch_add(1, Ordering::Relaxed);
        let mut msg = Vec::with_capacity(total_len);
        msg.extend_from_slice(&(total_len as i32).to_le_bytes());
        msg.extend_from_slice(&req_id.to_le_bytes());
        msg.extend_from_slice(&0i32.to_le_bytes()); // responseTo
        msg.extend_from_slice(&OP_MSG.to_le_bytes());
        msg.extend_from_slice(&0u32.to_le_bytes()); // flagBits
        msg.push(0x00); // section kind 0
        msg.extend_from_slice(&body);
        self.stream.write_all(&msg).await?;

        let mut hdr = [0u8; 16];
        self.stream.read_exact(&mut hdr).await?;
        let resp_len = i32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let opcode = i32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        if !(21..=MAX_MESSAGE_BYTES).contains(&resp_len) {
            return Err(AppError::Driver(format!(
                "Invalid MongoDB reply length: {resp_len}"
            )));
        }
        if opcode != OP_MSG {
            return Err(AppError::Driver(format!(
                "Unexpected MongoDB reply opCode: {opcode}"
            )));
        }
        let mut payload = vec![0u8; resp_len - 16];
        self.stream.read_exact(&mut payload).await?;
        // skip flagBits (4 bytes), parse section kind 0
        let mut pos = 4usize;
        while pos < payload.len() {
            let kind = payload[pos];
            pos += 1;
            if kind == 0 {
                let (entries, _) = decode_bson_doc(&payload[pos..])?;
                return Ok(BsonValue::Document(entries));
            } else if kind == 1 {
                if pos + 4 > payload.len() {
                    return Err(AppError::Driver("Truncated OP_MSG section 1".into()));
                }
                let raw_seq_len = i32::from_le_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                ]);
                let seq_len = usize::try_from(raw_seq_len)
                    .map_err(|_| AppError::Driver("Negative OP_MSG section 1 length".into()))?;
                let next_pos = pos
                    .checked_add(seq_len)
                    .ok_or_else(|| AppError::Driver("OP_MSG section 1 length overflow".into()))?;
                if seq_len < 4 || next_pos > payload.len() {
                    return Err(AppError::Driver("Invalid OP_MSG section 1 length".into()));
                }
                pos = next_pos;
            } else {
                return Err(AppError::Driver(format!(
                    "Unsupported OP_MSG section kind: {kind}"
                )));
            }
        }
        Err(AppError::Driver("MongoDB OP_MSG reply had no body section".into()))
    }

    async fn check_command(
        &mut self,
        db: &str,
        cmd_entries: Vec<(String, BsonValue)>,
    ) -> Result<BsonValue, AppError> {
        let resp = self.send_command(db, cmd_entries).await?;
        if !resp.is_ok() {
            let errmsg = resp
                .get("errmsg")
                .and_then(BsonValue::as_str)
                .unwrap_or("MongoDB command failed");
            let code = resp.get("code").and_then(BsonValue::as_i64).unwrap_or(-1);
            return Err(AppError::Driver(format!("MongoDB error {code}: {errmsg}")));
        }
        Ok(resp)
    }

    async fn authenticate_scram(
        &mut self,
        auth_db: &str,
        username: &str,
        password: &str,
    ) -> Result<(), AppError> {
        let mut nonce_bytes = [0u8; 24];
        SystemRandom::new()
            .fill(&mut nonce_bytes)
            .map_err(|_| AppError::Crypto("Failed to generate SCRAM nonce".into()))?;
        let client_nonce = BASE64.encode(nonce_bytes);
        let client_first_bare = format!("n={},r={client_nonce}", scram_escape_username(username));
        let client_first_msg = format!("n,,{client_first_bare}");

        let start_cmd = vec![
            ("saslStart".into(), BsonValue::Int32(1)),
            ("mechanism".into(), BsonValue::String("SCRAM-SHA-256".into())),
            (
                "payload".into(),
                BsonValue::Binary {
                    subtype: 0,
                    data: client_first_msg.into_bytes(),
                },
            ),
            ("autoAuthorize".into(), BsonValue::Int32(1)),
            (
                "options".into(),
                doc(vec![("skipEmptyExchange", BsonValue::Bool(true))]),
            ),
        ];
        let start_resp = self.check_command(auth_db, start_cmd).await?;
        let conv_id = start_resp
            .get("conversationId")
            .cloned()
            .unwrap_or(BsonValue::Int32(1));
        let server_first_bytes = match start_resp.get("payload") {
            Some(BsonValue::Binary { data, .. }) => data,
            _ => return Err(AppError::Driver("SCRAM saslStart missing payload".into())),
        };
        let server_first_msg = String::from_utf8_lossy(server_first_bytes).into_owned();
        let kv = parse_scram_kv(&server_first_msg);
        let find_kv = |k: &str| {
            kv.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.as_str())
        };
        let combined_nonce = find_kv("r")
            .ok_or_else(|| AppError::Driver("SCRAM missing server nonce".into()))?;
        if !combined_nonce.starts_with(&client_nonce) {
            return Err(AppError::Driver("SCRAM server nonce mismatch".into()));
        }
        let salt_b64 = find_kv("s")
            .ok_or_else(|| AppError::Driver("SCRAM missing salt".into()))?;
        let iterations: u32 = find_kv("i")
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| AppError::Driver("SCRAM missing iteration count".into()))?;
        let nz_iters = NonZeroU32::new(iterations)
            .ok_or_else(|| AppError::Driver("SCRAM iteration count must be > 0".into()))?;
        let salt = BASE64
            .decode(salt_b64)
            .map_err(|_| AppError::Driver("SCRAM invalid salt base64".into()))?;

        let mut salted_pw = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            nz_iters,
            &salt,
            password.as_bytes(),
            &mut salted_pw,
        );

        let salted_key = hmac::Key::new(hmac::HMAC_SHA256, &salted_pw);
        let mut client_key = hmac::sign(&salted_key, b"Client Key").as_ref().to_vec();
        let stored_key_digest = digest::digest(&digest::SHA256, &client_key);
        let mut stored_key = stored_key_digest.as_ref().to_vec();

        let client_final_without_proof = format!("c=biws,r={combined_nonce}");
        let auth_message = format!(
            "{client_first_bare},{server_first_msg},{client_final_without_proof}"
        );
        let stored_hmac = hmac::Key::new(hmac::HMAC_SHA256, &stored_key);
        let client_sig = hmac::sign(&stored_hmac, auth_message.as_bytes());
        let mut client_proof: Vec<u8> = client_key
            .iter()
            .zip(client_sig.as_ref().iter())
            .map(|(a, b)| a ^ b)
            .collect();
        let client_final_msg = format!(
            "{client_final_without_proof},p={}",
            BASE64.encode(&client_proof)
        );

        let mut server_key = hmac::sign(&salted_key, b"Server Key").as_ref().to_vec();
        let server_hmac = hmac::Key::new(hmac::HMAC_SHA256, &server_key);
        let expected_sig = hmac::sign(&server_hmac, auth_message.as_bytes());

        salted_pw.zeroize();
        client_key.zeroize();
        stored_key.zeroize();
        server_key.zeroize();
        client_proof.zeroize();

        let cont_cmd = vec![
            ("saslContinue".into(), BsonValue::Int32(1)),
            ("conversationId".into(), conv_id.clone()),
            (
                "payload".into(),
                BsonValue::Binary {
                    subtype: 0,
                    data: client_final_msg.into_bytes(),
                },
            ),
        ];
        let cont_resp = self.check_command(auth_db, cont_cmd).await?;
        let server_final_bytes = match cont_resp.get("payload") {
            Some(BsonValue::Binary { data, .. }) => data,
            _ => return Err(AppError::Driver("SCRAM saslContinue missing payload".into())),
        };
        let server_final_msg = String::from_utf8_lossy(server_final_bytes).into_owned();
        let fkv = parse_scram_kv(&server_final_msg);
        let sig_b64 = fkv
            .iter()
            .find(|(k, _)| k == "v")
            .map(|(_, v)| v.as_str())
            .ok_or_else(|| AppError::Driver("SCRAM server final missing signature".into()))?;
        let server_sig = BASE64
            .decode(sig_b64)
            .map_err(|_| AppError::Driver("SCRAM invalid server signature base64".into()))?;
        if !constant_time_eq(&server_sig, expected_sig.as_ref()) {
            return Err(AppError::Driver("SCRAM server signature verification failed".into()));
        }

        if cont_resp.get("done").and_then(BsonValue::as_bool) != Some(true) {
            let final_cmd = vec![
                ("saslContinue".into(), BsonValue::Int32(1)),
                ("conversationId".into(), conv_id),
                (
                    "payload".into(),
                    BsonValue::Binary {
                        subtype: 0,
                        data: Vec::new(),
                    },
                ),
            ];
            let _ = self.check_command(auth_db, final_cmd).await?;
        }
        Ok(())
    }

    async fn close(&mut self) {
        self.stream.shutdown().await;
    }
}

async fn open_mongo_client(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<MongoClient, AppError> {
    let connect_host = if local_port.is_some() {
        "127.0.0.1"
    } else {
        config.host.trim()
    };
    let connect_port = local_port.unwrap_or(config.port);
    let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let tcp = tokio::time::timeout(timeout_dur, TcpStream::connect((connect_host, connect_port)))
        .await
        .map_err(|_| {
            AppError::Driver(format!(
                "MongoDB TCP connect timed out after {}s ({connect_host}:{connect_port})",
                timeout_dur.as_secs()
            ))
        })?
        .map_err(|e| {
            AppError::Driver(format!(
                "MongoDB TCP connect failed ({connect_host}:{connect_port}): {e}"
            ))
        })?;
    let _ = tcp.set_nodelay(true);

    let stream = match config.options.tls_mode {
        TlsMode::Disabled => MongoStream::Plain(tcp),
        TlsMode::Preferred | TlsMode::Required => {
            let connector = build_tls_connector(config)?;
            let sni_host = config.host.trim();
            let server_name = ServerName::try_from(sni_host.to_string()).map_err(|_| {
                AppError::InvalidInput(format!("Invalid TLS server name: {sni_host}"))
            })?;
            match tokio::time::timeout(timeout_dur, connector.connect(server_name, tcp)).await {
                Ok(Ok(tls)) => MongoStream::Tls(Box::new(tls)),
                Err(_) => {
                    return Err(AppError::Driver(format!(
                        "MongoDB TLS handshake timed out after {}s",
                        timeout_dur.as_secs()
                    )));
                }
                Ok(Err(err)) => {
                    let err_msg = err.to_string().to_ascii_lowercase();
                    let is_cert_error = err_msg.contains("certificate")
                        || err_msg.contains("unknown issuer")
                        || err_msg.contains("invalid peer")
                        || err_msg.contains("expired")
                        || err_msg.contains("self-signed");
                    if config.options.tls_mode == TlsMode::Required || is_cert_error {
                        return Err(AppError::Driver(format!("MongoDB TLS handshake failed: {err}")));
                    }
                    let retry_tcp = tokio::time::timeout(
                        timeout_dur,
                        TcpStream::connect((connect_host, connect_port)),
                    )
                    .await
                    .map_err(|_| AppError::Driver("MongoDB reconnect timed out".into()))?
                    .map_err(|e| AppError::Driver(format!("MongoDB reconnect failed: {e}")))?;
                    let _ = retry_tcp.set_nodelay(true);
                    MongoStream::Plain(retry_tcp)
                }
            }
        }
    };

    let mut client = MongoClient {
        stream,
        next_req_id: AtomicI32::new(1),
    };

    // Handshake hello
    let _ = client
        .check_command("admin", vec![("hello".into(), BsonValue::Int32(1))])
        .await?;

    // SCRAM-SHA-256 auth when username is non-empty
    let user = config.username.trim();
    if !user.is_empty() {
        let pw = config.password.as_deref().unwrap_or("");
        let primary_auth_db = "admin";
        if let Err(err) = client.authenticate_scram(primary_auth_db, user, pw).await {
            let fallback_db = config
                .database
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty() && !d.eq_ignore_ascii_case("admin"));
            if let Some(fb) = fallback_db {
                let err_str = err.to_string();
                if err_str.contains("error 18") || err_str.to_ascii_lowercase().contains("auth") {
                    client.authenticate_scram(fb, user, pw).await?;
                } else {
                    return Err(err);
                }
            } else {
                return Err(err);
            }
        }
    }

    Ok(client)
}

// ---------------------------------------------------------------------------
// Public Handle & Driver API
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct MongoHandle {
    pub config: Arc<ConnectionConfig>,
    pub local_port: Option<u16>,
    client: Arc<Mutex<Option<MongoClient>>>,
}

impl MongoHandle {
    async fn run_checked(
        &self,
        db: &str,
        cmd_entries: Vec<(String, BsonValue)>,
    ) -> Result<BsonValue, AppError> {
        let mut guard = self.client.lock().await;
        if guard.is_none() {
            *guard = Some(open_mongo_client(&self.config, self.local_port).await?);
        }
        let res = guard
            .as_mut()
            .unwrap()
            .check_command(db, cmd_entries.clone())
            .await;
        if res.is_err() {
            // Reconnect and retry only for idempotent read commands; never silently replay writes.
            let is_write = cmd_entries.first().is_some_and(|(k, _)| {
                matches!(
                    k.to_ascii_lowercase().as_str(),
                    "insert" | "update" | "delete" | "findandmodify" | "create" | "drop" | "dropdatabase"
                )
            });
            if let Err(ref e) = res {
                let s = e.to_string();
                if !s.contains("MongoDB error ") {
                    if let Some(mut old) = guard.take() {
                        old.close().await;
                    }
                    if is_write {
                        return res;
                    }
                    let mut fresh = open_mongo_client(&self.config, self.local_port).await?;
                    let retry = fresh.check_command(db, cmd_entries).await;
                    *guard = Some(fresh);
                    return retry;
                }
            }
        }
        res
    }

    pub async fn disconnect_all(&self) {
        if let Some(mut c) = self.client.lock().await.take() {
            c.close().await;
        }
    }
}

pub async fn connect(
    config: &ConnectionConfig,
    local_port: Option<u16>,
) -> Result<(MongoHandle, PingResult), AppError> {
    let started = Instant::now();
    let mut client = open_mongo_client(config, local_port).await?;
    let info = client
        .check_command("admin", vec![("buildInfo".into(), BsonValue::Int32(1))])
        .await;
    let version = match info {
        Ok(doc) => doc
            .get("version")
            .and_then(BsonValue::as_str)
            .map(|v| format!("MongoDB {v}"))
            .unwrap_or_else(|| "MongoDB".into()),
        Err(_) => "MongoDB".into(),
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    Ok((
        MongoHandle {
            config: Arc::new(config.clone()),
            local_port,
            client: Arc::new(Mutex::new(Some(client))),
        },
        PingResult {
            server_version: version,
            latency_ms,
        },
    ))
}

pub async fn ping_config(config: &ConnectionConfig) -> Result<PingResult, AppError> {
    let tunnel = crate::driver::tunnel::start_forwarder(config).await?;
    let local_port = tunnel.as_ref().map(|h| h.local_port);
    let timeout_dur =
        std::time::Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
    let res = tokio::time::timeout(timeout_dur, connect(config, local_port)).await;
    match res {
        Ok(Ok((handle, ping))) => {
            handle.disconnect_all().await;
            if let Some(t) = tunnel {
                t.shutdown().await;
            }
            Ok(ping)
        }
        Ok(Err(err)) => {
            if let Some(t) = tunnel {
                let t_err = t.last_error().await;
                t.shutdown().await;
                if let Some(te) = t_err {
                    return Err(AppError::Driver(format!("{te} (underlying: {err})")));
                }
            }
            Err(err)
        }
        Err(_) => {
            if let Some(t) = tunnel {
                let t_err = t.last_error().await;
                t.shutdown().await;
                if let Some(te) = t_err {
                    return Err(AppError::Driver(format!(
                        "{te} (timed out after {}s)",
                        timeout_dur.as_secs()
                    )));
                }
            }
            Err(AppError::Driver(format!(
                "MongoDB connection timed out after {}s",
                timeout_dur.as_secs()
            )))
        }
    }
}

pub async fn list_databases(handle: &MongoHandle) -> Result<Vec<String>, AppError> {
    let resp = handle
        .run_checked(
            "admin",
            vec![
                ("listDatabases".into(), BsonValue::Int32(1)),
                ("nameOnly".into(), BsonValue::Bool(true)),
            ],
        )
        .await?;
    let mut dbs = Vec::new();
    if let Some(BsonValue::Array(items)) = resp.get("databases") {
        for item in items {
            if let Some(name) = item.get("name").and_then(BsonValue::as_str) {
                dbs.push(name.to_string());
            }
        }
    }
    dbs.sort();
    Ok(dbs)
}

pub async fn create_database(
    handle: &MongoHandle,
    read_only: bool,
    name: &str,
) -> Result<(), AppError> {
    let db = validate_mongo_db_name(name)?;
    create_collection(handle, read_only, &db, "_init").await
}

pub async fn drop_database(
    handle: &MongoHandle,
    read_only: bool,
    name: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot drop database on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_db_name(name)?;
    if is_protected_database(&db) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop system MongoDB database: {db}"
        )));
    }
    handle
        .run_checked(&db, vec![("dropDatabase".into(), BsonValue::Int32(1))])
        .await?;
    Ok(())
}

pub async fn list_database_objects(
    handle: &MongoHandle,
    database: &str,
) -> Result<DatabaseObjects, AppError> {
    let db = validate_mongo_name(database, "database name")?;
    let resp = handle
        .run_checked(
            &db,
            vec![("listCollections".into(), BsonValue::Int32(1))],
        )
        .await?;
    let mut tables = Vec::new();
    let mut views = Vec::new();
    if let Some(BsonValue::Array(batch)) = resp.get("cursor").and_then(|c| c.get("firstBatch")) {
        for item in batch {
            let name = match item.get("name").and_then(BsonValue::as_str) {
                Some(n) => n.to_string(),
                None => continue,
            };
            let ctype = item.get("type").and_then(BsonValue::as_str).unwrap_or("collection");
            if ctype == "view" {
                views.push(TableInfo {
                    name,
                    table_type: "VIEW".into(),
                    engine: Some("MongoDB".into()),
                    table_rows: None,
                    comment: None,
                });
            } else {
                tables.push(TableInfo {
                    name,
                    table_type: "COLLECTION".into(),
                    engine: Some("MongoDB".into()),
                    table_rows: None,
                    comment: None,
                });
            }
        }
    }
    tables.sort_by(|a, b| a.name.cmp(&b.name));
    views.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(DatabaseObjects {
        tables,
        views,
        routines: Vec::new(),
    })
}

pub async fn list_table_columns(
    handle: &MongoHandle,
    database: &str,
    collection: &str,
) -> Result<Vec<ColumnInfo>, AppError> {
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let resp = handle
        .run_checked(
            &db,
            vec![
                ("find".into(), BsonValue::String(coll)),
                ("limit".into(), BsonValue::Int32(20)),
            ],
        )
        .await?;
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut types_by_field: std::collections::HashMap<String, HashSet<&'static str>> =
        std::collections::HashMap::new();
    let mut order = Vec::new();

    if let Some(BsonValue::Array(docs)) = resp.get("cursor").and_then(|c| c.get("firstBatch")) {
        for d in docs {
            if let Some(entries) = d.as_doc() {
                for (k, v) in entries {
                    let set = types_by_field.entry(k.clone()).or_insert_with(|| {
                        order.push(k.clone());
                        HashSet::new()
                    });
                    set.insert(v.type_name());
                }
            }
        }
    }
    for k in order {
        let mut ts: Vec<&str> = types_by_field[&k].iter().copied().collect();
        ts.sort();
        seen.push((k, ts.join(" | ")));
    }
    if !seen.iter().any(|(k, _)| k == "_id") {
        seen.insert(0, ("_id".into(), "objectId".into()));
    }
    Ok(seen
        .into_iter()
        .map(|(name, t)| ColumnInfo {
            column_key: if name == "_id" { "PRI".into() } else { String::new() },
            nullable: name != "_id",
            data_type: t.clone(),
            column_type: t,
            default_value: None,
            extra: String::new(),
            comment: String::new(),
            name,
        })
        .collect())
}

pub async fn list_table_indexes(
    handle: &MongoHandle,
    database: &str,
    collection: &str,
) -> Result<Vec<IndexInfo>, AppError> {
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let resp = handle
        .run_checked(
            &db,
            vec![("listIndexes".into(), BsonValue::String(coll))],
        )
        .await?;
    let mut out = Vec::new();
    if let Some(BsonValue::Array(items)) = resp.get("cursor").and_then(|c| c.get("firstBatch")) {
        for item in items {
            let name = item
                .get("name")
                .and_then(BsonValue::as_str)
                .unwrap_or("")
                .to_string();
            let unique = item.get("unique").and_then(BsonValue::as_bool).unwrap_or(false)
                || name == "_id_";
            let cols: Vec<String> = item
                .get("key")
                .and_then(BsonValue::as_doc)
                .map(|entries| entries.iter().map(|(k, _)| k.clone()).collect())
                .unwrap_or_default();
            out.push(IndexInfo {
                name,
                columns: cols,
                non_unique: !unique,
                index_type: "BTREE".into(),
            });
        }
    }
    Ok(out)
}

pub async fn get_table_ddl(
    handle: &MongoHandle,
    database: &str,
    collection: &str,
) -> Result<String, AppError> {
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let info = handle
        .run_checked(
            &db,
            vec![
                ("listCollections".into(), BsonValue::Int32(1)),
                (
                    "filter".into(),
                    doc(vec![("name", BsonValue::String(coll.clone()))]),
                ),
            ],
        )
        .await?;
    let coll_meta = info
        .get("cursor")
        .and_then(|c| c.get("firstBatch"))
        .and_then(|b| match b {
            BsonValue::Array(arr) => arr.first().map(bson_to_extjson),
            _ => None,
        })
        .unwrap_or(Value::Null);
    let idx_resp = handle
        .run_checked(&db, vec![("listIndexes".into(), BsonValue::String(coll))])
        .await
        .ok();
    let indexes = idx_resp
        .as_ref()
        .and_then(|r| r.get("cursor"))
        .and_then(|c| c.get("firstBatch"))
        .map(bson_to_extjson)
        .unwrap_or(Value::Array(Vec::new()));
    let summary = serde_json::json!({
        "collection": coll_meta,
        "indexes": indexes,
    });
    Ok(serde_json::to_string_pretty(&summary).unwrap_or_default())
}

pub async fn browse_table(
    handle: &MongoHandle,
    database: &str,
    collection: &str,
    page: u32,
    page_size: u32,
    filters: &[TableFilter],
    sort: Option<&TableSort>,
) -> Result<TablePageResponse, AppError> {
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, 500);
    let skip = (safe_page as i64 - 1) * (safe_size as i64);

    let mut filter_entries = Vec::new();
    for f in filters {
        let col = f.column.trim();
        if col.is_empty()
            || col.starts_with('$')
            || col.contains(".$")
            || col.contains('\0')
        {
            return Err(AppError::InvalidInput(format!(
                "Invalid MongoDB filter field name: '{col}'"
            )));
        }
        let val = f.value.as_deref().unwrap_or("");
        let cond = match f.op {
            FilterOp::IsNull => BsonValue::Null,
            FilterOp::IsNotNull => doc(vec![("$ne", BsonValue::Null)]),
            FilterOp::Eq => BsonValue::String(val.to_string()),
            FilterOp::Neq => doc(vec![("$ne", BsonValue::String(val.to_string()))]),
            FilterOp::Gt => doc(vec![("$gt", BsonValue::String(val.to_string()))]),
            FilterOp::Gte => doc(vec![("$gte", BsonValue::String(val.to_string()))]),
            FilterOp::Lt => doc(vec![("$lt", BsonValue::String(val.to_string()))]),
            FilterOp::Lte => doc(vec![("$lte", BsonValue::String(val.to_string()))]),
            FilterOp::Contains => BsonValue::Regex {
                pattern: regex_escape(val),
                options: "i".into(),
            },
            FilterOp::StartsWith => BsonValue::Regex {
                pattern: format!("^{}", regex_escape(val)),
                options: "i".into(),
            },
        };
        filter_entries.push((col.to_string(), cond));
    }

    let mut cmd = vec![
        ("find".into(), BsonValue::String(coll.clone())),
        ("filter".into(), BsonValue::Document(filter_entries)),
        ("skip".into(), BsonValue::Int64(skip)),
        ("limit".into(), BsonValue::Int32(safe_size as i32)),
    ];
    if let Some(s) = sort {
        let scol = s.column.trim();
        if scol.is_empty() || scol.starts_with('$') || scol.contains(".$") || scol.contains('\0') {
            return Err(AppError::InvalidInput(format!(
                "Invalid MongoDB sort field name: '{scol}'"
            )));
        }
        let dir = match s.direction {
            SortDirection::Asc => 1,
            SortDirection::Desc => -1,
        };
        cmd.push((
            "sort".into(),
            BsonValue::Document(vec![(s.column.clone(), BsonValue::Int32(dir))]),
        ));
    }

    let started = Instant::now();
    let resp = handle.run_checked(&db, cmd).await?;
    let duration_ms = started.elapsed().as_millis() as u64;

    let docs = match resp.get("cursor").and_then(|c| c.get("firstBatch")) {
        Some(BsonValue::Array(arr)) => arr.as_slice(),
        _ => &[],
    };

    let mut col_names: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for d in docs {
        if let Some(entries) = d.as_doc() {
            for (k, _) in entries {
                if seen.insert(k.clone()) {
                    col_names.push(k.clone());
                }
            }
        }
    }
    let columns: Vec<ColumnMeta> = col_names
        .iter()
        .map(|name| ColumnMeta {
            name: name.clone(),
            data_type: "bson".into(),
            nullable: name != "_id",
            table: coll.clone(),
        })
        .collect();
    let rows: Vec<Vec<CellValue>> = docs
        .iter()
        .map(|d| {
            col_names
                .iter()
                .map(|col| d.get(col).map(bson_to_cell).unwrap_or(CellValue::Null))
                .collect()
        })
        .collect();

    Ok(TablePageResponse {
        database: db,
        schema: None,
        table: coll,
        page: safe_page,
        page_size: safe_size,
        has_more: rows.len() >= safe_size as usize,
        total_rows: None,
        primary_key_columns: vec!["_id".into()],
        result: QueryResultSet {
            statement_index: 0,
            columns,
            rows,
            affected_rows: 0,
            last_insert_id: None,
            duration_ms,
            truncated: false,
        },
    })
}

fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if "\\.^$*+?()[]{}|".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub async fn find_documents(
    handle: &MongoHandle,
    database: &str,
    collection: &str,
    filter_json: &str,
    sort_json: &str,
    projection_json: &str,
    skip: u64,
    limit: u32,
) -> Result<MongoFindResponse, AppError> {
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let filter_doc = parse_json_doc(filter_json, "filter")?;
    let sort_doc = parse_json_doc(sort_json, "sort")?;
    let proj_doc = parse_json_doc(projection_json, "projection")?;
    let safe_limit = limit.clamp(1, 500);

    let mut cmd = vec![
        ("find".into(), BsonValue::String(coll.clone())),
        ("filter".into(), BsonValue::Document(filter_doc.clone())),
        ("skip".into(), BsonValue::Int64(skip as i64)),
        ("limit".into(), BsonValue::Int32((safe_limit + 1) as i32)),
    ];
    if !sort_doc.is_empty() {
        cmd.push(("sort".into(), BsonValue::Document(sort_doc)));
    }
    if !proj_doc.is_empty() {
        cmd.push(("projection".into(), BsonValue::Document(proj_doc)));
    }

    let started = Instant::now();
    let resp = handle.run_checked(&db, cmd).await?;
    let duration_ms = started.elapsed().as_millis() as u64;

    let mut documents_json = Vec::new();
    let mut has_more = false;
    if let Some(BsonValue::Array(arr)) = resp.get("cursor").and_then(|c| c.get("firstBatch")) {
        if arr.len() > safe_limit as usize {
            has_more = true;
        }
        for d in arr.iter().take(safe_limit as usize) {
            let ext = bson_to_extjson(d);
            documents_json.push(serde_json::to_string_pretty(&ext).unwrap_or_default());
        }
    }

    let total_count = handle
        .run_checked(
            &db,
            vec![
                ("count".into(), BsonValue::String(coll)),
                ("query".into(), BsonValue::Document(filter_doc)),
            ],
        )
        .await
        .ok()
        .and_then(|r| r.get("n").and_then(BsonValue::as_i64))
        .map(|n| n.max(0) as u64);

    Ok(MongoFindResponse {
        documents_json,
        total_count,
        duration_ms,
        has_more,
    })
}

pub async fn insert_document(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    doc_json: &str,
) -> Result<String, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Insert is blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let mut entries = parse_json_doc(doc_json, "document")?;
    let id_val = if let Some((_, existing)) = entries.iter().find(|(k, _)| k == "_id") {
        existing.clone()
    } else {
        let mut oid = [0u8; 12];
        let ts = (Utc::now().timestamp() as u32).to_be_bytes();
        oid[0..4].copy_from_slice(&ts);
        let _ = SystemRandom::new().fill(&mut oid[4..12]);
        let v = BsonValue::ObjectId(oid);
        entries.insert(0, ("_id".into(), v.clone()));
        v
    };
    handle
        .run_checked(
            &db,
            vec![
                ("insert".into(), BsonValue::String(coll)),
                (
                    "documents".into(),
                    BsonValue::Array(vec![BsonValue::Document(entries)]),
                ),
            ],
        )
        .await?;
    Ok(serde_json::to_string(&bson_to_extjson(&id_val)).unwrap_or_default())
}

pub async fn update_document(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    id_json: &str,
    replacement_json: &str,
) -> Result<u64, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Update is blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let id_val: Value = serde_json::from_str(id_json.trim())
        .map_err(|e| AppError::InvalidInput(format!("Invalid _id JSON: {e}")))?;
    let id_bson = extjson_to_bson(&id_val)?;
    let mut repl = parse_json_doc(replacement_json, "replacement document")?;
    if !repl.iter().any(|(k, _)| k == "_id") {
        repl.insert(0, ("_id".into(), id_bson.clone()));
    }
    let resp = handle
        .run_checked(
            &db,
            vec![
                ("update".into(), BsonValue::String(coll)),
                (
                    "updates".into(),
                    BsonValue::Array(vec![doc(vec![
                        ("q", doc(vec![("_id", id_bson)])),
                        ("u", BsonValue::Document(repl)),
                        ("multi", BsonValue::Bool(false)),
                        ("upsert", BsonValue::Bool(false)),
                    ])]),
                ),
            ],
        )
        .await?;
    Ok(resp
        .get("nModified")
        .and_then(BsonValue::as_i64)
        .unwrap_or(0)
        .max(0) as u64)
}

pub async fn delete_documents(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    ids_json: &[String],
) -> Result<u64, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Delete is blocked on read-only MongoDB connection".into(),
        ));
    }
    if ids_json.is_empty() {
        return Ok(0);
    }
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let mut ids = Vec::with_capacity(ids_json.len());
    for raw in ids_json {
        let v: Value = serde_json::from_str(raw.trim())
            .map_err(|e| AppError::InvalidInput(format!("Invalid _id JSON: {e}")))?;
        ids.push(extjson_to_bson(&v)?);
    }
    let resp = handle
        .run_checked(
            &db,
            vec![
                ("delete".into(), BsonValue::String(coll)),
                (
                    "deletes".into(),
                    BsonValue::Array(vec![doc(vec![
                        ("q", doc(vec![("_id", doc(vec![("$in", BsonValue::Array(ids))]))])),
                        ("limit", BsonValue::Int32(0)),
                    ])]),
                ),
            ],
        )
        .await?;
    Ok(resp.get("n").and_then(BsonValue::as_i64).unwrap_or(0).max(0) as u64)
}

pub async fn create_collection(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Create collection is blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    handle
        .run_checked(&db, vec![("create".into(), BsonValue::String(coll))])
        .await?;
    Ok(())
}

pub async fn drop_collection(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Drop collection is blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    handle
        .run_checked(&db, vec![("drop".into(), BsonValue::String(coll))])
        .await?;
    Ok(())
}

pub async fn aggregate(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    pipeline_json: &str,
    max_docs: u32,
) -> Result<MongoCommandResponse, AppError> {
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let val: Value = serde_json::from_str(pipeline_json.trim())
        .map_err(|e| AppError::InvalidInput(format!("Invalid aggregation pipeline JSON: {e}")))?;
    let bson = extjson_to_bson(&val)?;
    let BsonValue::Array(stages) = bson else {
        return Err(AppError::InvalidInput(
            "Aggregation pipeline must be a JSON array".into(),
        ));
    };
    if read_only && pipeline_has_writes(&stages) {
        return Err(AppError::InvalidInput(
            "$out and $merge stages are blocked on read-only MongoDB connection".into(),
        ));
    }
    let started = Instant::now();
    let resp = handle
        .run_checked(
            &db,
            vec![
                ("aggregate".into(), BsonValue::String(coll)),
                ("pipeline".into(), BsonValue::Array(stages)),
                (
                    "cursor".into(),
                    doc(vec![("batchSize", BsonValue::Int32(max_docs.clamp(1, 500) as i32))]),
                ),
            ],
        )
        .await?;
    let duration_ms = started.elapsed().as_millis() as u64;
    let docs = resp
        .get("cursor")
        .and_then(|c| c.get("firstBatch"))
        .map(bson_to_extjson)
        .unwrap_or(Value::Array(Vec::new()));
    Ok(MongoCommandResponse {
        result_json: serde_json::to_string_pretty(&docs).unwrap_or_default(),
        duration_ms,
    })
}

pub async fn run_command(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    command_json: &str,
    confirm_destructive: bool,
) -> Result<MongoCommandResponse, AppError> {
    let db = validate_mongo_db_name(database)?;
    let mut entries = parse_command_doc(command_json)?;
    // Strip any user-supplied $db to prevent cross-database execution spoofing.
    entries.retain(|(k, _)| k != "$db");
    let Some((cmd_name, _)) = entries.first() else {
        return Err(AppError::InvalidInput("MongoDB command document is empty".into()));
    };
    let lower_cmd = cmd_name.to_ascii_lowercase();
    if lower_cmd == "dropdatabase" && is_protected_database(&db) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop system MongoDB database: {db}"
        )));
    }
    if lower_cmd == "aggregate" {
        if let Some((_, BsonValue::Array(stages))) = entries.iter().find(|(k, _)| k == "pipeline") {
            if pipeline_has_writes(stages) {
                if read_only {
                    return Err(AppError::InvalidInput(
                        "$out and $merge stages are blocked on read-only MongoDB connection".into(),
                    ));
                }
                if !confirm_destructive {
                    return Err(AppError::InvalidInput(
                        "Aggregation with $out or $merge requires confirmation".into(),
                    ));
                }
            }
        }
    }
    if lower_cmd == "validate" && read_only {
        let has_repair = entries
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("repair") && matches!(v, BsonValue::Bool(true)));
        if has_repair {
            return Err(AppError::InvalidInput(
                "validate with repair:true is blocked on read-only MongoDB connection".into(),
            ));
        }
    }
    if lower_cmd == "explain" && read_only {
        if let Some((_, BsonValue::Document(inner))) = entries.iter().find(|(k, _)| k == "explain") {
            for (k, v) in inner {
                let lk = k.to_ascii_lowercase();
                if lk == "pipeline" {
                    if let BsonValue::Array(stages) = v {
                        if pipeline_has_writes(stages) {
                            return Err(AppError::InvalidInput(
                                "EXPLAIN on $out/$merge aggregation is blocked in read-only mode"
                                    .into(),
                            ));
                        }
                    }
                } else if lk == "out" && lk != "ok" {
                    return Err(AppError::InvalidInput(
                        "EXPLAIN on mapReduce with 'out' is blocked on read-only MongoDB connection"
                            .into(),
                    ));
                } else if matches!(
                    lk.as_str(),
                    "insert" | "update" | "delete" | "findandmodify" | "drop" | "dropdatabase" | "mapreduce"
                ) {
                    return Err(AppError::InvalidInput(format!(
                        "EXPLAIN on write command '{k}' is blocked on read-only MongoDB connection"
                    )));
                }
            }
        }
    }
    if read_only && !is_read_only_command(&lower_cmd) {
        return Err(AppError::InvalidInput(format!(
            "Command '{cmd_name}' is blocked on read-only MongoDB connection"
        )));
    }
    if is_destructive_command(&lower_cmd) && !confirm_destructive {
        return Err(AppError::InvalidInput(format!(
            "Destructive MongoDB command '{cmd_name}' requires confirmation"
        )));
    }
    let started = Instant::now();
    let resp = handle.run_checked(&db, entries).await?;
    let duration_ms = started.elapsed().as_millis() as u64;
    Ok(MongoCommandResponse {
        result_json: serde_json::to_string_pretty(&bson_to_extjson(&resp)).unwrap_or_default(),
        duration_ms,
    })
}

pub async fn table_maintenance(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    action: &TableMaintenanceAction,
) -> Result<String, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Maintenance operations are blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_name(database, "database name")?;
    let coll = validate_mongo_name(collection, "collection name")?;
    match action {
        TableMaintenanceAction::DropTable | TableMaintenanceAction::DropView => {
            drop_collection(handle, read_only, &db, &coll).await?;
            Ok(format!("db.getCollection({coll:?}).drop()"))
        }
        TableMaintenanceAction::Truncate => {
            handle
                .run_checked(
                    &db,
                    vec![
                        ("delete".into(), BsonValue::String(coll.clone())),
                        (
                            "deletes".into(),
                            BsonValue::Array(vec![doc(vec![
                                ("q", BsonValue::Document(Vec::new())),
                                ("limit", BsonValue::Int32(0)),
                            ])]),
                        ),
                    ],
                )
                .await?;
            Ok(format!("db.getCollection({coll:?}).deleteMany({{}})"))
        }
        TableMaintenanceAction::Rename { new_name } => {
            let new_coll = validate_mongo_name(new_name, "new collection name")?;
            handle
                .run_checked(
                    "admin",
                    vec![
                        ("renameCollection".into(), BsonValue::String(format!("{db}.{coll}"))),
                        ("to".into(), BsonValue::String(format!("{db}.{new_coll}"))),
                    ],
                )
                .await?;
            Ok(format!("db.getCollection({coll:?}).renameCollection({new_coll:?})"))
        }
        TableMaintenanceAction::Duplicate { .. } => Err(AppError::InvalidInput(
            "Collection duplication is not supported for MongoDB".into(),
        )),
    }
}

pub async fn list_processlist(handle: &MongoHandle) -> Result<Vec<ProcessInfo>, AppError> {
    let resp = handle
        .run_checked(
            "admin",
            vec![
                ("currentOp".into(), BsonValue::Int32(1)),
                ("active".into(), BsonValue::Bool(true)),
            ],
        )
        .await?;
    let mut out = Vec::new();
    if let Some(BsonValue::Array(ops)) = resp.get("inprog") {
        for op in ops {
            let id = op.get("opid").and_then(BsonValue::as_i64).unwrap_or(0) as u64;
            let host = op.get("client").and_then(BsonValue::as_str).unwrap_or("").to_string();
            let db = op.get("ns").and_then(BsonValue::as_str).map(str::to_string);
            let command = op.get("op").and_then(BsonValue::as_str).unwrap_or("").to_string();
            let time = op.get("secs_running").and_then(BsonValue::as_i64).unwrap_or(0);
            let desc = op.get("desc").and_then(BsonValue::as_str).map(str::to_string);
            let info = op
                .get("command")
                .map(|c| serde_json::to_string(&bson_to_extjson(c)).unwrap_or_default());
            out.push(ProcessInfo {
                id,
                user: String::new(),
                host,
                db,
                command,
                time,
                state: desc,
                info,
            });
        }
    }
    Ok(out)
}

pub async fn kill_session(
    handle: &MongoHandle,
    read_only: bool,
    target_id: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Cannot kill operations on read-only MongoDB connection".into(),
        ));
    }
    let op_id = target_id
        .trim()
        .parse::<i64>()
        .map_err(|_| AppError::InvalidInput(format!("Invalid MongoDB opid: {target_id}")))?;
    handle
        .run_checked(
            "admin",
            vec![
                ("killOp".into(), BsonValue::Int32(1)),
                ("op".into(), BsonValue::Int64(op_id)),
            ],
        )
        .await?;
    Ok(())
}

pub async fn create_index(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    keys_json: &str,
    unique: bool,
    name: Option<&str>,
) -> Result<String, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Create index is blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_db_name(database)?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let key_entries = parse_command_doc(keys_json)?;
    if key_entries.is_empty() {
        return Err(AppError::InvalidInput(
            "Index keys document cannot be empty".into(),
        ));
    }
    let idx_name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            key_entries
                .iter()
                .map(|(k, v)| format!("{k}_{}", v.as_i64().unwrap_or(1)))
                .collect::<Vec<_>>()
                .join("_")
        });
    let mut spec = vec![
        ("key".into(), BsonValue::Document(key_entries)),
        ("name".into(), BsonValue::String(idx_name.clone())),
    ];
    if unique {
        spec.push(("unique".into(), BsonValue::Bool(true)));
    }
    handle
        .run_checked(
            &db,
            vec![
                ("createIndexes".into(), BsonValue::String(coll)),
                ("indexes".into(), BsonValue::Array(vec![BsonValue::Document(spec)])),
            ],
        )
        .await?;
    Ok(idx_name)
}

pub async fn drop_index(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    index_name: &str,
) -> Result<(), AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Drop index is blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_db_name(database)?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let idx = validate_mongo_name(index_name, "index name")?;
    if idx == "_id_" || idx == "*" {
        return Err(AppError::InvalidInput(format!(
            "Refusing to drop protected MongoDB index: {idx}"
        )));
    }
    handle
        .run_checked(
            &db,
            vec![
                ("dropIndexes".into(), BsonValue::String(coll)),
                ("index".into(), BsonValue::String(idx)),
            ],
        )
        .await?;
    Ok(())
}

pub async fn export_collection(
    handle: &MongoHandle,
    database: &str,
    collection: &str,
    output_path: &Path,
    format: &str,
    filter_json: Option<&str>,
) -> Result<MongoTransferResult, AppError> {
    use std::io::Write;
    validate_output_path(output_path)?;
    let out_str = output_path.to_string_lossy();
    if out_str.is_empty() || out_str.contains('\0') {
        return Err(AppError::InvalidInput("Invalid export output path".into()));
    }
    let db = validate_mongo_db_name(database)?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let fmt = format.trim().to_ascii_lowercase();
    if fmt != "json" && fmt != "ndjson" {
        return Err(AppError::InvalidInput(format!(
            "Unsupported MongoDB export format: {format} (expected json or ndjson)"
        )));
    }
    let filter_doc = parse_json_doc(filter_json.unwrap_or(""), "filter")?;
    let started = Instant::now();
    let out_buf = output_path.to_path_buf();
    let is_json = fmt == "json";
    let mut writer = tokio::task::spawn_blocking(move || -> Result<std::io::BufWriter<std::fs::File>, AppError> {
        let file = std::fs::File::create(&out_buf)?;
        let mut w = std::io::BufWriter::new(file);
        if is_json {
            w.write_all(b"[\n")?;
        }
        Ok(w)
    })
    .await
    .map_err(|e| AppError::Storage(format!("Mongo export init failed: {e}")))??;

    let mut last_id: Option<BsonValue> = None;
    let mut row_count = 0u64;
    let batch_size = 500i32;

    loop {
        // Keyset pagination on _id avoids O(N^2) skip scans on large collections.
        let effective_filter = match last_id.clone() {
            Some(prev_id) if !filter_doc.is_empty() => vec![(
                "$and".to_string(),
                BsonValue::Array(vec![
                    BsonValue::Document(filter_doc.clone()),
                    doc(vec![("_id", doc(vec![("$gt", prev_id)]))]),
                ]),
            )],
            Some(prev_id) => vec![("_id".to_string(), doc(vec![("$gt", prev_id)]))],
            None => filter_doc.clone(),
        };
        let resp = handle
            .run_checked(
                &db,
                vec![
                    ("find".into(), BsonValue::String(coll.clone())),
                    ("filter".into(), BsonValue::Document(effective_filter)),
                    (
                        "sort".into(),
                        BsonValue::Document(vec![("_id".into(), BsonValue::Int32(1))]),
                    ),
                    ("limit".into(), BsonValue::Int32(batch_size)),
                ],
            )
            .await?;
        let batch = match resp.get("cursor").and_then(|c| c.get("firstBatch")) {
            Some(BsonValue::Array(arr)) => arr,
            _ => break,
        };
        if batch.is_empty() {
            break;
        }
        let mut buf = Vec::with_capacity(batch.len() * 128);
        let batch_len = batch.len();
        let mut batch_last_id: Option<BsonValue> = None;
        for d in batch {
            if let Some(id_val) = d.get("_id") {
                batch_last_id = Some(id_val.clone());
            }
            let ext = bson_to_extjson(d);
            let line = serde_json::to_string(&ext).unwrap_or_default();
            if is_json {
                if row_count > 0 {
                    buf.extend_from_slice(b",\n");
                }
                buf.extend_from_slice(line.as_bytes());
            } else {
                buf.extend_from_slice(line.as_bytes());
                buf.push(b'\n');
            }
            row_count += 1;
        }
        writer = tokio::task::spawn_blocking(move || -> Result<std::io::BufWriter<std::fs::File>, AppError> {
            writer.write_all(&buf)?;
            Ok(writer)
        })
        .await
        .map_err(|e| AppError::Storage(format!("Mongo export write failed: {e}")))??;

        if batch_len < batch_size as usize || batch_last_id.is_none() {
            break;
        }
        last_id = batch_last_id;
    }

    let meta_path = output_path.to_path_buf();
    let bytes_processed = tokio::task::spawn_blocking(move || -> Result<u64, AppError> {
        if is_json {
            writer.write_all(b"\n]\n")?;
        }
        writer.flush()?;
        Ok(std::fs::metadata(&meta_path).map(|m| m.len()).unwrap_or(0))
    })
    .await
    .map_err(|e| AppError::Storage(format!("Mongo export finalize failed: {e}")))??;
    Ok(MongoTransferResult {
        row_count,
        bytes_processed,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn import_collection(
    handle: &MongoHandle,
    read_only: bool,
    database: &str,
    collection: &str,
    input_path: &Path,
    format: &str,
) -> Result<MongoTransferResult, AppError> {
    if read_only {
        return Err(AppError::InvalidInput(
            "Import is blocked on read-only MongoDB connection".into(),
        ));
    }
    let db = validate_mongo_db_name(database)?;
    let coll = validate_mongo_name(collection, "collection name")?;
    let in_path = input_path.to_path_buf();
    let (raw, file_bytes) = tokio::task::spawn_blocking(move || -> Result<(String, u64), AppError> {
        let meta = std::fs::metadata(&in_path)
            .map_err(|e| AppError::InvalidInput(format!("Failed to read import file: {e}")))?;
        if !meta.is_file() {
            return Err(AppError::InvalidInput(
                "Import path must be a regular file".into(),
            ));
        }
        let len = meta.len();
        if len > 64 * 1024 * 1024 {
            return Err(AppError::InvalidInput(
                "MongoDB import file exceeds 64 MB limit".into(),
            ));
        }
        Ok((std::fs::read_to_string(&in_path)?, len))
    })
    .await
    .map_err(|e| AppError::Storage(format!("Mongo import read failed: {e}")))??;
    let fmt = format.trim().to_ascii_lowercase();
    let started = Instant::now();
    let mut docs: Vec<BsonValue> = Vec::new();
    match fmt.as_str() {
        "json" => {
            let val: Value = serde_json::from_str(raw.trim())
                .map_err(|e| AppError::InvalidInput(format!("Invalid JSON array file: {e}")))?;
            match val {
                Value::Array(items) => {
                    for item in items {
                        let b = extjson_to_bson(&item)?;
                        if !matches!(b, BsonValue::Document(_)) {
                            return Err(AppError::InvalidInput(
                                "Every item in JSON array must be an object".into(),
                            ));
                        }
                        docs.push(b);
                    }
                }
                Value::Object(_) => {
                    docs.push(extjson_to_bson(&val)?);
                }
                _ => {
                    return Err(AppError::InvalidInput(
                        "JSON import file must contain an object or array of objects".into(),
                    ));
                }
            }
        }
        "ndjson" => {
            for (idx, line) in raw.lines().enumerate() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let val: Value = serde_json::from_str(t).map_err(|e| {
                    AppError::InvalidInput(format!("Invalid NDJSON line {}: {e}", idx + 1))
                })?;
                let b = extjson_to_bson(&val)?;
                if !matches!(b, BsonValue::Document(_)) {
                    return Err(AppError::InvalidInput(format!(
                        "NDJSON line {} must be a JSON object",
                        idx + 1
                    )));
                }
                docs.push(b);
            }
        }
        _ => {
            return Err(AppError::InvalidInput(format!(
                "Unsupported MongoDB import format: {format} (expected json or ndjson)"
            )));
        }
    }

    fn estimate_bson_size(val: &BsonValue) -> usize {
        match val {
            BsonValue::Double(_)
            | BsonValue::Int64(_)
            | BsonValue::DateTime(_)
            | BsonValue::Timestamp { .. } => 8,
            BsonValue::Int32(_) => 4,
            BsonValue::Bool(_) => 1,
            BsonValue::Null | BsonValue::MinKey | BsonValue::MaxKey => 0,
            BsonValue::ObjectId(_) => 12,
            BsonValue::Decimal128(_) => 16,
            BsonValue::String(s) => 5 + s.len(),
            BsonValue::Binary { data: b, .. } => 5 + b.len(),
            BsonValue::Regex {
                pattern: p,
                options: o,
            } => p.len() + o.len() + 2,
            BsonValue::Document(entries) => {
                5 + entries
                    .iter()
                    .map(|(k, v)| k.len() + 2 + estimate_bson_size(v))
                    .sum::<usize>()
            }
            BsonValue::Array(items) => {
                5 + items
                    .iter()
                    .map(|v| 6 + estimate_bson_size(v))
                    .sum::<usize>()
            }
        }
    }

    const MAX_BATCH_DOCS: usize = 500;
    const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
    let mut row_count = 0u64;
    let mut batch: Vec<BsonValue> = Vec::new();
    let mut batch_bytes = 0usize;
    for doc in docs {
        let doc_bytes = estimate_bson_size(&doc);
        if !batch.is_empty()
            && (batch.len() >= MAX_BATCH_DOCS || batch_bytes + doc_bytes > MAX_BATCH_BYTES)
        {
            let count = batch.len() as u64;
            handle
                .run_checked(
                    &db,
                    vec![
                        ("insert".into(), BsonValue::String(coll.clone())),
                        ("documents".into(), BsonValue::Array(std::mem::take(&mut batch))),
                    ],
                )
                .await?;
            row_count += count;
            batch_bytes = 0;
        }
        batch_bytes += doc_bytes;
        batch.push(doc);
    }
    if !batch.is_empty() {
        let count = batch.len() as u64;
        handle
            .run_checked(
                &db,
                vec![
                    ("insert".into(), BsonValue::String(coll.clone())),
                    ("documents".into(), BsonValue::Array(batch)),
                ],
            )
            .await?;
        row_count += count;
    }

    Ok(MongoTransferResult {
        row_count,
        bytes_processed: file_bytes,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn bson_and_extjson_round_trip_all_types() {
        let oid = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let dec = encode_decimal128_str("-12345.6789").unwrap();
        assert_eq!(decimal128_to_string(&dec), "-12345.6789");

        let original = vec![
            ("_id".into(), BsonValue::ObjectId(oid)),
            ("name".into(), BsonValue::String("DbCat".into())),
            ("active".into(), BsonValue::Bool(true)),
            ("count".into(), BsonValue::Int32(42)),
            ("big".into(), BsonValue::Int64(9_007_199_254_740_993)),
            ("price".into(), BsonValue::Decimal128(dec)),
            ("pi".into(), BsonValue::Double(3.25)),
            ("ts".into(), BsonValue::DateTime(1_700_000_000_000)),
            ("bin".into(), BsonValue::Binary { subtype: 0, data: vec![0xDE, 0xAD] }),
            ("rx".into(), BsonValue::Regex { pattern: "^foo".into(), options: "i".into() }),
            ("empty".into(), BsonValue::Null),
            ("tags".into(), BsonValue::Array(vec![BsonValue::String("a".into())])),
        ];
        let encoded = encode_bson_doc(&original).unwrap();
        let (decoded, consumed) = decode_bson_doc(&encoded).unwrap();
        assert_eq!(consumed, encoded.len());
        assert_eq!(decoded, original);

        let ejson = bson_to_extjson(&BsonValue::Document(decoded));
        let back = extjson_to_bson(&ejson).unwrap();
        let BsonValue::Document(mut back_entries) = back else {
            panic!("expected Document");
        };
        let mut expected_entries = original;
        back_entries.sort_by(|a, b| a.0.cmp(&b.0));
        expected_entries.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(back_entries, expected_entries);
    }

    #[test]
    fn guards_and_scram_helpers() {
        assert!(is_protected_database("admin"));
        assert!(is_protected_database("LOCAL"));
        assert!(!is_protected_database("myapp"));
        assert!(is_read_only_command("find"));
        assert!(is_read_only_command("listCollections"));
        assert!(!is_read_only_command("insert"));
        assert!(is_destructive_command("dropDatabase"));
        assert!(is_destructive_command("delete"));
        assert!(!is_destructive_command("ping"));
        assert_eq!(scram_escape_username("a=b,c"), "a=3Db=2Cc");
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(pipeline_has_writes(&[doc(vec![("$out", BsonValue::String("x".into()))])]));
        assert!(!pipeline_has_writes(&[doc(vec![("$limit", BsonValue::Int32(5))])]));
    }

    #[test]
    fn preserves_command_first_key_and_validates_names_and_decimals() {
        // BTreeMap would alphabetically sort "filter" before "find" and "comment" before "drop"
        let raw_find = r#"{ "find": "users", "filter": { "a": 1 } }"#;
        assert_eq!(
            extract_top_level_json_first_key(raw_find).as_deref(),
            Some("find")
        );
        let find_entries = parse_command_doc(raw_find).unwrap();
        assert_eq!(find_entries[0].0, "find");

        let raw_drop = r#"{ "drop": "users", "comment": "cleanup" }"#;
        let drop_entries = parse_command_doc(raw_drop).unwrap();
        assert_eq!(drop_entries[0].0, "drop");
        assert!(is_destructive_command(&drop_entries[0].0));

        // Escaped key edge case
        assert_eq!(
            extract_top_level_json_first_key(r#" { "a\"b" : 1 } "#).as_deref(),
            Some("a\"b")
        );

        // Database name validation
        assert!(validate_mongo_db_name("app_db").is_ok());
        assert!(validate_mongo_db_name("").is_err());
        assert!(validate_mongo_db_name("bad.name").is_err());
        assert!(validate_mongo_db_name("bad/name").is_err());
        assert!(validate_mongo_db_name("bad$name").is_err());
        assert!(validate_mongo_db_name(&"a".repeat(64)).is_err());

        // Decimal128 scientific notation, NaN, Infinity, and overflow rejection
        assert_eq!(decimal128_to_string(&encode_decimal128_str("NaN").unwrap()), "NaN");
        assert_eq!(
            decimal128_to_string(&encode_decimal128_str("Infinity").unwrap()),
            "Infinity"
        );
        assert_eq!(
            decimal128_to_string(&encode_decimal128_str("-Infinity").unwrap()),
            "-Infinity"
        );
        assert_eq!(
            decimal128_to_string(&encode_decimal128_str("1.25e-2").unwrap()),
            "0.0125"
        );
        assert!(encode_decimal128_str("9".repeat(35).as_str()).is_err());
        assert!(encode_decimal128_str("1e9999").is_err());
        assert!(encode_decimal128_str("not_a_num").is_err());

        // Compound index key ordering preservation (2-key and 3+ key with nested objects)
        let idx_keys = parse_command_doc(r#"{ "z_field": -1, "a_field": 1 }"#).unwrap();
        assert_eq!(idx_keys[0].0, "z_field");
        assert_eq!(idx_keys[1].0, "a_field");

        let idx3 = parse_command_doc(
            r#"{ "z": -1, "m": { "inner_b": 1, "inner_a": 2 }, "a": [1, {"x": 3}], "b": 1 }"#,
        )
        .unwrap();
        let keys3: Vec<&str> = idx3.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys3, vec!["z", "m", "a", "b"]);
    }

    #[tokio::test]
    async fn mock_op_msg_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            for reply in [
                doc(vec![("isWritablePrimary", BsonValue::Bool(true)), ("ok", BsonValue::Double(1.0))]),
                doc(vec![("version", BsonValue::String("8.0.0".into())), ("ok", BsonValue::Double(1.0))]),
                doc(vec![
                    (
                        "databases",
                        BsonValue::Array(vec![doc(vec![("name", BsonValue::String("admin".into()))])]),
                    ),
                    ("ok", BsonValue::Double(1.0)),
                ]),
            ] {
                let mut hdr = [0u8; 16];
                sock.read_exact(&mut hdr).await.unwrap();
                let len = i32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
                let req_id = i32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                let mut body = vec![0u8; len - 16];
                sock.read_exact(&mut body).await.unwrap();

                let BsonValue::Document(entries) = reply else { unreachable!() };
                let rdoc = encode_bson_doc(&entries).unwrap();
                let total = 16 + 4 + 1 + rdoc.len();
                let mut out = Vec::with_capacity(total);
                out.extend_from_slice(&(total as i32).to_le_bytes());
                out.extend_from_slice(&2i32.to_le_bytes());
                out.extend_from_slice(&req_id.to_le_bytes());
                out.extend_from_slice(&OP_MSG.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.push(0);
                out.extend_from_slice(&rdoc);
                sock.write_all(&out).await.unwrap();
            }
        });

        let cfg = ConnectionConfig {
            id: "mock-mongo".into(),
            db_type: crate::driver::DbType::Mongo,
            host: "127.0.0.1".into(),
            port,
            username: String::new(),
            password: None,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: crate::driver::ConnectionOptions::default(),
        };
        let (handle, ping) = connect(&cfg, None).await.unwrap();
        assert_eq!(ping.server_version, "MongoDB 8.0.0");
        assert_eq!(list_databases(&handle).await.unwrap(), vec!["admin"]);
        handle.disconnect_all().await;
        server.await.unwrap();
    }

    #[tokio::test]
    #[ignore]
    async fn live_mongo_e2e_suite() {
        let host = std::env::var("DBCAT_MONGO_HOST").expect("DBCAT_MONGO_HOST required");
        let port: u16 = std::env::var("DBCAT_MONGO_PORT")
            .unwrap_or_else(|_| "27017".into())
            .parse()
            .expect("invalid DBCAT_MONGO_PORT");
        let username = std::env::var("DBCAT_MONGO_USER").unwrap_or_default();
        let password = std::env::var("DBCAT_MONGO_PASS").ok();

        let cfg = ConnectionConfig {
            id: "live-mongo-e2e".into(),
            db_type: crate::driver::DbType::Mongo,
            host,
            port,
            username,
            password,
            ssh_secret: None,
            proxy_password: None,
            database: None,
            read_only: false,
            options: crate::driver::ConnectionOptions::default(),
        };

        let (handle, ping) = connect(&cfg, None).await.expect("connect mongodb");
        assert!(ping.server_version.starts_with("MongoDB"));

        let temp_db = format!(
            "dbcat_mongo_e2e_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        create_collection(&handle, false, &temp_db, "items")
            .await
            .expect("create_collection");

        let suite_res: Result<(), AppError> = async {
            let dbs = list_databases(&handle).await?;
            assert!(dbs.iter().any(|d| d == &temp_db));

            let id1 = insert_document(
                &handle,
                false,
                &temp_db,
                "items",
                r#"{"name":"alpha","qty":10,"price":{"$numberDecimal":"99.95"},"big":{"$numberLong":"9007199254740993"}}"#,
            )
            .await?;
            let _id2 = insert_document(
                &handle,
                false,
                &temp_db,
                "items",
                r#"{"name":"beta","qty":25}"#,
            )
            .await?;

            let found = find_documents(
                &handle,
                &temp_db,
                "items",
                r#"{"qty":{"$gte":10}}"#,
                r#"{"qty":-1}"#,
                "",
                0,
                10,
            )
            .await?;
            assert_eq!(found.documents_json.len(), 2);
            assert_eq!(found.total_count, Some(2));
            assert!(found.documents_json[0].contains("beta"));

            let modified = update_document(
                &handle,
                false,
                &temp_db,
                "items",
                &id1,
                r#"{"name":"alpha_updated","qty":15}"#,
            )
            .await?;
            assert_eq!(modified, 1);

            let agg = aggregate(
                &handle,
                true,
                &temp_db,
                "items",
                r#"[{"$group":{"_id":null,"total":{"$sum":"$qty"}}}]"#,
                10,
            )
            .await?;
            assert!(agg.result_json.contains("40"));

            let cols = list_table_columns(&handle, &temp_db, "items").await?;
            assert!(cols.iter().any(|c| c.name == "_id" && c.column_key == "PRI"));
            let idxs = list_table_indexes(&handle, &temp_db, "items").await?;
            assert!(idxs.iter().any(|i| i.name == "_id_"));

            // P3: index CRUD + JSON export/import round-trip
            let created_idx = create_index(
                &handle,
                false,
                &temp_db,
                "items",
                r#"{ "name": 1, "qty": -1 }"#,
                false,
                Some("idx_name_qty"),
            )
            .await?;
            assert_eq!(created_idx, "idx_name_qty");
            assert!(drop_index(&handle, false, &temp_db, "items", "_id_").await.is_err());
            drop_index(&handle, false, &temp_db, "items", "idx_name_qty").await?;

            let xfer_path = std::env::temp_dir().join(format!(
                "dbcat_mongo_e2e_{}.ndjson",
                uuid::Uuid::new_v4().simple()
            ));
            let exp_res = export_collection(&handle, &temp_db, "items", &xfer_path, "ndjson", None).await?;
            assert_eq!(exp_res.row_count, 2);
            let imp_res = import_collection(&handle, false, &temp_db, "items_copy", &xfer_path, "ndjson").await?;
            assert_eq!(imp_res.row_count, 2);
            let _ = std::fs::remove_file(&xfer_path);

            // Read-only & destructive guards
            assert!(insert_document(&handle, true, &temp_db, "items", r#"{"x":1}"#)
                .await
                .is_err());
            assert!(run_command(&handle, false, &temp_db, r#"{"dropDatabase":1}"#, false)
                .await
                .is_err());
            assert!(aggregate(
                &handle,
                true,
                &temp_db,
                "items",
                r#"[{"$out":"blocked"}]"#,
                10
            )
            .await
            .is_err());

            // Delete & maintenance
            let deleted = delete_documents(&handle, false, &temp_db, "items", &[id1]).await?;
            assert_eq!(deleted, 1);
            table_maintenance(
                &handle,
                false,
                &temp_db,
                "items",
                &TableMaintenanceAction::Rename {
                    new_name: "items_renamed".into(),
                },
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                "items_renamed",
                &TableMaintenanceAction::Truncate,
            )
            .await?;
            table_maintenance(
                &handle,
                false,
                &temp_db,
                "items_renamed",
                &TableMaintenanceAction::DropTable,
            )
            .await?;
            Ok(())
        }
        .await;

        let cleanup_res = drop_database(&handle, false, &temp_db).await;
        handle.disconnect_all().await;
        suite_res.expect("mongodb live e2e suite failed");
        cleanup_res.expect("failed to drop temporary mongodb e2e database");
    }
}
