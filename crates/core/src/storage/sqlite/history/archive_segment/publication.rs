//! Sealed diagnostic exports, not authoritative archival storage.
use super::{Db,ArchiveRange,ArchiveSegmentManifest,read_archive_segment};
use crate::{DiskPolicy,Error,Result,mixed_journal::MAX_ARCHIVE_SEGMENT_BYTES};
use std::{fs::{self,File},io::{Read,Write},os::unix::fs::MetadataExt,path::{Path,PathBuf}};

const PREFIX:&str=".archive-segment-";
const TEMP_PREFIX:&str=".archive-segment-build-";
const MAX_FILES:usize=64;
const MAX_BYTES:u64=64*1024*1024;

fn invalid(message:&str)->Error{Error::Integrity(format!("archive publication: {message}"))}
fn path(root:&Path,range:ArchiveRange)->PathBuf{
    root.join(format!("{PREFIX}{}-{}-{}-{}-{}.hlas",range.scope.library,
        range.scope.epoch,range.origin,range.first,range.last))
}
fn stamp(m:&fs::Metadata)->(u64,u64,u64,i64,i64,i64,i64){
    (m.dev(),m.ino(),m.len(),m.mtime(),m.mtime_nsec(),m.ctime(),m.ctime_nsec())
}
fn read_exact_export(path:&Path,range:ArchiveRange,expected:&[u8])->Result<ArchiveSegmentManifest>{
    let before=fs::symlink_metadata(path)?;
    if !before.is_file()||before.len()>MAX_ARCHIVE_SEGMENT_BYTES as u64||
        before.len()!=expected.len() as u64{
        return Err(invalid("unexpected segment type or length"));
    }
    let mut file=File::open(path)?;
    if stamp(&file.metadata()?)!=stamp(&before){return Err(invalid("segment changed before read"));}
    let mut actual=Vec::with_capacity(expected.len());
    (&mut file).take(MAX_ARCHIVE_SEGMENT_BYTES as u64+1).read_to_end(&mut actual)?;
    if actual!=expected{return Err(invalid("segment differs from original source"));}
    let segment=read_archive_segment(range,actual.as_slice()).map_err(|e|invalid(&e.to_string()))?;
    if stamp(&file.metadata()?)!=stamp(&before)||stamp(&fs::symlink_metadata(path)?)!=stamp(&before){
        return Err(invalid("segment changed during read"));
    }
    Ok(segment.manifest().clone())
}

/// Read one sealed diagnostic segment. Verification against canonical source
/// belongs to the caller, which must also fence the complete observation.
pub(super) fn read_sealed(root:&Path,range:ArchiveRange)->Result<crate::mixed_journal::ArchiveSegment>{
    let target=path(root,range);
    let before=fs::symlink_metadata(&target)?;
    if !before.is_file()||before.len()>MAX_ARCHIVE_SEGMENT_BYTES as u64{
        return Err(invalid("unexpected segment type or length"));
    }
    let mut file=File::open(&target)?;
    if stamp(&file.metadata()?)!=stamp(&before){return Err(invalid("segment changed before read"));}
    let segment=read_archive_segment(range,&mut file).map_err(|e|invalid(&e.to_string()))?;
    if segment.manifest().encoded_bytes as u64!=before.len()||
        stamp(&file.metadata()?)!=stamp(&before)||stamp(&fs::symlink_metadata(&target)?)!=stamp(&before){
        return Err(invalid("segment changed during read"));
    }
    Ok(segment)
}

fn check_room(root:&Path,additional:u64)->Result<()>{
    let mut files=0usize;let mut bytes=0u64;
    // Count interrupted temporary files too. Never silently delete evidence.
    for entry in fs::read_dir(root)?{
        let entry=entry?;
        if !entry.file_name().to_string_lossy().starts_with(PREFIX){continue;}
        let m=fs::symlink_metadata(entry.path())?;
        if !m.is_file()||m.len()>MAX_ARCHIVE_SEGMENT_BYTES as u64{
            return Err(invalid("unexpected archive export entry"));
        }
        files+=1;
        bytes=bytes.checked_add(m.len()).ok_or_else(||invalid("archive export size overflow"))?;
        if files>=MAX_FILES||bytes>MAX_BYTES{return Err(Error::Invalid("archive export capacity reached".into()));}
    }
    if additional>MAX_BYTES.saturating_sub(bytes){
        return Err(Error::Invalid("archive export byte capacity reached".into()));
    }
    Ok(())
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum Boundary{Written,Synced,Published,DirectorySynced}

impl Db{
    pub(crate) fn publish_archive_segment(&self,range:ArchiveRange,root:&Path,policy:DiskPolicy)
        ->Result<ArchiveSegmentManifest>{
        self.publish_archive_segment_with(range,root,policy,|_|Ok(()))
    }
    fn publish_archive_segment_with(&self,range:ArchiveRange,root:&Path,policy:DiskPolicy,
        mut observe:impl FnMut(Boundary)->Result<()>)->Result<ArchiveSegmentManifest>{
        let source=self.read_stamp()?;
        super::super::usage(&self.conn)?;
        let expected=self.build_archive_segment(range)?;
        let target=path(root,range);
        // Same immutable range may be retried, but mismatching files are
        // never overwritten or repaired implicitly.
        match fs::symlink_metadata(&target){
            Ok(_)=>{
                let manifest=read_exact_export(&target,range,&expected)?;
                File::open(&target)?.sync_all()?;
                crate::storage::sync_dir(root)?;
                let checked=read_exact_export(&target,range,&expected)?;
                if manifest!=checked||self.read_stamp()?!=source{
                    return Err(invalid("source changed during retry"));
                }
                return Ok(checked);
            }
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
        let size=expected.len() as u64;
        check_room(root,size)?;
        policy.check_limit(size)?;policy.check_space(root,size)?;
        let mut temp=tempfile::Builder::new().prefix(TEMP_PREFIX).tempfile_in(root)?;
        temp.write_all(&expected)?;
        observe(Boundary::Written)?;
        temp.as_file().sync_all()?;
        read_exact_export(temp.path(),range,&expected)?;
        observe(Boundary::Synced)?;
        if self.read_stamp()?!=source{return Err(invalid("source changed before publication"));}
        // No-clobber publication in the owned root, not cross-file commit.
        temp.persist_noclobber(&target).map_err(|e|e.error)?;
        observe(Boundary::Published)?;
        crate::storage::sync_dir(root)?;
        observe(Boundary::DirectorySynced)?;
        let manifest=read_exact_export(&target,range,&expected)?;
        if self.read_stamp()?!=source{return Err(invalid("source changed during publication"));}
        Ok(manifest)
    }
    pub(crate) fn check_published_archive_segment(&self,range:ArchiveRange,root:&Path)
        ->Result<ArchiveSegmentManifest>{
        let source=self.read_stamp()?;
        super::super::usage(&self.conn)?;
        let expected=self.build_archive_segment(range)?;
        let manifest=read_exact_export(&path(root,range),range,&expected)?;
        if self.read_stamp()?!=source{return Err(invalid("source changed during verification"));}
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests;
