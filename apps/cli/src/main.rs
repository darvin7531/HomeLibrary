#![forbid(unsafe_code)]
use clap::{Parser, Subcommand};
use homelibrary_core::{Error, Library, Result};
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    root: PathBuf,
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
    // Static snapshot commands must not initialize the destination first.
    match &args.command {
        Command::VerifyBackup { snapshot } => {
            println!("{:?}", Library::verify_backup(snapshot)?);
            return Ok(());
        }
        Command::RestoreBackup { snapshot } => {
            println!("{:?}", Library::restore_backup(snapshot, &args.root)?);
            return Ok(());
        }
        _ => {}
    }
    let mut library = Library::open(args.root)?;
    match args.command {
        Command::Init => println!("{:?}", library.identity()?),
        Command::Import { path } => println!("{:?}", library.import_txt(path)?),
        Command::List => {
            for book in library.list()? {
                println!("{}\t{}\t{} bytes", book.edition_id, book.title, book.bytes);
            }
        }
        Command::Read { edition_id } => print!("{}", library.read_text(&edition_id)?),
        Command::Checkpoint { edition_id, offset, expected_revision } => {
            let expected = match expected_revision {
                Some(r) => r,
                None => library.resume(&edition_id)?.revision,
            };
            println!("{:?}", library.save_checkpoint(&edition_id, offset, expected)?);
        }
        Command::Resume { edition_id } => println!("{:?}", library.resume(&edition_id)?),
        Command::Imports => {
            for job in library.import_status()? { println!("{:?}", job); }
        }
        Command::Backup { destination } => println!("{:?}", library.backup(destination)?),
        Command::VerifyBackup { .. } | Command::RestoreBackup { .. } => unreachable!(),
        Command::Verify => {
            let reports = library.verify()?;
            for report in &reports {
                println!("{}\t{}", report.edition_id, report.detail);
            }
            if reports.iter().any(|r| !r.valid) {
                return Err(Error::Integrity("one or more objects failed verification".into()));
            }
        }
    }
    Ok(())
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
