//! Experimental mixed replay and canonical record codec. Neither trust
//! admission, SQLite persistence nor a durable ACK.
mod model;
mod replay;
pub use model::*;
pub use replay::replay_mixed;

mod codec;
pub use codec::{MixedCodecError, MAX_MIXED_RECORD_BYTES, MAX_CATALOG_RECORD_BYTES, encode_mixed, decode_mixed};
