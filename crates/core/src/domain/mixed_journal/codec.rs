//! Canonical typed records: legacy HLJ1 bytes are delegated unchanged;
//! HLC1 uses its own explicit tags and bounded big-endian fields.
//! This is an offline record format, not a signed network envelope.
use super::{model::*, replay::validate};
use crate::{catalog::{CatalogEvent, CatalogFact, EntityId, EntityKind, Field, FieldPatch, Fields,
    Value, MAX_CATALOG_REFS, MAX_METADATA_TEXT_BYTES}, history::{self, OpId, Scope, MAX_DELIVERY_ORIGINS}};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use uuid::Uuid;

const HISTORY_MAGIC: &[u8; 4] = b"HLJ1";
const CATALOG_MAGIC: &[u8; 4] = b"HLC1";
const FIELD_COUNT: usize = 6;
/// Fits all currently valid typed catalog payloads, including five maximum
/// text fields and six maximum reference lists. Not the SQLite v10 limit.
pub const MAX_CATALOG_RECORD_BYTES: usize = 32 * 1024;
pub const MAX_MIXED_RECORD_BYTES: usize = MAX_CATALOG_RECORD_BYTES;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MixedCodecError {
    #[error(transparent)]
    History(#[from] history::CodecError),
    #[error(transparent)]
    Envelope(#[from] MixedError),
    #[error("mixed record exceeds byte or collection limit")]
    Capacity,
    #[error("truncated mixed record")]
    Truncated,
    #[error("unknown mixed record format")]
    Format,
    #[error("unknown tag or noncanonical mixed record")]
    NonCanonical,
    #[error("invalid UTF-8 metadata")]
    Utf8,
    #[error("trailing mixed record bytes")]
    Trailing,
}

type Result<T> = std::result::Result<T, MixedCodecError>;

fn uuid(out: &mut Vec<u8>, id: Uuid) { out.extend_from_slice(id.as_bytes()); }
fn key(out: &mut Vec<u8>, id: OpId) {
    uuid(out, id.origin);
    out.extend_from_slice(&id.seq.to_be_bytes());
}
fn keys(out: &mut Vec<u8>, ids: &BTreeSet<OpId>) {
    out.push(ids.len() as u8);
    for id in ids { key(out, *id); }
}
fn optional_key(out: &mut Vec<u8>, id: Option<OpId>) {
    match id { None => out.push(0), Some(id) => { out.push(1); key(out, id); } }
}
fn entity(out: &mut Vec<u8>, id: EntityId) {
    out.push(match id.kind { EntityKind::Work => 1, EntityKind::Edition => 2 });
    uuid(out, id.id);
}
fn field_tag(field: Field) -> u8 {
    match field { Field::Title => 1, Field::Author => 2, Field::Series => 3,
        Field::Volume => 4, Field::Description => 5, Field::CoverHash => 6 }
}
fn value(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Text(text) => {
            out.push(1);
            out.extend_from_slice(&(text.len() as u16).to_be_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        Value::CoverHash(hash) => { out.push(2); out.extend_from_slice(hash); }
    }
}
fn fields(out: &mut Vec<u8>, fields: &Fields) {
    out.push(fields.len() as u8);
    for (field, v) in fields { out.push(field_tag(*field)); value(out, v); }
}

fn encode_catalog(op: &CatalogEnvelope) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(CATALOG_MAGIC);
    out.extend_from_slice(&op.schema.to_be_bytes());
    uuid(&mut out, op.fact.scope.library);
    uuid(&mut out, op.fact.scope.epoch);
    key(&mut out, op.fact.id);
    out.push(op.delivery.len() as u8);
    for (origin, seq) in &op.delivery { key(&mut out, OpId { origin: *origin, seq: *seq }); }
    match &op.fact.event {
        CatalogEvent::Create { entity: e, parent, fields: f } => {
            out.push(1); entity(&mut out, *e); optional_key(&mut out, *parent); fields(&mut out, f);
        }
        CatalogEvent::Patch { entity: e, generation, fields: f } => {
            out.push(2); entity(&mut out, *e); key(&mut out, *generation);
            out.push(f.len() as u8);
            for (field, patch) in f {
                out.push(field_tag(*field));
                match &patch.value { None => out.push(0), Some(v) => { out.push(1); value(&mut out, v); } }
                keys(&mut out, &patch.observed);
            }
        }
        CatalogEvent::Delete { entity: e, generation } => {
            out.push(3); entity(&mut out, *e); key(&mut out, *generation);
        }
        CatalogEvent::NewGeneration { entity: e, parents, acknowledged_deletes, source, fields: f } => {
            out.push(4); entity(&mut out, *e); keys(&mut out, parents);
            keys(&mut out, acknowledged_deletes); key(&mut out, *source); fields(&mut out, f);
        }
    }
    if out.len() > MAX_CATALOG_RECORD_BYTES { return Err(MixedCodecError::Capacity); }
    Ok(out)
}

/// Validate bounds before encoding, and never wrap/re-encode legacy bytes
/// in a new container. Domain validity still requires mixed replay.
pub fn encode_mixed(op: &MixedOperation) -> Result<Vec<u8>> {
    match op {
        MixedOperation::History(h) => Ok(history::encode_operation(h)?),
        MixedOperation::Catalog(c) => { validate(c.fact.scope, op)?; encode_catalog(c) }
    }
}

struct Reader<'a> { rest: &'a [u8] }

impl<'a> Reader<'a> {
    fn slice(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.rest.split_at_checked(len).ok_or(MixedCodecError::Truncated)?;
        self.rest = tail;
        Ok(head)
    }
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.slice(N)?.try_into().expect("fixed length"))
    }
    fn byte(&mut self) -> Result<u8> { Ok(self.take::<1>()?[0]) }
    fn u16(&mut self) -> Result<u16> { Ok(u16::from_be_bytes(self.take()?)) }
    fn uuid(&mut self) -> Result<Uuid> { Ok(Uuid::from_bytes(self.take()?)) }
    fn key(&mut self) -> Result<OpId> {
        Ok(OpId { origin: self.uuid()?, seq: u64::from_be_bytes(self.take()?) })
    }
    fn count(&mut self, max: usize) -> Result<usize> {
        let count = self.byte()? as usize;
        if count > max { return Err(MixedCodecError::Capacity); }
        Ok(count)
    }
    fn keys(&mut self) -> Result<BTreeSet<OpId>> {
        let mut ids = BTreeSet::new();
        for _ in 0..self.count(MAX_CATALOG_REFS)? {
            let id = self.key()?;
            if ids.last().is_some_and(|last| *last >= id) { return Err(MixedCodecError::NonCanonical); }
            ids.insert(id);
        }
        Ok(ids)
    }
    fn optional_key(&mut self) -> Result<Option<OpId>> {
        match self.byte()? { 0 => Ok(None), 1 => Ok(Some(self.key()?)), _ => Err(MixedCodecError::NonCanonical) }
    }
    fn entity(&mut self) -> Result<EntityId> {
        let kind = match self.byte()? { 1 => EntityKind::Work, 2 => EntityKind::Edition, _ => return Err(MixedCodecError::NonCanonical) };
        Ok(EntityId { kind, id: self.uuid()? })
    }
    fn field(&mut self) -> Result<Field> {
        match self.byte()? {
            1 => Ok(Field::Title), 2 => Ok(Field::Author), 3 => Ok(Field::Series),
            4 => Ok(Field::Volume), 5 => Ok(Field::Description), 6 => Ok(Field::CoverHash),
            _ => Err(MixedCodecError::NonCanonical),
        }
    }
    fn value(&mut self) -> Result<Value> {
        match self.byte()? {
            1 => {
                let len = self.u16()? as usize;
                if len == 0 { return Err(MixedCodecError::NonCanonical); }
                if len > MAX_METADATA_TEXT_BYTES { return Err(MixedCodecError::Capacity); }
                let text = std::str::from_utf8(self.slice(len)?).map_err(|_| MixedCodecError::Utf8)?;
                Ok(Value::Text(text.to_owned()))
            }
            2 => Ok(Value::CoverHash(self.take()?)),
            _ => Err(MixedCodecError::NonCanonical),
        }
    }
    fn fields(&mut self) -> Result<Fields> {
        let mut fields = BTreeMap::new();
        for _ in 0..self.count(FIELD_COUNT)? {
            let field = self.field()?;
            if fields.last_key_value().is_some_and(|(last, _)| *last >= field) { return Err(MixedCodecError::NonCanonical); }
            fields.insert(field, self.value()?);
        }
        Ok(fields)
    }
    fn patches(&mut self) -> Result<BTreeMap<Field, FieldPatch>> {
        let mut fields = BTreeMap::new();
        for _ in 0..self.count(FIELD_COUNT)? {
            let field = self.field()?;
            if fields.last_key_value().is_some_and(|(last, _)| *last >= field) { return Err(MixedCodecError::NonCanonical); }
            let value = match self.byte()? {
                0 => None, 1 => Some(self.value()?), _ => return Err(MixedCodecError::NonCanonical),
            };
            fields.insert(field, FieldPatch { value, observed: self.keys()? });
        }
        Ok(fields)
    }
    fn delivery(&mut self) -> Result<BTreeMap<Uuid, u64>> {
        let mut map = BTreeMap::new();
        for _ in 0..self.count(MAX_DELIVERY_ORIGINS)? {
            let id = self.key()?;
            if map.last_key_value().is_some_and(|(last, _)| *last >= id.origin) { return Err(MixedCodecError::NonCanonical); }
            map.insert(id.origin, id.seq);
        }
        Ok(map)
    }
    fn event(&mut self) -> Result<CatalogEvent> {
        let tag = self.byte()?;
        let entity = self.entity()?;
        Ok(match tag {
            1 => CatalogEvent::Create { entity, parent: self.optional_key()?, fields: self.fields()? },
            2 => CatalogEvent::Patch { entity, generation: self.key()?, fields: self.patches()? },
            3 => CatalogEvent::Delete { entity, generation: self.key()? },
            4 => CatalogEvent::NewGeneration { entity, parents: self.keys()?,
                acknowledged_deletes: self.keys()?, source: self.key()?, fields: self.fields()? },
            _ => return Err(MixedCodecError::NonCanonical),
        })
    }
}

/// Strict single-record decoding, with the historical scope supplied by
/// the caller. Unknown format/schema, unordered/duplicate entries, malformed
/// UTF-8, invalid envelopes and trailing bytes are errors, never normalized.
/// Does not authenticate, check dependencies, store or ACK a record.
pub fn decode_mixed(scope: Scope, bytes: &[u8]) -> Result<MixedOperation> {
    if bytes.len() > MAX_MIXED_RECORD_BYTES { return Err(MixedCodecError::Capacity); }
    let magic = bytes.get(..4).ok_or(MixedCodecError::Truncated)?;
    if magic == HISTORY_MAGIC { return Ok(history::decode_operation(scope, bytes)?.into()); }
    if magic != CATALOG_MAGIC { return Err(MixedCodecError::Format); }
    let mut r = Reader { rest: &bytes[4..] };
    let schema = r.u16()?;
    let encoded_scope = Scope { library: r.uuid()?, epoch: r.uuid()? };
    let id = r.key()?;
    // Check schema/scope before variable-size payload parsing.
    if schema != CATALOG_ENVELOPE_SCHEMA { return Err(MixedError::UnsupportedCatalog(id, schema).into()); }
    if scope.library.is_nil() || scope.epoch.is_nil() { return Err(MixedError::InvalidScope.into()); }
    if encoded_scope != scope {
        return Err(MixedError::Catalog(crate::catalog::CatalogError::ForeignScope(id)).into());
    }
    let delivery = r.delivery()?;
    let event = r.event()?;
    if !r.rest.is_empty() { return Err(MixedCodecError::Trailing); }
    let op = MixedOperation::Catalog(CatalogEnvelope { schema, fact: CatalogFact { scope: encoded_scope, id, event }, delivery });
    validate(scope, &op)?;
    Ok(op)
}
