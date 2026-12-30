//! `lar` — makes the signing key of an author, packs a deployed lapp into a `.lar` and checks one.

use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, fs};

use clap::{Parser, Subcommand};
use laplace_lar::{Lar, LarResult, Limits, fingerprint, generate_key, read_key, write_key};

/// The environment variable with the path of the signing key `pack` uses.
const KEY_ENV: &str = "LAR_KEY";

#[derive(Parser)]
#[command(about = "The lapp archives of Laplace")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Makes a new signing key; keep it out of the repository.
    Keygen { path: PathBuf },

    /// Packs the deployed lapp `name` into `<out>/<name>-<version>.lar`, signed with the key of
    /// `--key` or of `LAR_KEY`, unsigned without one.
    Pack {
        name: String,
        #[arg(long)]
        base: Option<PathBuf>,
        #[arg(long, default_value = "lapps/back")]
        back_root: PathBuf,
        #[arg(long, default_value = "lapps/front")]
        front_root: PathBuf,
        #[arg(long, default_value = "target/lar")]
        out: PathBuf,
        #[arg(long)]
        key: Option<PathBuf>,
    },

    /// Reads and checks an archive and tells what it is.
    Verify { path: PathBuf },
}

fn main() -> ExitCode {
    if let Err(err) = run(Cli::parse().command) {
        eprintln!("{err}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run(command: Command) -> LarResult<()> {
    match command {
        Command::Keygen { path } => {
            let key = generate_key();
            write_key(&path, &key)?;
            println!(
                "key: {}, fingerprint {}",
                path.display(),
                fingerprint(&key.verifying_key())
            );
        },
        Command::Pack {
            name,
            base,
            back_root,
            front_root,
            out,
            key,
        } => {
            let back_dir = back_root.join(&name);
            let back_dir = if let Some(base) = &base {
                base.join(back_dir)
            } else {
                back_dir
            };

            let front_dir = front_root.join(&name);
            let front_dir = if let Some(base) = &base {
                base.join(front_dir)
            } else {
                front_dir
            };

            let mut lar = Lar::from_dirs(
                &back_dir,
                front_dir.is_dir().then_some(front_dir.as_path()),
                &mut |warning| eprintln!("warning: {warning}"),
            )?;

            let version = str::from_utf8(lar.manifest())
                .ok()
                .and_then(|manifest| manifest.parse::<toml::Table>().ok())
                .and_then(|manifest| Some(manifest.get("application")?.get("version")?.as_str()?.to_owned()))
                .filter(|version| !version.is_empty());

            let key = key.or_else(|| env::var_os(KEY_ENV).map(PathBuf::from));
            match &key {
                Some(key) => lar.sign(&read_key(key)?),
                None => eprintln!("No signing key ({KEY_ENV}): the archive is unsigned"),
            }

            fs::create_dir_all(&out)?;
            let file_name = match version {
                Some(version) => format!("{name}-{version}.lar"),
                None => format!("{name}.lar"),
            };
            let path = out.join(file_name);
            lar.write(fs::File::create(&path)?)?;
            println!("{}", path.display());
        },
        Command::Verify { path } => {
            let lar = Lar::read_file(&path, Limits::default())?;
            let front_files = lar.front().count();
            let back_files = lar.back().count();
            let back = if lar.has_backend() { "a backend" } else { "no backend" };
            match lar.verify()? {
                Some(key) => println!(
                    "signed by {}, {back}, {back_files} back files, {front_files} front files",
                    fingerprint(key)
                ),
                None => println!("unsigned, {back}, {back_files} back files, {front_files} front files"),
            }
        },
    }
    Ok(())
}
