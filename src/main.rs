use std::{env, ffi::OsString};
use xenith::native::{
    self, NativeError,
    error::{json_object, json_string},
};

#[derive(Clone, Copy, PartialEq)]
enum MessageFormat {
    Human,
    Json,
}

fn fail(error: NativeError) -> ! {
    eprintln!("error: {error}");
    std::process::exit(error.exit_code())
}

/// End a `--message-format json` command: one record per diagnostic, or one
/// `error` record for any other failure, then the command's summary record.
fn fail_json(command: &str, error: NativeError) -> ! {
    let records = error.diagnostic_records();
    if records.is_empty() {
        println!(
            "{}",
            json_object(&[
                ("type", json_string("error")),
                ("kind", json_string(error.kind())),
                ("message", json_string(&error.to_string())),
            ])
        );
    }
    for record in records {
        println!("{}", record.to_json());
    }
    println!(
        "{}",
        json_object(&[("type", json_string(command)), ("success", "false".into())])
    );
    std::process::exit(error.exit_code())
}

/// `--message-format human|json`, the only option `check` and `build` take.
fn message_format(args: impl Iterator<Item = OsString>) -> MessageFormat {
    let args: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
    let mut format = MessageFormat::Human;
    let mut index = 0;
    while index < args.len() {
        let value = if let Some(value) = args[index].strip_prefix("--message-format=") {
            value.to_string()
        } else if args[index] == "--message-format" {
            index += 1;
            args.get(index).cloned().unwrap_or_default()
        } else {
            fail(NativeError::usage(format!("unknown option `{}`", args[index])));
        };
        format = match value.as_str() {
            "human" => MessageFormat::Human,
            "json" => MessageFormat::Json,
            _ => fail(NativeError::usage(
                "`--message-format` takes `human` or `json`",
            )),
        };
        index += 1;
    }
    format
}

fn main() {
    let mut args = env::args_os();
    let _ = args.next();
    let Some(command) = args.next() else {
        fail(NativeError::usage(
            "expected `new`, `check`, `build`, `run`, `doctor`, or `--version`",
        ));
    };
    match command.to_string_lossy().as_ref() {
        "--version" | "-V" | "version" => {
            println!(
                "xenith {} (edition {})",
                native::project::VERSION,
                native::project::EDITION
            );
        }
        "doctor" => {
            let checks = native::doctor::run();
            for check in &checks {
                let status = if check.ok { "ok  " } else { "FAIL" };
                let mut lines = check.detail.lines();
                println!("{status} {:<6} {}", check.name, lines.next().unwrap_or(""));
                for line in lines {
                    println!("            {line}");
                }
            }
            if checks.iter().any(|check| !check.ok) {
                std::process::exit(3);
            }
        }
        "new" => {
            let Some(name) = args.next() else {
                fail(NativeError::usage("`xenith new` requires a package name"));
            };
            if args.next().is_some() {
                fail(NativeError::usage("`xenith new` accepts one package name"));
            }
            let root = env::current_dir().unwrap_or_else(|e| fail(NativeError::io(e)));
            native::project::create_project(&root, &name.to_string_lossy())
                .unwrap_or_else(|error| fail(error));
        }
        "check" => {
            let format = message_format(args);
            let result = env::current_dir()
                .map_err(NativeError::io)
                .and_then(|root| native::project::Project::discover(&root))
                .and_then(|project| {
                    if project.is_package() {
                        native::check_package(&project)?;
                    } else {
                        native::check_project(&project)?;
                    }
                    Ok(project)
                });
            match (result, format) {
                (Ok(project), MessageFormat::Human) => {
                    println!("Checked {}", project.root.display())
                }
                (Ok(_), MessageFormat::Json) => println!(
                    "{}",
                    json_object(&[("type", json_string("check")), ("success", "true".into())])
                ),
                (Err(error), MessageFormat::Human) => fail(error),
                (Err(error), MessageFormat::Json) => fail_json("check", error),
            }
        }
        "build" => {
            let format = message_format(args);
            let result = env::current_dir()
                .map_err(NativeError::io)
                .and_then(|root| native::project::Project::discover(&root))
                .and_then(|project| native::build(&project));
            match (result, format) {
                (Ok(artifact), MessageFormat::Human) => println!(
                    "{} {}",
                    if artifact.reused { "Fresh" } else { "Built" },
                    artifact.executable.display()
                ),
                (Ok(artifact), MessageFormat::Json) => println!(
                    "{}",
                    json_object(&[
                        ("type", json_string("build")),
                        ("success", "true".into()),
                        ("fresh", artifact.reused.to_string()),
                        (
                            "executable",
                            json_string(&artifact.executable.display().to_string())
                        ),
                    ])
                ),
                (Err(error), MessageFormat::Human) => fail(error),
                (Err(error), MessageFormat::Json) => fail_json("build", error),
            }
        }
        "run" => {
            let root = env::current_dir().unwrap_or_else(|e| fail(NativeError::io(e)));
            let project = native::project::Project::discover(&root).unwrap_or_else(|e| fail(e));
            std::process::exit(
                native::run_with_args(&project, args).unwrap_or_else(|error| fail(error)),
            );
        }
        _ => fail(NativeError::usage(
            "expected `new`, `check`, `build`, `run`, `doctor`, or `--version`",
        )),
    }
}
