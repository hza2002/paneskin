use std::ffi::OsString;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run an application through a transparent terminal session
    #[command(override_usage = "paneskin run -- <PROGRAM> [ARGS]...")]
    Run {
        /// Application executable followed by its arguments, passed without a shell
        #[arg(last = true, required = true, num_args = 1.., value_name = "PROGRAM")]
        command: Vec<OsString>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Run { command } => {
            // clap guarantees at least one value, including non-UTF-8 arguments.
            match paneskin_runtime::run(&command[0], &command[1..]) {
                Ok(status) => finish(status.code(), status.signal()),
                Err(error) => {
                    eprintln!("[PaneSkin 错误] PS_SESSION_FAILED: {error}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn finish(code: Option<i32>, signal: Option<i32>) -> ExitCode {
    if let Some(code) = code {
        return ExitCode::from(code as u8);
    }
    if let Some(signal) = signal {
        // Session has already restored the terminal and released its resources.
        // Preserve signal termination for a supervising shell/process, not only
        // its conventional numeric exit-code approximation.
        if let Err(error) = signal_hook::low_level::emulate_default_handler(signal) {
            eprintln!(
                "[PaneSkin 错误] PS_SIGNAL_FORWARD_FAILED: could not preserve child termination signal: {error}"
            );
        }
        return ExitCode::from((128 + signal) as u8);
    }
    eprintln!(
        "[PaneSkin 错误] PS_INVALID_EXIT_STATUS: application ended without an exit code or termination signal"
    );
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    fn parse_command(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
        let Cli {
            command: Commands::Run { command },
        } = Cli::try_parse_from(args).expect("valid application invocation");
        command
    }

    #[test]
    fn preserves_argument_boundaries_and_hyphens() {
        let args = [
            "paneskin",
            "run",
            "--",
            "codex",
            "--help",
            "two words",
            "",
            "--",
            "$HOME",
            "$(touch should-not-exist)",
        ];
        let command = parse_command(args.map(OsString::from));
        assert_eq!(
            command,
            args[3..].iter().map(OsString::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn requires_program_after_separator() {
        for args in [vec!["paneskin", "run"], vec!["paneskin", "run", "--"]] {
            assert_eq!(
                Cli::try_parse_from(args).unwrap_err().kind(),
                ErrorKind::MissingRequiredArgument
            );
        }
        assert!(Cli::try_parse_from(["paneskin", "run", "codex"]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_program_and_arguments() {
        use std::os::unix::ffi::OsStringExt;

        let program = OsString::from_vec(b"tool-\xff".to_vec());
        let argument = OsString::from_vec(b"arg-\xfe".to_vec());
        let command = parse_command([
            "paneskin".into(),
            "run".into(),
            "--".into(),
            program.clone(),
            argument.clone(),
        ]);
        assert_eq!(command, vec![program, argument]);
    }

    #[test]
    fn command_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[cfg(unix)]
    #[test]
    fn preserves_signal_termination() {
        use std::os::unix::process::ExitStatusExt;

        if std::env::var_os("PANESKIN_TEST_TERMINATE").is_some() {
            let _ = finish(None, Some(signal_hook::consts::SIGTERM));
            panic!("SIGTERM unexpectedly returned");
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::preserves_signal_termination",
                "--nocapture",
            ])
            .env("PANESKIN_TEST_TERMINATE", "1")
            .output()
            .unwrap();
        assert_eq!(output.status.signal(), Some(signal_hook::consts::SIGTERM));
    }
}
