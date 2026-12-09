#![forbid(unsafe_code)]
use clap::{Parser, Subcommand};
use homelibrary_core::{DiskPolicy, Error, Library, Result, Runtime, RuntimeConfig};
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
