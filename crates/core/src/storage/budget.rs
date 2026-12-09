//! Advisory free-space checks, not OS-level block reservations.
use crate::{Error, Result};
use std::path::Path;

/// Bulk payload policy. Logical bytes exclude filesystem overhead and WAL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskPolicy {
    pub min_free_bytes: u64,
    pub max_payload_bytes: Option<u64>,
}

impl Default for DiskPolicy {
    fn default() -> Self {
        Self { min_free_bytes: 64 * 1024 * 1024, max_payload_bytes: None }
    }
}

impl DiskPolicy {
    pub(crate) fn check_limit(self, bytes: u64) -> Result<()> {
        if let Some(limit) = self.max_payload_bytes {
            if bytes > limit {
                return Err(Error::PayloadLimit { requested: bytes, limit });
            }
        }
        Ok(())
    }

    pub(crate) fn check_space(self, directory: &Path, additional: u64) -> Result<()> {
        self.check_available(fs2::available_space(directory)?, additional)
    }

    fn check_available(self, available: u64, additional: u64) -> Result<()> {
        if available < self.min_free_bytes || additional > available.saturating_sub(self.min_free_bytes) {
            return Err(Error::StorageFull { requested: additional, available, reserve: self.min_free_bytes });
        }
        Ok(())
    }
}

pub(super) fn add_size(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or_else(|| Error::Invalid("payload size overflow".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_boundary_and_overflow_are_checked() {
        let p = DiskPolicy { min_free_bytes: 10, max_payload_bytes: Some(20) };
        assert!(p.check_available(30, 20).is_ok());
        assert!(matches!(p.check_available(29, 20), Err(Error::StorageFull { .. })));
        assert!(p.check_available(9, 0).is_err());
        assert!(p.check_available(u64::MAX, u64::MAX).is_err());
        assert!(p.check_limit(20).is_ok());
        assert!(matches!(p.check_limit(21), Err(Error::PayloadLimit { .. })));
        assert!(add_size(u64::MAX, 1).is_err());
    }
}
