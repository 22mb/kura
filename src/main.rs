mod create;
mod get;
mod git;
mod prune;
mod rm;
mod root;
mod scan;
mod selector;
mod spec;
mod tty;

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

const EXIT_OK: u8 = 0;
const EXIT_NO_RESULT: u8 = 1;
const EXIT_ERROR: u8 = 2;

const USAGE: &str = "\
kura - interactive repository finder and tree manager

Usage:
  kura [-q|--query <query>]   start the fuzzy finder and output the chosen path;
                              with a query, skip the UI when one match remains
  kura list [-p|--full-path]  output discovered repositories, one per line
  kura get <spec>             clone a repository and output its destination
  kura create <spec>          initialize a new repository and output its path
  kura rm <spec>              remove a repository if it has no unsaved work
  kura prune                  remove worktrees and branches whose upstream is gone
  kura root                   output the resolved root directory

Options:
  -h, --help                  show this help text
  -V, --version               show version number

Shell usage:
  set -l target (kura); and cd $target   # fish
  target=$(kura) && cd \"$target\"         # zsh / bash
";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("kura: {message}");
            EXIT_ERROR
        }
    };
    ExitCode::from(code)
}

fn run(args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        None => select(""),
        Some("-q" | "--query") => {
            let [_, query] = args else {
                return Err(format!("expected one argument after -q/--query\n\n{USAGE}"));
            };
            select(query)
        }
        // Subcommand parsers would otherwise read `--help` as a spec or reject
        // it as an unknown option.
        Some("list" | "get" | "create" | "rm" | "prune" | "root") if wants_help(&args[1..]) => {
            print!("{USAGE}");
            Ok(EXIT_OK)
        }
        Some("list") => list(&args[1..]),
        Some("get") => get(&args[1..]),
        Some("create") => create(&args[1..]),
        Some("rm") => rm(&args[1..]),
        Some("prune") => prune(&args[1..]),
        Some("root") => {
            println!("{}", root::resolve()?.display());
            Ok(EXIT_OK)
        }
        Some("-h" | "--help" | "help") => {
            print!("{USAGE}");
            Ok(EXIT_OK)
        }
        Some("--version" | "-V") => {
            println!("kura {}", env!("CARGO_PKG_VERSION"));
            Ok(EXIT_OK)
        }
        Some(other) => Err(format!(
            "unrecognized command or option: {other}\n\n{USAGE}"
        )),
    }
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "-h" || a == "--help")
}

fn select(query: &str) -> Result<u8, String> {
    let root = root::resolve()?;
    let repos = scan::scan(&root);
    if repos.is_empty() {
        eprintln!("kura: no repositories found in {}", root.display());
        return Ok(EXIT_NO_RESULT);
    }

    match selector::run(&repos, query)? {
        selector::Outcome::Selected(path) => {
            println!("{path}");
            Ok(EXIT_OK)
        }
        selector::Outcome::Aborted => Ok(EXIT_NO_RESULT),
    }
}

fn list(args: &[String]) -> Result<u8, String> {
    let mut full_path = false;
    for arg in args {
        match arg.as_str() {
            "-p" | "--full-path" => full_path = true,
            other => return Err(format!("unrecognized option for list: {other}")),
        }
    }

    let root = root::resolve()?;
    let mut out = io::stdout().lock();
    for repo in scan::scan(&root) {
        let written = if full_path {
            writeln!(out, "{}", repo.abs_path.display())
        } else {
            writeln!(out, "{}", repo.rel_path)
        };
        // A closed pipe (`kura list | head`) is a normal exit here; `println!`
        // would panic and abort the process under `panic = "abort"`.
        if let Err(e) = written {
            return if e.kind() == io::ErrorKind::BrokenPipe {
                Ok(EXIT_OK)
            } else {
                Err(format!("failed writing to stdout: {e}"))
            };
        }
    }
    Ok(EXIT_OK)
}

fn get(args: &[String]) -> Result<u8, String> {
    let spec = args.first().ok_or("missing repository spec for get")?;
    if args.len() > 1 {
        return Err("expected a single repository spec for get".to_string());
    }

    let target = spec::parse(spec)?;
    let root = root::resolve()?;
    let dest = get::run(&root, &target)?;
    println!("{}", dest.display());
    Ok(EXIT_OK)
}

fn create(args: &[String]) -> Result<u8, String> {
    let spec = args.first().ok_or("missing repository spec for create")?;
    if args.len() > 1 {
        return Err("expected a single repository spec for create".to_string());
    }

    let target = spec::parse(spec)?;
    let root = root::resolve()?;
    let dest = create::run(&root, &target)?;
    println!("{}", dest.display());
    Ok(EXIT_OK)
}

fn rm(args: &[String]) -> Result<u8, String> {
    let spec = args.first().ok_or("missing repository spec for rm")?;
    if args.len() > 1 {
        return Err("expected a single repository spec for rm".to_string());
    }

    let target = spec::parse(spec)?;
    let root = root::resolve()?;
    rm::run(&root, &target)?;
    Ok(EXIT_OK)
}

fn prune(args: &[String]) -> Result<u8, String> {
    if let Some(arg) = args.first() {
        return Err(format!("unexpected argument for prune: {arg}"));
    }

    let root = root::resolve()?;
    Ok(match prune::run(&root)? {
        prune::Outcome::Done => EXIT_OK,
        prune::Outcome::Declined => EXIT_NO_RESULT,
        prune::Outcome::Failed => EXIT_ERROR,
    })
}
