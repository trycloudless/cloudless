//! `cloudless-recover`: restore CloudLess backups offline with the recovery
//! key. See `docs/recovery-cli.md`.

use std::{
    io::{self, IsTerminal},
    process::ExitCode,
};

use clap::Parser;
use cloudless_recover::{
    args::Cli,
    commands::{Terminal, run},
    output::Style,
};
use zeroize::Zeroizing;

/// Parses the arguments, runs the command and exits with its code (0, 1 or 2).
fn main() -> ExitCode {
    let cli = Cli::parse();
    let stdout = io::stdout();
    let color = stdout.is_terminal();
    let mut out = stdout.lock();
    let mut err = io::stderr().lock();
    // rpassword reads from the terminal with echo off; the text is zeroized.
    let prompt = || rpassword::prompt_password("Recovery key: ").map(Zeroizing::new);
    let mut term = Terminal {
        out: &mut out,
        err: &mut err,
        style: Style::new(color),
        prompt: &prompt,
    };
    ExitCode::from(run(cli, &mut term).code())
}
