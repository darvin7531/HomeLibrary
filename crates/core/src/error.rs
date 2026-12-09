#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("data root is already in use")]
    Busy,
    #[error("insufficient free space: need {requested} bytes plus {reserve} bytes reserve, available {available} bytes")]
    StorageFull { requested: u64, available: u64, reserve: u64 },
    #[error("operation payload {requested} bytes exceeds configured limit {limit} bytes")]
    PayloadLimit { requested: u64, limit: u64 },
    #[error("runtime {0} queue is full; command was not accepted")]
    QueueFull(&'static str),
    #[error("runtime is closed; command was not accepted")]
    RuntimeClosed,
    #[error("runtime worker stopped; operation outcome may be unknown")]
    WorkerStopped,
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("edition not found: {0}")]
    NotFound(String),
    #[error("integrity error: {0}")]
    Integrity(String),
    #[error("unsupported database schema: {0}")]
    Schema(String),
    #[error("checkpoint changed; expected revision {expected}, actual {actual}")]
    Conflict { expected: i64, actual: i64 },
}

pub type Result<T> = std::result::Result<T, Error>;
