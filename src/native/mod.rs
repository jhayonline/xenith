pub mod analyzer;
pub mod cache;
pub mod check;
mod checks;
pub mod codegen;
mod compile;
pub mod doctor;
pub mod error;
mod frames;
mod generics;
pub mod hints;
pub mod interface;
mod mutation;
mod names;
pub mod project;
mod reflect;
pub mod runtime;
mod shadow;
pub mod syntax;
pub use error::NativeError;
use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
pub struct BuildArtifact {
    /// The program, or the library if there is no `main`.
    pub executable: PathBuf,
    pub library: bool,
    pub reused: bool,
}
pub fn check_project(p: &project::Project) -> Result<check::TypedProgram, NativeError> {
    let (a, paths) = project::load_program(&p.main_path)?;
    let root_source = fs::read_to_string(&p.main_path).map_err(NativeError::io)?;
    check::check_incremental_with_files(&a, None)
        .map_err(|errors| located_diagnostics(errors, &p.main_path, &root_source, &paths))
}

/// Checks a package for others to use, which has `src/lib.xen` and no program.
pub fn check_package(p: &project::Project) -> Result<(), NativeError> {
    let library = p.library_path();
    let (a, paths) = project::load_program(&library)?;
    let source = fs::read_to_string(&library).map_err(NativeError::io)?;
    let Err(mut errors) = check::check_incremental_with_files(&a, None) else { return Ok(()) };
    errors.retain(|error| error.diagnostic.message != check::MISSING_MAIN);
    if errors.is_empty() {
        return Ok(());
    }
    Err(located_diagnostics(errors, &library, &source, &paths))
}

/// The errors with the file that each one is in.
fn located_diagnostics(
    errors: Vec<check::LocatedDiagnostic>,
    main_path: &Path,
    root_source: &str,
    paths: &[PathBuf],
) -> NativeError {
    let mut entries = vec![(main_path.to_path_buf(), root_source.to_owned(), Vec::new())];
    for located in errors {
        let mut diagnostic = located.diagnostic;
        let source_path = located.file.map(PathBuf::from);
        let is_standard_source = source_path
            .as_ref()
            .is_some_and(|path| path.to_string_lossy().starts_with("std::"));
        let (path, source) = source_path
            .filter(|path| !is_standard_source && (paths.contains(path) || path.is_file()))
            .and_then(|path| fs::read_to_string(&path).ok().map(|source| (path, source)))
            .unwrap_or_else(|| {
                if is_standard_source {
                    diagnostic.span = None;
                }
                (main_path.to_path_buf(), root_source.to_owned())
            });
        if let Some((_, _, diagnostics)) = entries
            .iter_mut()
            .find(|(entry_path, _, _)| *entry_path == path)
        {
            diagnostics.push(diagnostic);
        } else {
            entries.push((path, source, vec![diagnostic]));
        }
    }
    // A generic function is checked once for each type it is used with.
    for (_, _, diagnostics) in &mut entries {
        let mut seen = std::collections::HashSet::new();
        diagnostics.retain(|diagnostic| {
            diagnostic
                .span
                .is_none_or(|span| seen.insert((diagnostic.message.clone(), span.start, span.end)))
        });
    }
    entries.retain(|(_, _, diagnostics)| !diagnostics.is_empty());
    for (_, source, diagnostics) in &mut entries {
        attach_name_spans(source, diagnostics);
    }
    NativeError::diagnostics_many(entries)
}

fn attach_name_spans(source: &str, diagnostics: &mut [syntax::Diagnostic]) {
    let mut occurrences = HashMap::new();
    for diagnostic in diagnostics {
        if let Some(span) = diagnostic.span {
            // The checker reports an unknown name against the whole
            // expression it sits in. Point at the name itself when it
            // occurs there, since the name is what is wrong.
            let unknown = ["unknown name `", "unknown function `"]
                .iter()
                .find_map(|prefix| diagnostic.message.strip_prefix(prefix)?.strip_suffix('`'));
            if let Some(name) = unknown {
                if let Some(name_span) = identifier_spans(source, name)
                    .into_iter()
                    .find(|candidate| candidate.start >= span.start && candidate.end <= span.end)
                {
                    diagnostic.span = Some(name_span);
                }
            }
            continue;
        }
        if let Some((_, tail)) = diagnostic.message.split_once('`') {
            if let Some((name, _)) = tail.split_once('`') {
                let declaration_keyword = if diagnostic.message.starts_with("duplicate function `")
                {
                    Some("fn")
                } else if diagnostic.message.starts_with("duplicate struct `") {
                    Some("struct")
                } else {
                    None
                };
                let spans = declaration_keyword.map_or_else(
                    || code_spans(source, name),
                    |keyword| declaration_spans(source, keyword, name),
                );
                let occurrence = occurrences.entry(diagnostic.message.clone()).or_insert(0);
                let span = if diagnostic.message.starts_with("duplicate binding `")
                    || diagnostic.message.starts_with("duplicate parameter `")
                    || diagnostic.message.starts_with("duplicate function `")
                    || diagnostic.message.starts_with("duplicate struct `")
                {
                    spans.get(*occurrence + 1).or_else(|| spans.last())
                } else {
                    spans.get(*occurrence).or_else(|| spans.last())
                };
                *occurrence += 1;
                if let Some(span) = span {
                    diagnostic.span = Some(*span);
                    continue;
                }
            }
        }
        let keyword = if diagnostic.message.starts_with("if condition") {
            Some("if")
        } else if diagnostic.message.starts_with("while condition") {
            Some("while")
        } else {
            None
        };
        if let Some(keyword) = keyword {
            let spans = code_spans(source, keyword);
            let occurrence = occurrences.entry(diagnostic.message.clone()).or_insert(0);
            diagnostic.span = spans
                .get(*occurrence)
                .copied()
                .or_else(|| spans.last().copied());
            *occurrence += 1;
        }
        let operators = if diagnostic.message.starts_with("numeric operands")
            || diagnostic.message.starts_with("arithmetic operands")
        {
            Some(arithmetic_operator_spans(source))
        } else if diagnostic.message.starts_with("comparison operands")
            || diagnostic.message.starts_with("ordering comparisons")
        {
            Some(comparison_operator_spans(source))
        } else {
            None
        };
        if diagnostic.span.is_none() {
            if let Some(spans) = operators {
                let occurrence = occurrences.entry(diagnostic.message.clone()).or_insert(0);
                diagnostic.span = spans
                    .get(*occurrence)
                    .copied()
                    .or_else(|| spans.last().copied());
                *occurrence += 1;
            }
        }
    }
}

fn identifier_spans(source: &str, name: &str) -> Vec<syntax::Span> {
    source
        .match_indices(name)
        .filter_map(|(start, _)| {
            let end = start + name.len();
            let before = source[..start].chars().next_back();
            let after = source[end..].chars().next();
            let is_identifier_character =
                |character: char| character.is_ascii_alphanumeric() || character == '_';
            if before.is_none_or(|character| !is_identifier_character(character))
                && after.is_none_or(|character| !is_identifier_character(character))
            {
                Some(syntax::Span::new(start, end))
            } else {
                None
            }
        })
        .collect()
}

/// Where a word is written outside comments.
fn code_spans(source: &str, word: &str) -> Vec<syntax::Span> {
    let mut line_start = 0;
    source
        .split_inclusive('\n')
        .flat_map(|line| {
            let code = line.split_once('#').map_or(line, |(code, _)| code);
            let spans = identifier_spans(code, word)
                .into_iter()
                .map(|span| syntax::Span::new(line_start + span.start, line_start + span.end))
                .collect::<Vec<_>>();
            line_start += line.len();
            spans
        })
        .collect()
}

fn declaration_spans(source: &str, keyword: &str, name: &str) -> Vec<syntax::Span> {
    code_spans(source, keyword)
        .into_iter()
        .filter_map(|keyword_span| {
            let rest = &source[keyword_span.end..];
            let start = keyword_span.end + rest.len() - rest.trim_start().len();
            let end = start + name.len();
            (source.get(start..end) == Some(name)
                && source[end..]
                    .chars()
                    .next()
                    .is_none_or(|character| !character.is_ascii_alphanumeric() && character != '_'))
            .then_some(syntax::Span::new(start, end))
        })
        .collect()
}

fn arithmetic_operator_spans(source: &str) -> Vec<syntax::Span> {
    operator_spans(source, |character| {
        matches!(character, '+' | '-' | '*' | '/')
    })
}

fn comparison_operator_spans(source: &str) -> Vec<syntax::Span> {
    operator_spans(source, |character| {
        matches!(character, '<' | '>' | '=' | '!')
    })
}

fn operator_spans(source: &str, is_operator: impl Fn(char) -> bool) -> Vec<syntax::Span> {
    let mut spans = Vec::new();
    let mut characters = source.char_indices().peekable();
    while let Some((start, character)) = characters.next() {
        if character == '#' {
            while let Some((_, character)) = characters.next() {
                if character == '\n' {
                    break;
                }
            }
            continue;
        }
        if !is_operator(character)
            || (character == '-' && characters.peek().is_some_and(|(_, next)| *next == '>'))
        {
            continue;
        }
        let mut end = start + character.len_utf8();
        if matches!(character, '<' | '>' | '=' | '!')
            && characters.peek().is_some_and(|(_, next)| *next == '=')
        {
            let (next_start, next) = characters.next().unwrap();
            end = next_start + next.len_utf8();
        }
        spans.push(syntax::Span::new(start, end));
    }
    spans
}
pub fn build(p: &project::Project) -> Result<BuildArtifact, NativeError> {
    let (program, sources) = project::load_program(&p.main_path)?;
    let s = fs::read_to_string(&p.main_path).map_err(NativeError::io)?;
    let d = p.target_dir.join("host/debug");
    fs::create_dir_all(&d).map_err(NativeError::io)?;
    let n = p.root.file_name().unwrap().to_string_lossy();
    let library = interface::is_library(&program);
    let x = d.join(if library {
        format!("{}{n}{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX)
    } else {
        n.to_string()
    });
    let stamp = d.join(".xenith-fingerprint");
    let f = cache::fingerprint(&p.manifest_path, &sources)?;
    if x.is_file() && fs::read_to_string(&stamp).ok().as_deref() == Some(&f) {
        return Ok(BuildArtifact {
            executable: x,
            library,
            reused: true,
        });
    }
    let t = check::check_incremental_with_files(&program, None)
        .map_err(|errors| located_diagnostics(errors, &p.main_path, &s, &sources))?;
    let o = d.join("main.o.tmp");
    let tmp = d.join(format!("{n}.tmp"));
    codegen::emit_object(&t, &o)?;
    if library {
        codegen::link_library(&o, &tmp)?;
    } else {
        codegen::link_host(&o, &tmp)?;
    }
    fs::rename(tmp, &x).map_err(NativeError::io)?;
    fs::write(stamp, f).map_err(NativeError::io)?;
    Ok(BuildArtifact {
        executable: x,
        library,
        reused: false,
    })
}
pub fn run(p: &project::Project) -> Result<i32, NativeError> {
    run_with_args(p, std::iter::empty())
}
pub fn run_with_args(
    p: &project::Project,
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<i32, NativeError> {
    let a = build(p)?;
    if a.library {
        return Err(NativeError::usage(
            "this project has no `main`, so it is a library for another program to load",
        ));
    }
    let mut arguments = arguments.into_iter().peekable();
    if arguments.peek().is_some_and(|argument| argument == "--") {
        arguments.next();
    }
    Ok(Command::new(a.executable)
        .args(arguments)
        .status()
        .map_err(NativeError::io)?
        .code()
        .unwrap_or(1))
}
