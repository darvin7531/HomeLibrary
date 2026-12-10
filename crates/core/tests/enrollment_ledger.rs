use ed25519_dalek::{Signer, SigningKey};
use homelibrary_core::{history::Scope, replication::*};
use rusqlite::Connection;
use uuid::Uuid;

fn u(n:u128)->Uuid { Uuid::from_u128(n) }
fn key(n:u8)->SigningKey { SigningKey::from_bytes(&[n;32]) }
fn context()->EnrollmentContext {
    EnrollmentContext { scope:Scope{library:u(1),epoch:u(2)}, authority:AuthorityId(u(3)),
        device:DeviceId(u(4)),origin:u(5),device_key:key(7).verifying_key().to_bytes(),
        challenge:[8;32],transcript_hash:[9;32] }
}
fn anchor(c:&EnrollmentContext)->EnrollmentAnchor {
    EnrollmentAnchor::new(c.scope,c.authority,key(6).verifying_key().to_bytes()).unwrap()
}
fn evidence(a:&EnrollmentAnchor,c:EnrollmentContext,n:u8)->EnrollmentEvidence {
    EnrollmentEvidence { context:c,
        device_signature:key(n).sign(&enrollment_signing_message(a,&c,EnrollmentSigner::Device).unwrap()).to_bytes(),
        authority_signature:key(6).sign(&enrollment_signing_message(a,&c,EnrollmentSigner::Authority).unwrap()).to_bytes() }
}

#[test]
fn persists_expected_context_and_exact_retry_across_reopen() {
    let tmp=tempfile::tempdir().unwrap();
    let path=tmp.path().join("enrollment.sqlite");
    let c=context(); let a=anchor(&c); let e=evidence(&a,c,7);
    let mut l=EnrollmentLedger::initialize(Connection::open(&path).unwrap(),a.clone()).unwrap();
    assert!(matches!(l.commit(&c,&e,100),Err(EnrollmentLedgerError::Context)));
    l.begin(&c,100,200).unwrap();
    drop(l);
    let mut l=EnrollmentLedger::reopen(Connection::open(&path).unwrap(),a.clone()).unwrap();
    let changed=EnrollmentContext{transcript_hash:[44;32],..c};
    assert!(matches!(l.commit(&changed,&evidence(&a,changed,7),110),Err(EnrollmentLedgerError::Context)));
    assert_eq!(l.commit(&c,&e,110).unwrap(),EnrollmentReceipt::Committed);
    drop(l);
    let mut l=EnrollmentLedger::reopen(Connection::open(&path).unwrap(),a.clone()).unwrap();
    assert_eq!(l.commit(&c,&e,300).unwrap(),EnrollmentReceipt::ExactRetry);
    assert!(matches!(l.begin(&c,300,400),Err(EnrollmentLedgerError::State)));
    assert!(matches!(l.cancel(c.challenge,300),Err(EnrollmentLedgerError::State)));
    let wrong=EnrollmentAnchor::new(c.scope,c.authority,key(12).verifying_key().to_bytes()).unwrap();
    assert!(matches!(EnrollmentLedger::reopen(Connection::open(&path).unwrap(),wrong),Err(EnrollmentLedgerError::Ledger)));
}

#[test]
fn cancellation_expiry_clock_and_identity_conflicts_refuse() {
    let c=context(); let a=anchor(&c); let e=evidence(&a,c,7);
    let mut l=EnrollmentLedger::initialize(Connection::open_in_memory().unwrap(),a.clone()).unwrap();
    l.begin(&c,100,200).unwrap();
    assert!(matches!(l.commit(&c,&e,99),Err(EnrollmentLedgerError::Time)));
    assert!(matches!(l.commit(&c,&e,200),Err(EnrollmentLedgerError::Time)));
    assert!(matches!(l.commit(&c,&e,199),Err(EnrollmentLedgerError::Time)));
    assert!(matches!(l.commit(&c,&e,201),Err(EnrollmentLedgerError::State)));
    let cancelled=EnrollmentContext{challenge:[30;32],..c};
    l.begin(&cancelled,201,300).unwrap();
    l.cancel(cancelled.challenge,201).unwrap();
    assert!(matches!(l.commit(&cancelled,&evidence(&a,cancelled,7),201),Err(EnrollmentLedgerError::State)));
    let next=EnrollmentContext{challenge:[10;32],..c};
    l.begin(&next,201,300).unwrap();
    assert_eq!(l.commit(&next,&evidence(&a,next,7),202).unwrap(),EnrollmentReceipt::Committed);
    for (i,other,n) in [
        (11,EnrollmentContext{origin:u(22),device_key:key(13).verifying_key().to_bytes(),..c},13),
        (12,EnrollmentContext{device:DeviceId(u(33)),device_key:key(14).verifying_key().to_bytes(),..c},14),
        (13,EnrollmentContext{device:DeviceId(u(34)),origin:u(23),..c},7),
    ] {
        let other=EnrollmentContext{challenge:[i;32],..other};
        l.begin(&other,203,300).unwrap();
        assert!(matches!(l.commit(&other,&evidence(&a,other,n),204),Err(EnrollmentLedgerError::Collision)));
    }
}

#[test]
fn sqlite_abort_leaves_pending_and_preserves_no_false_receipt() {
    let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("ledger.sqlite");
    let c=context();let a=anchor(&c);let e=evidence(&a,c,7);
    let mut l=EnrollmentLedger::initialize(Connection::open(&path).unwrap(),a.clone()).unwrap();
    l.begin(&c,100,200).unwrap();
    let external=Connection::open(&path).unwrap();
    external.execute_batch("CREATE TRIGGER reject_commit BEFORE UPDATE OF state ON enrollment_confirmation
        WHEN NEW.state=1 BEGIN SELECT RAISE(ABORT,'injected failure'); END;").unwrap();
    assert!(matches!(l.commit(&c,&e,110),Err(EnrollmentLedgerError::Sql(_))));
    drop(l);
    let row:(i64,Option<Vec<u8>>,Option<Vec<u8>>)=external.query_row(
        "SELECT state,device_sig,authority_sig FROM enrollment_confirmation",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(row,(0,None,None));
    external.execute_batch("DROP TRIGGER reject_commit").unwrap();
    let mut l=EnrollmentLedger::reopen(Connection::open(&path).unwrap(),a).unwrap();
    assert_eq!(l.commit(&c,&e,111).unwrap(),EnrollmentReceipt::Committed);
}

#[test]
fn refuses_nonempty_database_and_implicit_genesis() {
    let c=context();let a=anchor(&c);
    let conn=Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE existing_library(id INTEGER PRIMARY KEY);").unwrap();
    assert!(matches!(EnrollmentLedger::initialize(conn,a.clone()),Err(EnrollmentLedgerError::Ledger)));
    assert!(matches!(EnrollmentLedger::reopen(Connection::open_in_memory().unwrap(),a),Err(EnrollmentLedgerError::Ledger)));
}


#[test]
fn member_cap_preserves_exact_retry_and_pending_confirmation() {
    let c=context();let a=anchor(&c);
    let mut l=EnrollmentLedger::initialize(Connection::open_in_memory().unwrap(),a.clone()).unwrap();
    let mut first=None;
    for n in 40u8..72 {
        let other=EnrollmentContext{device:DeviceId(u(100+n as u128)),origin:u(200+n as u128),
            device_key:key(n).verifying_key().to_bytes(),challenge:[n;32],..c};
        let e=evidence(&a,other,n);
        l.begin(&other,100,200).unwrap();
        assert_eq!(l.commit(&other,&e,100).unwrap(),EnrollmentReceipt::Committed);
        if first.is_none(){first=Some((other,e));}
    }
    let other=EnrollmentContext{device:DeviceId(u(500)),origin:u(501),
        device_key:key(72).verifying_key().to_bytes(),challenge:[72;32],..c};
    l.begin(&other,100,200).unwrap();
    assert!(matches!(l.commit(&other,&evidence(&a,other,72),100),Err(EnrollmentLedgerError::Capacity)));
    let (original,e)=first.unwrap();
    assert_eq!(l.commit(&original,&e,100).unwrap(),EnrollmentReceipt::ExactRetry);
    l.cancel(other.challenge,100).unwrap();
}

#[test]
fn retained_challenge_capacity_includes_cancelled_entries() {
    let c=context();let a=anchor(&c);
    let mut l=EnrollmentLedger::initialize(Connection::open_in_memory().unwrap(),a).unwrap();
    for n in 1u16..=256 {
        let mut challenge=[0;32];challenge[..2].copy_from_slice(&n.to_be_bytes());
        let next=EnrollmentContext{challenge,..c};
        l.begin(&next,100,200).unwrap();
        l.cancel(challenge,100).unwrap();
    }
    assert!(matches!(l.begin(&c,100,200),Err(EnrollmentLedgerError::Capacity)));
    let mut challenge=[0;32];challenge[..2].copy_from_slice(&1u16.to_be_bytes());
    assert!(matches!(l.begin(&EnrollmentContext{challenge,..c},100,200),Err(EnrollmentLedgerError::State)));
}
