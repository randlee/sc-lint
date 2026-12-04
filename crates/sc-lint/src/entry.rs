//! Process entry points: argument parsing, command execution, and output
//! emission shared by the binary and the Python bindings.

use clap::CommandFactory;
use clap::Parser;
use serde_json::Value;
use std::ffi::OsString;
use std::process::ExitCode;

use crate::Cli;
use crate::CommandEnvelope;
use crate::cli::OutputMode;
use crate::command;
use crate::command::CommandContext;
use crate::command::DispatchTelemetry;
use crate::config;
use crate::config::LoadedConfig;
use crate::consts;
use crate::error::CliError;
use crate::render;
use crate::render::RenderedOutput;

pub struct ImmediateOutcome {
    pub(crate) rendered: render::RenderedOutput,
    pub(crate) exit_code: u8,
}

impl ImmediateOutcome {
    pub fn write(self) -> ExitCode {
        ExitCode::from(self.write_code())
    }

    pub fn write_code(self) -> u8 {
        emit_rendered_output(self.rendered, self.exit_code)
    }
}

pub enum ParsedInvocation {
    Ready(Cli),
    Immediate(ImmediateOutcome),
}

impl ParsedInvocation {
    pub fn parse<I, T>(args: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        parse_args(args)
    }
}

impl RenderedOutput {
    pub fn render_failure(command_id: &str, json_mode: bool, error: &CliError) -> Self {
        render_failure(command_id, json_mode, error)
    }

    pub fn write(self, exit_code: u8) -> ExitCode {
        write_rendered_output(self, exit_code)
    }
}

pub struct ExecutionOutcome {
    pub rendered: RenderedOutput,
    pub exit_code: u8,
    pub ok: bool,
    pub summary: String,
    pub error: Option<CliError>,
    pub dispatch: Option<DispatchTelemetry>,
}

impl ExecutionOutcome {
    pub fn run(context: CommandContext, loaded_config: &LoadedConfig, json_mode: bool) -> Self {
        execute(context, loaded_config, json_mode)
    }
}

pub fn run<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    ExitCode::from(run_code(args))
}

/// Runs the CLI and returns the process exit code without terminating the
/// process. Embedders (the Python bindings) use this entry point.
pub fn run_code<I, T>(args: I) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    match parse_args(args) {
        ParsedInvocation::Ready(cli) => {
            let context = match command::CommandContext::from_cli(&cli) {
                Ok(context) => context,
                Err(error) => {
                    let rendered = render_error(
                        consts::ACTION_CLI_PARSE_ERROR,
                        OutputMode::from_json_flag(cli.json),
                        &error,
                    );
                    return emit_rendered_output(rendered, error.exit_code());
                }
            };
            let loaded_config = match config::LoadedConfig::load(&cli, &context) {
                Ok(loaded_config) => loaded_config,
                Err(error) => {
                    let rendered = render_error(
                        context.command_id(),
                        OutputMode::from_json_flag(cli.json),
                        &error,
                    );
                    return emit_rendered_output(rendered, error.exit_code());
                }
            };
            let outcome = execute(context, &loaded_config, cli.json);
            emit_rendered_output(outcome.rendered, outcome.exit_code)
        }
        ParsedInvocation::Immediate(outcome) => outcome.write_code(),
    }
}

pub(crate) fn parse_args<I, T>(args: I) -> ParsedInvocation
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let argv: Vec<OsString> = args.into_iter().map(Into::into).collect();
    if argv.len() == 1 {
        return ParsedInvocation::Immediate(ImmediateOutcome {
            rendered: render::RenderedOutput::stdout(Cli::command().render_help().to_string()),
            exit_code: consts::EXIT_SUCCESS,
        });
    }
    match Cli::try_parse_from(argv.clone()) {
        Ok(cli) => ParsedInvocation::Ready(cli),
        Err(error) => ParsedInvocation::Immediate(handle_parse_error(&argv, error)),
    }
}

pub(crate) fn execute(
    context: CommandContext,
    loaded_config: &LoadedConfig,
    json_mode: bool,
) -> ExecutionOutcome {
    let result = command::execute(&context, loaded_config);
    let output_mode = OutputMode::from_json_flag(json_mode);
    match result {
        Ok(success) => {
            let envelope = CommandEnvelope::success(context.command_id(), success.data);
            let rendered = render_success(&context, output_mode, &envelope);
            let summary = envelope
                .data
                .as_ref()
                .and_then(|value| value.get(consts::FIELD_SUMMARY))
                .and_then(Value::as_str)
                .unwrap_or("command completed")
                .to_string();
            ExecutionOutcome {
                rendered,
                exit_code: verdict_exit_code(context.id(), envelope.data.as_ref()),
                ok: true,
                summary,
                error: None,
                dispatch: success.dispatch,
            }
        }
        Err(error) => {
            let exit_code = error.exit_code();
            let summary = error.message.clone();
            let rendered = render_error(context.command_id(), output_mode, &error);
            ExecutionOutcome {
                rendered,
                exit_code,
                ok: false,
                summary,
                error: Some(error),
                dispatch: None,
            }
        }
    }
}

/// Returns the business-verdict exit code for successful analyzer lint runs.
pub(crate) fn verdict_exit_code(command_id: command::CommandId, data: Option<&Value>) -> u8 {
    let failed = data
        .and_then(|value| value.get(consts::FIELD_STATUS))
        .and_then(Value::as_str)
        == Some(consts::STATUS_FAIL);
    if (command_id.is_analyzer_lint() || command_id == command::CommandId::LintLineCounts) && failed
    {
        consts::EXIT_VERDICT_FAIL
    } else {
        consts::EXIT_SUCCESS
    }
}

fn handle_parse_error(argv: &[OsString], error: clap::Error) -> ImmediateOutcome {
    use clap::error::ErrorKind;

    let json_mode = argv.iter().any(|value| value == "--json");
    match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => ImmediateOutcome {
            rendered: render::RenderedOutput::stdout(error.to_string()),
            exit_code: consts::EXIT_SUCCESS,
        },
        _ => {
            let (usage, help_path) = parse_error_context(argv);
            let message = error
                .render()
                .to_string()
                .lines()
                .filter(|line| !line.starts_with("Usage:"))
                .collect::<Vec<_>>()
                .join("\n");
            let message = format!("{message}\n{usage}");
            let cli_error = CliError::usage(message).with_suggested_action(format!(
                "Run `{help_path} --help` to inspect the supported command surface."
            ));
            ImmediateOutcome {
                rendered: render_error(
                    consts::ACTION_CLI_PARSE_ERROR,
                    OutputMode::from_json_flag(json_mode),
                    &cli_error,
                ),
                exit_code: cli_error.exit_code(),
            }
        }
    }
}

fn parse_error_context(argv: &[OsString]) -> (String, String) {
    let mut command = Cli::command();
    let mut path = Vec::new();
    let mut args = argv.iter().skip(1).peekable();
    while let Some(value) = args.next() {
        let token = value.to_string_lossy();
        if matches!(token.as_ref(), "--root" | "--config" | "--log-root") {
            args.next();
            continue;
        }
        if matches!(token.as_ref(), "--json" | "--version" | "--log-console")
            || token.starts_with('-')
        {
            continue;
        }
        let Some(subcommand) = command.find_subcommand_mut(token.as_ref()) else {
            break;
        };
        path.push(token.to_string());
        command = subcommand.clone();
    }
    let help_path = if path.is_empty() {
        "sc-lint".to_string()
    } else {
        format!("sc-lint {}", path.join(" "))
    };
    let usage = command.render_usage().to_string();
    let usage = if path.is_empty() {
        usage
    } else {
        let parent_path = path[..path.len() - 1].join(" ");
        let prefix = if parent_path.is_empty() {
            "sc-lint".to_string()
        } else {
            format!("sc-lint {parent_path}")
        };
        usage.replacen("Usage: ", &format!("Usage: {prefix} "), 1)
    };
    (usage, help_path)
}

fn render_success(
    context: &command::CommandContext,
    output_mode: OutputMode,
    envelope: &CommandEnvelope<Value>,
) -> render::RenderedOutput {
    if output_mode.is_json() {
        render::RenderedOutput::stdout(render::render_success_json(envelope))
    } else {
        render::RenderedOutput::stdout(render::render_success_human(context, envelope))
    }
}

fn render_error(
    command_id: &str,
    output_mode: OutputMode,
    error: &CliError,
) -> render::RenderedOutput {
    if output_mode.is_json() {
        render::RenderedOutput::stderr(render::render_error_json(command_id, error))
    } else {
        render::RenderedOutput::stderr(render::render_error_human(command_id, error))
    }
}

pub(crate) fn render_failure(
    command_id: &str,
    json_mode: bool,
    error: &CliError,
) -> RenderedOutput {
    render_error(command_id, OutputMode::from_json_flag(json_mode), error)
}

pub(crate) fn write_rendered_output(rendered: RenderedOutput, exit_code: u8) -> ExitCode {
    ExitCode::from(emit_rendered_output(rendered, exit_code))
}

fn emit_rendered_output(rendered: RenderedOutput, exit_code: u8) -> u8 {
    if let Some(stdout) = rendered.stdout {
        println!("{stdout}");
    }
    if let Some(stderr) = rendered.stderr {
        eprintln!("{stderr}");
    }
    exit_code
}

/// Returns the `sc-lint version` JSON payload as a string.
pub fn version_json() -> String {
    command::version_payload().to_string()
}

#[cfg(test)]
pub(crate) fn help_text() -> String {
    let mut command = Cli::command();
    let mut bytes = Vec::new();
    command
        .write_long_help(&mut bytes)
        .expect("help text writes to a buffer");
    String::from_utf8(bytes).expect("clap help output is valid utf-8")
}
