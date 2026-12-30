mod domain;
mod ui;

use domain::{
    cli::{CliCommand, help_output, parse_cli_args, version_output},
    settings::{absolutize_settings_path, global_settings_file_path, settings_file_path},
    update::{run_cli_check_update, run_cli_update},
};

fn global_settings_path_for_cli() -> std::path::PathBuf {
    let settings_path = absolutize_settings_path(settings_file_path());
    global_settings_file_path()
        .map(absolutize_settings_path)
        .unwrap_or(settings_path)
}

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
        CliCommand::CheckUpdate => {
            if let Err(err) = run_cli_check_update(&global_settings_path_for_cli()) {
                eprintln!("{err}");
                std::process::exit(1);
            }
            Ok(())
        }
        CliCommand::Update => {
            if let Err(err) = run_cli_update(&global_settings_path_for_cli()) {
                eprintln!("{err}");
                std::process::exit(1);
            }
            Ok(())
        }
        CliCommand::Run => ui::runtime::run_tui(cli),
    }
}

#[cfg(test)]
mod tests;
