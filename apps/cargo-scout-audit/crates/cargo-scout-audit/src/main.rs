use cargo_scout_audit::{
    cli_args,
    run::run_scout,
    util::{
        logger::{get_subscriber, init_subscriber},
        print::print_full_error,
    },
};
use clap::{CommandFactory, FromArgMatches, Parser};
use std::{
    env,
    ffi::{OsStr, OsString},
    path::Path,
};
use tracing::level_filters::LevelFilter;

fn parse_options(args: impl IntoIterator<Item = OsString>) -> Result<cli_args::Scout, clap::Error> {
    let mut args = args.into_iter().peekable();
    if args
        .peek()
        .and_then(|program| Path::new(program).file_stem())
        == Some(OsStr::new("stellar-scout"))
    {
        let mut matches = cli_args::Scout::command()
            .bin_name("stellar scout")
            .try_get_matches_from(args)?;
        return cli_args::Scout::from_arg_matches_mut(&mut matches);
    }

    let cli_args::CargoSubCommand::ScoutAudit(opts) = cli_args::Cli::try_parse_from(args)?.subcmd;
    Ok(opts)
}

fn main() {
    let subscriber = get_subscriber(
        "cargo-scout-audit".to_string(),
        LevelFilter::OFF,
        std::io::stdout,
    );
    init_subscriber(subscriber);

    let opts = parse_options(env::args_os()).unwrap_or_else(|error| error.exit());
    match run_scout(opts) {
        Ok(_) => std::process::exit(0),
        Err(e) => {
            print_full_error(&e);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_and_stellar_parse_the_same_scout_options() {
        let flags = ["--filter", "assert-violation", "--", "--locked"];
        let cargo = parse_options(
            ["cargo-scout-audit", "scout-audit"]
                .into_iter()
                .chain(flags)
                .map(OsString::from),
        )
        .unwrap();
        let stellar = parse_options(
            ["/usr/local/bin/stellar-scout"]
                .into_iter()
                .chain(flags)
                .map(OsString::from),
        )
        .unwrap();

        assert_eq!(cargo.filter.as_deref(), Some("assert-violation"));
        assert_eq!(cargo.args, ["--locked"]);
        assert_eq!(stellar.filter, cargo.filter);
        assert_eq!(stellar.args, cargo.args);
    }

    #[test]
    fn stellar_help_uses_plugin_invocation() {
        let error = parse_options(["stellar-scout.exe", "--help"].map(OsString::from)).unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
        assert!(error.to_string().contains("Usage: stellar scout"));
    }
}
