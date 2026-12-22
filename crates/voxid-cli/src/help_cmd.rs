//! Explicit `voxid help` subcommand for human-readable and AI JSON help
//! (docs/adr/0055-cli-help-human-and-ai-json.md).

use std::fmt::Write as _;
use std::process::ExitCode;

use clap::{Arg, ArgAction, Args, Command};
use serde::Serialize;

/// Arguments for `voxid help [<SUBCOMMAND>...] [--human | --ai]`.
#[derive(Debug, Args)]
pub struct HelpArgs {
    /// Target subcommand path (e.g. `devices gain` or `perf report`)
    #[arg(value_name = "SUBCOMMAND")]
    pub subcommands: Vec<String>,

    /// Output human-readable help text (default)
    #[arg(long, conflicts_with = "ai")]
    pub human: bool,

    /// Output machine-readable JSON for AI agents
    #[arg(long, conflicts_with = "human")]
    pub ai: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct HelpAiDocument {
    schema_version: &'static str,
    command: String,
    path: Vec<String>,
    about: Option<String>,
    usage: String,
    args: Vec<HelpAiArg>,
    options: Vec<HelpAiOption>,
    subcommands: Vec<HelpAiSubcommand>,
    examples: Vec<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct HelpAiArg {
    name: String,
    value_name: Option<String>,
    required: bool,
    multiple: bool,
    help: Option<String>,
    possible_values: Vec<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct HelpAiOption {
    long: Option<String>,
    short: Option<String>,
    value_name: Option<String>,
    required: bool,
    takes_value: bool,
    help: Option<String>,
    possible_values: Vec<String>,
    env: Option<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct HelpAiSubcommand {
    name: String,
    about: Option<String>,
}

/// Prints root human-readable help when `voxid` is invoked with no subcommand.
pub fn run_root_human_help(root: &mut Command) -> ExitCode {
    run_help(
        root,
        HelpArgs {
            subcommands: Vec::new(),
            human: true,
            ai: false,
        },
    )
}

/// Executes `voxid help [<SUBCOMMAND>...] [--human | --ai]`.
pub fn run_help(root: &mut Command, args: HelpArgs) -> ExitCode {
    root.build();

    let mut path = vec![root.get_name().to_string()];
    let mut current = root;

    for segment in &args.subcommands {
        if let Some(next) = current.find_subcommand_mut(segment) {
            path.push(next.get_name().to_string());
            current = next;
        } else {
            let attempted = path
                .iter()
                .chain(std::iter::once(segment))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            eprintln!("voxid: error: unknown subcommand '{segment}' in `{attempted}`");
            return ExitCode::FAILURE;
        }
    }

    if args.ai {
        let doc = build_ai_document(current, path);
        match serde_json::to_string_pretty(&doc) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("voxid: error: failed to serialize help JSON: {error}");
                ExitCode::FAILURE
            }
        }
    } else {
        print!("{}", render_human_help(current, &path));
        ExitCode::SUCCESS
    }
}

fn render_human_help(cmd: &mut Command, path: &[String]) -> String {
    let mut out = cmd.render_help().to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }

    let examples = examples_for_path(path);
    if !examples.is_empty() {
        out.push_str("\nExamples:\n");
        for ex in examples {
            let _ = writeln!(out, "  {ex}");
        }
    }

    out.push_str(
        "\nAI Help:\n  voxid help [<SUBCOMMAND>...] --ai  Output machine-readable JSON help\n",
    );
    out
}

fn build_ai_document(cmd: &mut Command, path: Vec<String>) -> HelpAiDocument {
    let raw_usage = cmd.render_usage().to_string();
    let usage = raw_usage
        .strip_prefix("Usage:")
        .unwrap_or(&raw_usage)
        .trim()
        .to_string();

    let args = cmd.get_positionals().map(build_ai_arg).collect();
    let options = cmd
        .get_arguments()
        .filter(|arg| !arg.is_positional() && !arg.is_hide_set())
        .map(build_ai_option)
        .collect();
    let subcommands = cmd
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set())
        .map(|sub| HelpAiSubcommand {
            name: sub.get_name().to_string(),
            about: sub.get_about().map(ToString::to_string),
        })
        .collect();
    let examples = examples_for_path(&path)
        .into_iter()
        .map(str::to_string)
        .collect();

    HelpAiDocument {
        schema_version: "1",
        command: cmd.get_name().to_string(),
        path,
        about: cmd.get_about().map(ToString::to_string),
        usage,
        args,
        options,
        subcommands,
        examples,
    }
}

fn build_ai_arg(arg: &Arg) -> HelpAiArg {
    let multiple = arg.get_num_args().is_some_and(|r| r.max_values() > 1)
        || matches!(arg.get_action(), ArgAction::Append);
    HelpAiArg {
        name: arg.get_id().as_str().to_string(),
        value_name: first_value_name(arg),
        required: arg.is_required_set(),
        multiple,
        help: arg.get_help().map(ToString::to_string),
        possible_values: possible_values(arg),
    }
}

fn build_ai_option(arg: &Arg) -> HelpAiOption {
    HelpAiOption {
        long: arg.get_long().map(str::to_string),
        short: arg.get_short().map(|c| c.to_string()),
        value_name: first_value_name(arg),
        required: arg.is_required_set(),
        takes_value: arg.get_action().takes_values(),
        help: arg.get_help().map(ToString::to_string),
        possible_values: possible_values(arg),
        env: arg.get_env().map(|os| os.to_string_lossy().into_owned()),
    }
}

fn first_value_name(arg: &Arg) -> Option<String> {
    arg.get_value_names()
        .and_then(|names| names.first().map(|s| s.as_str().to_string()))
}

fn possible_values(arg: &Arg) -> Vec<String> {
    arg.get_possible_values()
        .into_iter()
        .filter(|pv| !pv.is_hide_set())
        .map(|pv| pv.get_name().to_string())
        .collect()
}

fn examples_for_path(path: &[String]) -> Vec<&'static str> {
    let key = path.join(" ");
    match key.as_str() {
        "voxid" => vec![
            "voxid status",
            "voxid devices list",
            "voxid help devices gain --ai",
        ],
        "voxid help" => vec![
            "voxid help",
            "voxid help --ai",
            "voxid help devices gain --ai",
        ],
        "voxid status" => vec!["voxid status"],
        "voxid devices" => vec![
            "voxid devices list",
            "voxid devices gain --id mic --db -3.0",
        ],
        "voxid devices list" => vec!["voxid devices list"],
        "voxid devices gain" => vec!["voxid devices gain --id mic --db -3.0"],
        "voxid devices add" => vec!["voxid devices add --id mic --kind input --name \"Mic\""],
        "voxid bgm" => vec![
            "voxid bgm play --track bgm_1 --mode fade --fade-seconds 1.5",
            "voxid bgm switch bgm_2 --mode fade",
        ],
        "voxid bgm switch" => vec!["voxid bgm switch bgm_2 --mode fade --fade-seconds 1.5"],
        "voxid bgm add-track" => vec!["voxid bgm add-track --file music.mp3 --name \"Opening\""],
        "voxid bgm remove-track" => vec!["voxid bgm remove-track bgm-1"],
        "voxid foley" => vec![
            "voxid foley add --file rain.wav",
            "voxid foley play foley-1 on",
        ],
        "voxid foley play" => vec!["voxid foley play foley-1 on"],
        "voxid se" => vec!["voxid se trigger main applause"],
        "voxid se trigger" => vec!["voxid se trigger main applause"],
        "voxid perf" => vec!["voxid perf status", "voxid perf report"],
        "voxid perf report" => vec!["voxid perf report", "voxid perf report --format json"],
        "voxid group" => vec!["voxid group list"],
        "voxid send" => vec!["voxid send set --input mic --bus main --db 0.0"],
        "voxid bus" => vec!["voxid bus list"],
        "voxid snapshot" => vec!["voxid snapshot list"],
        "voxid profile" => vec!["voxid profile list"],
        "voxid monitor" => vec!["voxid monitor status"],
        "voxid run" => vec!["voxid run --foreground"],
        "voxid driver" => vec!["voxid driver status"],
        "voxid service" => vec!["voxid service status"],
        "voxid record" => vec!["voxid record status"],
        "voxid record repair" => vec![
            "voxid record repair take.wav",
            "voxid record repair --write take.wav",
        ],
        "voxid ducking" => vec!["voxid ducking list"],
        _ => Vec::new(),
    }
}
