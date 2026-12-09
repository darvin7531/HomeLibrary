#![forbid(unsafe_code)]
use clap::{Parser, Subcommand};
use homelibrary_core::{BookCursor, DiskPolicy, Error, Library, Result, Runtime, RuntimeConfig};
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    root: PathBuf,
    #[arg(long, default_value_t = 64 * 1024 * 1024)]
    min_free_bytes: u64,
    #[arg(long)]
    max_payload_bytes: Option<u64>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Init,
    Import { path: PathBuf },
    List,
    ListPage { #[arg(long,default_value_t=64)] limit: usize, #[arg(long,requires="after_id")] after_title: Option<String>, #[arg(long,requires="after_title")] after_id: Option<String> },
    Read { edition_id: String },
    Checkpoint {
        edition_id: String,
        offset: i64,
        #[arg(long)]
        expected_revision: Option<i64>,
    },
    Resume { edition_id: String },
    Verify,
    Imports,
    RecoveryStatus,
    QueueImport { id: String, title: String },
    Jobs { #[arg(long, default_value="")] after: String, #[arg(long,default_value_t=16)] limit: usize },
    Job { id: String },
    RunImport { id: String, path: PathBuf },
    CancelImport { id: String },
    Recover { #[arg(long, default_value_t = 0)] after: i64, #[arg(long, default_value_t = 8)] limit: usize },
    RetryImport { id: String },
    Backup { destination: PathBuf },
    VerifyBackup { snapshot: PathBuf },
    RestoreBackup { snapshot: PathBuf },
}

fn run(args: Args) -> Result<()> {
    let policy = DiskPolicy { min_free_bytes: args.min_free_bytes, max_payload_bytes: args.max_payload_bytes };
    // Static snapshot commands must not initialize the destination first.
    match &args.command {
        Command::VerifyBackup { snapshot } => {
            println!("{:?}", Library::verify_backup(snapshot)?);
            return Ok(());
        }
        Command::RestoreBackup { snapshot } => {
            println!("{:?}", Library::restore_backup_with_disk_policy(snapshot, &args.root, policy)?);
            return Ok(());
        }
        _ => {}
    }
    let runtime = Runtime::start_with_disk_policy(args.root, RuntimeConfig::default(), policy)?;
    let library = runtime.handle();
    let result = (|| -> Result<()> {
    match args.command {
        Command::Init => println!("{:?}", library.identity()?.wait()?),
        Command::Import { path } => println!("{:?}", library.import_txt(path)?.wait()?),
        Command::List => {
            for book in library.list()?.wait()? {
                println!("{}\t{}\t{} bytes", book.edition_id, book.title, book.bytes);
            }
        }
        Command::ListPage { limit,after_title,after_id } => {
            let after=match (after_title,after_id) {
                (Some(title),Some(edition_id)) => Some(BookCursor { title,edition_id }),
                (None,None) => None,
                _ => return Err(Error::Invalid("both cursor fields required".into())),
            };
            let page=library.list_page(after,limit)?.wait()?;
            for book in page.books {
                println!("{}\t{}\t{} bytes",book.edition_id,book.title,book.bytes);
            }
            println!("next_after={:?}",page.next_after);
        }
        Command::Read { edition_id } => print!("{}", library.read_text(&edition_id)?.wait()?),
        Command::Checkpoint { edition_id, offset, expected_revision } => {
            let expected = match expected_revision {
                Some(r) => r,
                None => library.resume(&edition_id)?.wait()?.revision,
            };
            println!("{:?}", library.save_checkpoint(&edition_id, offset, expected)?.wait()?);
        }
        Command::Resume { edition_id } => println!("{:?}", library.resume(&edition_id)?.wait()?),
        Command::Imports => {
            for job in library.import_status()?.wait()? { println!("{:?}", job); }
        }
        Command::QueueImport { id,title } => println!("{:?}",library.enqueue_import(id,title)?.wait()?),
        Command::Jobs { after,limit } => println!("{:?}",library.durable_jobs(after,limit)?.wait()?),
        Command::Job { id } => println!("{:?}",library.durable_job(id)?.wait()?),
        Command::RunImport { id,path } => println!("{:?}",library.execute_queued_import(id,path)?.wait()?),
        Command::CancelImport { id } => println!("{:?}",library.cancel_queued_import(id)?.wait()?),
        Command::RecoveryStatus => println!("{:?}", library.startup_recovery()?.wait()?),
        Command::RetryImport { id } => println!("{:?}", library.retry_import(id)?.wait()?),
        Command::Recover { after, limit } => {
            let page = library.recovery_page(after, limit)?.wait()?;
            let mut failed = 0;
            for id in page.job_ids {
                match library.retry_import(&id)?.wait() {
                    Ok(book) => println!("{id}: completed {}", book.edition_id),
                    Err(error @ (Error::Sqlite(_) | Error::WorkerStopped)) => return Err(error),
                    Err(error) => { failed += 1; eprintln!("{id}: {error}"); }
                }
            }
            println!("next_after={:?}; interrupted={failed}", page.next_after);
            if failed > 0 { return Err(Error::Integrity("some import retries remain interrupted".into())); }
        }
        Command::Backup { destination } => println!("{:?}", library.backup(destination)?.wait()?),
        Command::VerifyBackup { .. } | Command::RestoreBackup { .. } => unreachable!(),
        Command::Verify => {
            let reports = library.verify()?.wait()?;
            for report in &reports {
                println!("{}\t{}", report.edition_id, report.detail);
            }
            if reports.iter().any(|r| !r.valid) {
                return Err(Error::Integrity("one or more objects failed verification".into()));
            }
        }
    }
    Ok(())
    })();
    let stopped = runtime.shutdown();
    result.and(stopped)
}

fn main() -> std::process::ExitCode {
    match run(Args::parse()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("HomeLibrary: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
