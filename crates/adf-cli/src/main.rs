//! `adf`: Jira and Confluence for Claude Code. See README.md.

mod api;
mod args;
mod config;
mod error;
mod file;
mod http;
mod keystore;
mod limit;
mod output;
mod read;
mod setup;
mod tty;
mod vault;
mod write;

use args::Args;
use error::{usage, Res};
use std::process::ExitCode;

const HELP: &str = "\
adf - read and write Jira and Confluence

READ (safe to allow without asking)
  adf read issue KEY [--comments N|all] [--fields a,b]
  adf read comment KEY ID
  adf read search \"JQL\" [--limit N] [--style bold,red,strike]
  adf read page ID
      --raw           no reading rules    --profile NAME  other rules
      --part N        next part           --json, --adf   for programs
      --out FILE      full copy to edit (issue, comment, page)

WRITE (ask first)
  adf write issue --project P --type T --summary S [--file F] [--parent KEY]
  adf write issue KEY [--file F] [--summary S] [--labels a,b] [--field id=value]
  adf write comment KEY --file F [--internal]
  adf write comment KEY --id N --file F
  adf write page --space KEY --title T --file F [--parent ID]
  adf write page ID --file F [--title T] [--message M]
      --dry-run         show the change only
      --allow-removal   let an edit delete macros, images or files
      --file -          read from standard input

RULES
  adf rules show
  adf rules test KEY | page ID | --file FILE.json
  adf convert FILE.md

SETUP (run these yourself)
  adf configure     same as: adf auth login
  adf status        same as: adf auth status
  adf logout        same as: adf auth logout
  adf unlock [--hours 8] | lock    only with a passphrase (Linux)
  adf skill install [--here]

Exit codes: 1 other, 2 usage, 3 login, 4 not found, 5 conflict,
6 rate limit, 7 network, 8 content refused";

fn run(argv: &[String]) -> Res<()> {
    let args = Args::parse(argv)?;
    if args.on("help") || args.words.is_empty() {
        println!("{HELP}");
        return Ok(());
    }
    match args.words[0].as_str() {
        "read" => read::run(&args),
        "write" => write::run(&args),
        "rules" => setup::rules(&args),
        "convert" => write::convert(&args),
        "configure" => setup::configure(&args),
        "auth" => setup::auth(&args),
        "unlock" => setup::unlock(&args),
        "lock" => setup::lock(&args),
        "logout" => setup::logout(&args),
        "status" => setup::status(&args),
        "skill" => setup::skill(&args),
        "help" => {
            println!("{HELP}");
            Ok(())
        }
        "version" => {
            let test = if cfg!(feature = "test-server") { " TEST BUILD, DO NOT USE" } else { "" };
            println!("adf {}{test}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        w => usage(format!("unknown command \"{w}\"; see `adf help`")),
    }
}

fn main() -> ExitCode {
    // Other programs of the same user cannot read our memory or attach to us.
    #[cfg(all(target_os = "linux", not(feature = "test-server")))]
    // SAFETY: plain integer arguments.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
    // `adf ... | head` should end quietly.
    // SAFETY: restores the default action, before any thread starts.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let argv: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match run(&argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", output::clean(&e.msg).0);
            ExitCode::from(e.code as u8)
        }
    }
}
