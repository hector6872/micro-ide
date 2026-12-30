mod domain;
mod ui;

use domain::cli::{CliCommand, help_output, parse_cli_args, version_output};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = match parse_cli_args(std::env::args_os().skip(1)) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("{err}\nTry 'micro-ide --help' for more information.");
            std::process::exit(2);
        }
    };

    match cli.command {
        CliCommand::PrintHelp => {
            println!("{}", help_output());
            Ok(())
        }
        CliCommand::PrintVersion => {
            println!("{}", version_output());
            Ok(())
        }
        CliCommand::Run => ui::runtime::run_tui(cli),
    }
}

#[cfg(test)]
mod tests;
