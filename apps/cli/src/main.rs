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
}

fn run(args: Args) -> Result<()> {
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
