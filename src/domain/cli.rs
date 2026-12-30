//! Command-line argument parsing and startup directory handling.

use std::path::PathBuf;

pub fn apply_startup_dir(arg_dir: Option<PathBuf>) -> bool {
    let env_dir = std::env::var_os("MICRO_IDE_CWD").map(PathBuf::from);
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("MICRO_IDE_CWD") };
    let has_explicit_dir = arg_dir.is_some() || env_dir.is_some();
    for candidate in [arg_dir, env_dir].into_iter().flatten() {
        if candidate.is_dir() && std::env::set_current_dir(&candidate).is_ok() {
            return true;
        }
    }
    has_explicit_dir
}

#[derive(Debug, PartialEq, Eq)]
pub enum CliCommand {
    Run,
    PrintHelp,
    PrintVersion,
    CheckUpdate,
    Update,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupRecentsOverride {
    Auto,
    ForceOpen,
    ForceSkip,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CliArgs {
    pub command: CliCommand,
    pub startup_dir: Option<PathBuf>,
    pub recents_override: StartupRecentsOverride,
}

pub fn version_output() -> &'static str {
    concat!("micro-ide ", env!("CARGO_PKG_VERSION"))
}

pub fn help_output() -> String {
    format!(
        "{version}\nLightweight terminal IDE for Git workflows and AI coding agents\n\nUSAGE:\n  micro-ide [OPTIONS] [PATH]\n  micro-ide update\n\nARGS:\n  [PATH]             Directory to open on startup (defaults to current directory)\n\nCOMMANDS:\n  update             Download and install the latest release in place\n\nOPTIONS:\n  -r, --recents      Always open the Recents modal on startup\n  -R, --no-recents   Do not open the Recents modal on startup\n      --check-update Check if a newer release is available and exit\n      --update       Download and install the latest release in place\n  -h, --help         Print this help message and exit\n  -V, --version      Print version information and exit",
        version = version_output()
    )
}

pub fn parse_cli_args<I, S>(args: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut command = CliCommand::Run;
    let mut startup_dir: Option<PathBuf> = None;
    let mut recents_override = StartupRecentsOverride::Auto;
    let mut positional_only = false;

    for raw in args {
        let os = raw.as_ref();
        if !positional_only {
            if os == "--" {
                positional_only = true;
                continue;
            }
            if os == "-h" || os == "--help" {
                command = CliCommand::PrintHelp;
                continue;
            }
            if os == "-V" || os == "--version" {
                command = CliCommand::PrintVersion;
                continue;
            }
            if os == "--check-update" {
                command = CliCommand::CheckUpdate;
                continue;
            }
            if os == "--update" {
                command = CliCommand::Update;
                continue;
            }
            if os == "update"
                && command == CliCommand::Run
                && startup_dir.is_none()
                && !std::path::Path::new("update").is_dir()
            {
                command = CliCommand::Update;
                continue;
            }
            if os == "-r" || os == "--recents" {
                recents_override = StartupRecentsOverride::ForceOpen;
                continue;
            }
            if os == "-R" || os == "--no-recents" {
                recents_override = StartupRecentsOverride::ForceSkip;
                continue;
            }
            if let Some(s) = os.to_str()
                && s.starts_with('-')
                && s != "-"
            {
                return Err(format!("Unknown option: {s}"));
            }
        }

        if startup_dir.is_some() {
            return Err(format!("Unexpected argument: {}", os.to_string_lossy()));
        }
        startup_dir = Some(PathBuf::from(os));
    }

    Ok(CliArgs {
        command,
        startup_dir,
        recents_override,
    })
}
