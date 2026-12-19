//! `whosgot completions <shell>`: static completion scripts (live port and project names
//! need dynamic completion, which is not built yet).

use clap::CommandFactory;
use clap_complete::{Shell as Sh, generate};

use super::Outcome;
use crate::cli::{Cli, Shell};

pub fn run(shell: Shell) -> Outcome {
    let mut cmd = Cli::command();
    let out = &mut std::io::stdout();
    match shell {
        Shell::Bash => generate(Sh::Bash, &mut cmd, "whosgot", out),
        Shell::Zsh => generate(Sh::Zsh, &mut cmd, "whosgot", out),
        Shell::Fish => generate(Sh::Fish, &mut cmd, "whosgot", out),
        Shell::Powershell => generate(Sh::PowerShell, &mut cmd, "whosgot", out),
        Shell::Elvish => generate(Sh::Elvish, &mut cmd, "whosgot", out),
        Shell::Nushell => generate(clap_complete_nushell::Nushell, &mut cmd, "whosgot", out),
    }
    Ok(0)
}
