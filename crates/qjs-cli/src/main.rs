//! Command-line entry point for the rewrite.

#[allow(unsafe_code)]
mod allocator;

#[global_allocator]
static GLOBAL_ALLOCATOR: allocator::SizeClassAllocator = allocator::SizeClassAllocator;

use std::{
    env, fs,
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use qjs_runtime::{
    EvalError, ModuleResolveError, ModuleResolver, Runtime, RuntimeOptions, Value, ValueKind,
    module_specifier_code_units, module_specifier_to_utf8_lossy,
};

#[cfg(any(not(target_os = "macos"), test))]
const CLI_THREAD_STACK_BYTES: usize = 16 * 1024 * 1024;

const CLI_RUNTIME_OPTIONS: RuntimeOptions = RuntimeOptions {
    native_stack_bytes: 12 * 1024 * 1024,
    emergency_stack_bytes: 512 * 1024,
    max_js_frames: 200_000,
};

fn cli_runtime() -> Result<Runtime, CliError> {
    Runtime::with_options(CLI_RUNTIME_OPTIONS).map_err(|message| CliError { message })
}

fn usage(command: &str) -> String {
    format!(
        "usage: {command} [--raw] [--error-format=test262] [--test262-host] [--interactive] | {command} [--raw] [--error-format=test262] [--test262-host] [--module [--prelude <file>]] (-e <source> | <file> [script-arg...])"
    )
}

fn help(command: &str) -> String {
    format!(
        "\
quickjs-rust command-line host

Usage:
  {command} [--raw] [--error-format=test262] [--test262-host] [--interactive]
  {command} [--raw] [--error-format=test262] [--test262-host] (-e <source> | <file> [script-arg...])
  {command} [--raw] [--error-format=test262] [--test262-host] --module [--prelude <file>] <module.mjs>

Options:
  -e <source>                 Evaluate source text as a script
  -i, --interactive, --repl   Start an interactive shell
  --module                    Evaluate the input file as an ECMAScript module
  --prelude <file>            Evaluate a script prelude before a module
  --raw                       Print JavaScript string values without Rust debug formatting
  --error-format=test262      Print harness-friendly error metadata
  --test262-host              Install Test262 host primitives on globalThis
  --agent                     Enable the Test262 $262.agent harness in agents builds
  --agent-cannot-block        Make AgentCanSuspend() false in agents builds
  -h, --help                  Show this help text
  -V, --version               Show the CLI version
"
    )
}

enum CliAction {
    ExitOk,
    Repl(HostOptions),
    Module {
        file: String,
        prelude_path: Option<String>,
        options: HostOptions,
    },
    Script {
        source: String,
        script_args: Vec<String>,
        referrer: String,
        options: HostOptions,
    },
}

fn main() -> ExitCode {
    let result = parse_cli_args().and_then(run_action);
    allocator::report_counters();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", error.message);
            ExitCode::FAILURE
        }
    }
}

fn run_action(action: CliAction) -> Result<(), CliError> {
    if matches!(action, CliAction::ExitOk) {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        // `build.rs` links `qjs` with `-Wl,-stack_size,0x1000000` (16 MiB),
        // so the main thread already satisfies `CLI_RUNTIME_OPTIONS`.
        execute(action)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::thread::Builder::new()
            .name("qjs-main".into())
            .stack_size(CLI_THREAD_STACK_BYTES)
            .spawn(move || execute(action))
            .map_err(|error| CliError {
                message: format!("failed to spawn qjs-main thread: {error}"),
            })
            .and_then(|handle| {
                handle.join().unwrap_or_else(|_| {
                    Err(CliError {
                        message: "qjs-main thread panicked".to_owned(),
                    })
                })
            })
    }
}

fn execute(action: CliAction) -> Result<(), CliError> {
    #[cfg(not(test))]
    let _single_threaded = match &action {
        CliAction::ExitOk => None,
        CliAction::Repl(options)
        | CliAction::Module { options, .. }
        | CliAction::Script { options, .. }
            if !options.test262_host && !options.agent_mode =>
        {
            // SAFETY: Neither `$262.agent` nor any other worker thread can
            // spawn when `test262_host` and `agent_mode` are false; on
            // non-macOS the spawning thread is blocked in `handle.join()` until
            // `execute` returns and drops this guard.
            #[allow(unsafe_code)]
            Some(unsafe { allocator::SingleThreadedGuard::enter() })
        }
        _ => None,
    };
    match action {
        CliAction::ExitOk => Ok(()),
        CliAction::Repl(options) => run_repl(options),
        CliAction::Module {
            file,
            prelude_path,
            options,
        } => run_module_with_teardown(
            &file,
            prelude_path.as_deref(),
            options,
            !cfg!(feature = "alloc-counters"),
        ),
        CliAction::Script {
            source,
            script_args,
            referrer,
            options,
        } => run_one_shot_script(&source, &script_args, &referrer, options),
    }
}

fn run_one_shot_script(
    source: &str,
    script_args: &[String],
    referrer: &str,
    options: HostOptions,
) -> Result<(), CliError> {
    let (runtime, result) = eval_script_in_runtime(source, script_args, referrer, options);
    let formatted = match result {
        Ok(value) => Ok(format_value(&value, options.raw_output)),
        Err(error) if options.test262_error_format => Err(format_test262_error(error)),
        Err(error) => Err(CliError {
            message: error.host_message(),
        }),
    };
    if let Ok(line) = &formatted {
        println!("{line}");
        report_execution_counters();
    }
    let _ = io::stdout().flush();
    if !cfg!(feature = "alloc-counters") {
        // One-shot CLI process exits immediately: skip orphan Bacon-Rajan
        // cycle-GC teardown over built-in realms and let the OS reclaim
        // process memory. Library callers, unit tests, agent runs, and
        // `alloc-counters` builds still run full `Runtime::drop`.
        std::mem::forget(runtime);
    }
    formatted.map(|_| ())
}

#[derive(Debug)]
struct CliError {
    message: String,
}

#[derive(Clone, Copy, Default)]
struct HostOptions {
    raw_output: bool,
    test262_error_format: bool,
    test262_host: bool,
    agent_mode: bool,
    agent_cannot_block: bool,
}

fn parse_cli_args() -> Result<CliAction, CliError> {
    let command = command_name();
    let mut args = env::args().skip(1).collect::<Vec<_>>().into_iter();
    let mut options = HostOptions::default();
    let mut module_mode = false;
    let mut interactive_mode = false;
    let mut prelude_path: Option<String> = None;

    loop {
        match args.as_slice().first().map(String::as_str) {
            Some("--raw") => {
                options.raw_output = true;
                args.next();
            }
            Some("-h" | "--help") => {
                print!("{}", help(&command));
                return Ok(CliAction::ExitOk);
            }
            Some("-V" | "--version") => {
                println!("{command} {}", env!("CARGO_PKG_VERSION"));
                return Ok(CliAction::ExitOk);
            }
            Some("--error-format=test262") => {
                options.test262_error_format = true;
                args.next();
            }
            Some("--test262-host") => {
                options.test262_host = true;
                args.next();
            }
            Some("-i" | "--interactive" | "--repl") => {
                interactive_mode = true;
                args.next();
            }
            Some("--agent") => {
                options.agent_mode = true;
                options.test262_host = true;
                args.next();
            }
            Some("--agent-cannot-block") => {
                options.agent_mode = true;
                options.agent_cannot_block = true;
                options.test262_host = true;
                args.next();
            }
            Some("--module") => {
                module_mode = true;
                args.next();
            }
            Some("--prelude") => {
                args.next();
                prelude_path = Some(args.next().ok_or_else(|| CliError {
                    message: "missing path after --prelude".to_owned(),
                })?);
            }
            _ => break,
        }
    }

    if interactive_mode {
        if module_mode {
            return Err(CliError {
                message: "--interactive cannot be combined with --module".to_owned(),
            });
        }
        if prelude_path.is_some() {
            return Err(CliError {
                message: "--interactive cannot be combined with --prelude".to_owned(),
            });
        }
        if !args.as_slice().is_empty() {
            return Err(CliError {
                message: "--interactive does not accept a file or -e source".to_owned(),
            });
        }
        return Ok(CliAction::Repl(options));
    }

    let Some(first) = args.next() else {
        if module_mode {
            return Err(CliError {
                message: usage(&command),
            });
        }
        return Ok(CliAction::Repl(options));
    };

    if module_mode {
        return Ok(CliAction::Module {
            file: first,
            prelude_path,
            options,
        });
    }

    let (source, script_args, referrer) = if first == "-e" {
        let source = args.next().ok_or_else(|| CliError {
            message: "missing source after -e".to_owned(),
        })?;
        let referrer = env::current_dir()
            .map(|dir| dir.join("<eval>").to_string_lossy().into_owned())
            .unwrap_or_else(|_| "<eval>".to_owned());
        (source, vec!["-e".to_owned()], referrer)
    } else {
        let source = fs::read_to_string(&first).map_err(|error| CliError {
            message: format!("failed to read `{first}`: {error}"),
        })?;
        let referrer = fs::canonicalize(&first)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| first.clone());
        let script_args = std::iter::once(first).chain(args).collect();
        (source, script_args, referrer)
    };

    Ok(CliAction::Script {
        source,
        script_args,
        referrer,
        options,
    })
}

/// Prints the runtime's execution counters to stderr, so a diagnostic build can
/// show which execution paths a workload took without disturbing the stdout
/// contract the benchmark harness parses. Compiled out without the feature.
fn report_execution_counters() {
    let Some(counters) = qjs_runtime::counters() else {
        return;
    };
    eprintln!("QJS_PERF_COUNTERS");
    for (name, value) in counters.entries() {
        eprintln!("  {name} {value}");
    }
}

fn command_name() -> String {
    env::args()
        .next()
        .and_then(|arg| {
            Path::new(&arg)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "qjs".to_owned())
}

fn eval_script_in_runtime(
    source: &str,
    script_args: &[String],
    referrer: &str,
    options: HostOptions,
) -> (Option<Runtime>, Result<Value, EvalError>) {
    #[cfg(feature = "agents")]
    if options.agent_mode {
        return (
            None,
            qjs_runtime::eval_classified_with_resolver_in_agent(
                source,
                referrer,
                Box::new(FsResolver),
                !options.agent_cannot_block,
            ),
        );
    }
    let _ = (options.agent_mode, options.agent_cannot_block);
    let runtime = match Runtime::with_options(CLI_RUNTIME_OPTIONS) {
        Ok(runtime) => runtime,
        Err(message) => return (None, Err(EvalError::runtime_message(message))),
    };
    let result = {
        let realm = runtime.main_realm();
        if options.test262_host {
            realm.install_test262_host();
        }
        realm.set_script_args(script_args);
        realm.eval_with_resolver(source, referrer, Box::new(FsResolver))
    };
    (Some(runtime), result)
}

#[cfg(test)]
fn eval_script(
    source: &str,
    script_args: &[String],
    referrer: &str,
    options: HostOptions,
) -> Result<Value, EvalError> {
    eval_script_in_runtime(source, script_args, referrer, options).1
}

fn run_repl(options: HostOptions) -> Result<(), CliError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let prompts = stdin.is_terminal() && stdout.is_terminal();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    run_repl_with_io(&mut input, &mut output, prompts, options)
}

fn run_repl_with_io<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompts: bool,
    options: HostOptions,
) -> Result<(), CliError> {
    let referrer = env::current_dir()
        .map(|dir| dir.join("<repl>").to_string_lossy().into_owned())
        .unwrap_or_else(|_| "<repl>".to_owned());
    let script_args = ["<repl>".to_owned()];
    let runtime = cli_runtime()?;
    let realm = runtime.main_realm();
    if options.test262_host {
        realm.install_test262_host();
    }
    realm.set_script_args(&script_args);
    let mut line = String::new();

    loop {
        if prompts {
            write!(output, "qjs> ").map_err(io_error)?;
            output.flush().map_err(io_error)?;
        }

        line.clear();
        let bytes = input.read_line(&mut line).map_err(io_error)?;
        if bytes == 0 {
            break;
        }

        let line_source = line.trim_end_matches(['\n', '\r']);
        let command = line_source.trim();
        if command.is_empty() {
            continue;
        }
        if matches!(command, ".exit" | ".quit") {
            break;
        }

        let result = realm.eval_with_resolver(line_source, &referrer, Box::new(FsResolver));
        match result {
            Ok(value) => {
                writeln!(output, "{}", format_value(&value, options.raw_output))
                    .map_err(io_error)?;
            }
            Err(error) if options.test262_error_format => {
                let error = format_test262_error(error);
                writeln!(output, "error: {}", error.message).map_err(io_error)?;
            }
            Err(error) => {
                writeln!(output, "error: {}", error.host_message()).map_err(io_error)?;
            }
        }
    }

    Ok(())
}

fn io_error(error: io::Error) -> CliError {
    CliError {
        message: error.to_string(),
    }
}

#[cfg(test)]
fn run_module(
    file: &str,
    prelude_path: Option<&str>,
    options: HostOptions,
) -> Result<(), CliError> {
    run_module_with_teardown(file, prelude_path, options, false)
}

fn run_module_with_teardown(
    file: &str,
    prelude_path: Option<&str>,
    options: HostOptions,
    skip_teardown: bool,
) -> Result<(), CliError> {
    let source = fs::read_to_string(file).map_err(|error| CliError {
        message: format!("failed to read `{file}`: {error}"),
    })?;
    let prelude = match prelude_path {
        Some(path) => Some(fs::read_to_string(path).map_err(|error| CliError {
            message: format!("failed to read prelude `{path}`: {error}"),
        })?),
        None => None,
    };
    let root_key = fs::canonicalize(file)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| file.to_owned());
    let runtime = cli_runtime()?;
    let result = {
        let realm = runtime.main_realm();
        if options.test262_host {
            realm.install_test262_host();
        }
        realm.eval_module(prelude.as_deref(), &source, &root_key, Box::new(FsResolver))
    };
    let outcome = match result {
        Ok(_) => Ok(()),
        Err(error) if options.test262_error_format => Err(format_test262_error(error)),
        Err(error) => Err(CliError {
            message: error.host_message(),
        }),
    };
    if skip_teardown {
        let _ = io::stdout().flush();
        std::mem::forget(runtime);
    }
    outcome
}

struct FsResolver;

impl ModuleResolver for FsResolver {
    fn resolve(
        &mut self,
        specifier: &qjs_runtime::JsString,
        referrer: &str,
    ) -> Result<qjs_runtime::ResolvedModule, ModuleResolveError> {
        let host_specifier = module_specifier_to_host_path(specifier)?;
        let display_specifier = module_specifier_to_utf8_lossy(specifier);
        let base_dir = Path::new(referrer)
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let candidate = base_dir.join(&host_specifier);
        let canonical = fs::canonicalize(&candidate).map_err(|error| ModuleResolveError {
            message: format!("Cannot resolve module '{display_specifier}': {error}"),
        })?;
        let key = canonical.to_string_lossy().into_owned();
        let bytes = fs::read(&canonical).map_err(|error| ModuleResolveError {
            message: format!("Cannot load module '{display_specifier}': {error}"),
        })?;
        let source = String::from_utf8_lossy(&bytes).into_owned();
        Ok(qjs_runtime::ResolvedModule { key, source, bytes })
    }
}

fn module_specifier_to_host_path(
    specifier: &qjs_runtime::JsString,
) -> Result<String, ModuleResolveError> {
    let display = module_specifier_to_utf8_lossy(specifier);
    char::decode_utf16(module_specifier_code_units(specifier))
        .map(|decoded| {
            decoded.map_err(|error| ModuleResolveError {
                message: format!(
                    "Cannot resolve module '{display}': isolated UTF-16 surrogate U+{:04X} is not a valid host path",
                    error.unpaired_surrogate()
                ),
            })
        })
        .collect()
}

fn format_test262_error(error: EvalError) -> CliError {
    CliError {
        message: format!(
            "kind={} type={} message={}",
            error.kind.as_str(),
            error.error_type_name(),
            error.host_message()
        ),
    }
}

fn format_value(value: &Value, raw_output: bool) -> String {
    if !raw_output {
        return format!("{value:?}");
    }
    match value.kind() {
        ValueKind::String => value
            .string_to_utf8_lossy()
            .expect("a String exposes host UTF-8"),
        ValueKind::Number => value.as_number().expect("a Number").to_string(),
        ValueKind::Boolean => value.as_boolean().expect("a Boolean").to_string(),
        ValueKind::Null => "null".to_owned(),
        ValueKind::Undefined => "undefined".to_owned(),
        ValueKind::Symbol | ValueKind::BigInt | ValueKind::Object => format!("{value:?}"),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Cursor,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    use qjs_runtime::{EvalError, ModuleResolver, Value};

    use super::{
        FsResolver, HostOptions, eval_script, format_test262_error, format_value, run_module,
        run_repl_with_io,
    };

    static TEST_DIRECTORY_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(label: &str) -> Self {
            let id = TEST_DIRECTORY_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("quickjs-rust-{label}-{}-{id}", std::process::id()));
            fs::create_dir(&path).expect("create isolated CLI test directory");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn formats_canonical_wtf16_as_host_utf8_bytes() {
        let scalar = Value::string_from_utf8("\u{F0000}");
        assert_eq!(
            format_value(&scalar, true).as_bytes(),
            [0xF3, 0xB0, 0x80, 0x80]
        );
        assert_eq!(
            format_value(&scalar, false).as_bytes(),
            [
                b'S', b't', b'r', b'i', b'n', b'g', b'(', b'\"', b'\\', b'u', b'{', b'f', b'0',
                b'0', b'0', b'0', b'}', b'\"', b')'
            ]
        );

        let lone = qjs_runtime::eval("String.fromCharCode(0xD800)")
            .expect("lone-surrogate source should evaluate");
        assert_eq!(format_value(&lone, true).as_bytes(), [0xEF, 0xBF, 0xBD]);
        assert_eq!(
            format_value(&lone, false).as_bytes(),
            [
                b'S', b't', b'r', b'i', b'n', b'g', b'(', b'\"', 0xEF, 0xBF, 0xBD, b'\"', b')'
            ]
        );
    }

    #[test]
    fn filesystem_resolver_loads_real_astral_filename_for_static_and_dynamic_imports() {
        let directory = TestDirectory::new("astral-module");
        let astral_filename = "\u{F0000}.mjs";
        fs::write(
            directory.path().join(astral_filename),
            "export const value = 42;",
        )
        .expect("write astral-named module");

        let root = directory.path().join("root.mjs");
        fs::write(
            &root,
            format!(
                "import {{ value }} from './{astral_filename}'; \
                 if (value !== 42) throw new Error('wrong static import');"
            ),
        )
        .expect("write static-import root");
        run_module(
            root.to_str().expect("UTF-8 root path"),
            None,
            HostOptions::default(),
        )
        .expect("static import should resolve the real astral filename");

        let dynamic_referrer = directory.path().join("dynamic.js");
        let result = eval_script(
            &format!(
                "let loaded = new Set(); \
                 import('./{astral_filename}').then(module => loaded.add(module.value)); \
                 loaded;"
            ),
            &["dynamic.js".to_owned()],
            dynamic_referrer.to_str().expect("UTF-8 dynamic referrer"),
            HostOptions::default(),
        )
        .expect("dynamic import evaluation should complete");
        assert_eq!(format!("{result:?}"), "Set(SetRef { len: 1 })");
    }

    #[test]
    fn filesystem_resolver_rejects_isolated_surrogate_specifier() {
        let value = qjs_runtime::eval("String.fromCharCode(0xD800) + '.mjs'")
            .expect("build canonical lone-surrogate specifier");
        let specifier = value.as_js_string().expect("expected string specifier");
        let mut resolver = FsResolver;
        let error = resolver
            .resolve(specifier, "/tmp/quickjs-rust-root.mjs")
            .expect_err("isolated surrogate must not alias a host filename");
        assert!(error.message.contains("isolated UTF-16 surrogate U+D800"));
    }

    #[test]
    fn script_args_preserve_strict_directives_hashbang_and_lexical_shadowing() {
        let args = vec!["case.js".to_owned(), "arg1".to_owned()];

        let strict = eval_script(
            "#!/usr/bin/env qjs\r\n/* header */\n\"use strict\";\n(function() { return this === undefined; })() + ':' + scriptArgs.join(',');",
            &args,
            "<eval>",
            HostOptions::default(),
        )
        .expect("strict script with hashbang should evaluate");
        assert_eq!(format_value(&strict, true), "true:case.js,arg1");

        let shadowed = eval_script(
            "let scriptArgs = 42; scriptArgs;",
            &args,
            "<eval>",
            HostOptions::default(),
        )
        .expect("lexical scriptArgs must not collide with host global");
        assert_eq!(shadowed, Value::number(42.0));
    }

    #[test]
    fn default_host_has_no_test262_globals_until_opted_in() {
        let clean = eval_script(
            "Object.getOwnPropertyNames(globalThis).filter(k => k.startsWith('__quickjsRust')).length",
            &["-e".to_owned()],
            "<eval>",
            HostOptions::default(),
        )
        .expect("clean realm check");
        assert_eq!(clean, Value::number(0.0));

        let opted_in = eval_script(
            "typeof __quickjsRustEvalScript + ':' + typeof __quickjsRustDetachArrayBuffer",
            &["-e".to_owned()],
            "<eval>",
            HostOptions {
                test262_host: true,
                ..HostOptions::default()
            },
        )
        .expect("test262 host realm check");
        assert_eq!(format_value(&opted_in, true), "function:function");
    }

    #[test]
    fn formats_test262_error_stage_and_real_constructor_type() {
        let parse = format_test262_error(EvalError::parse("expected identifier"));
        assert_eq!(
            parse.message,
            "kind=parse type=SyntaxError message=expected identifier"
        );

        let runtime = format_test262_error(EvalError::runtime_message(
            "throw statement executed: TypeError: incompatible receiver",
        ));
        assert_eq!(
            runtime.message,
            "kind=runtime type=TypeError message=throw statement executed: TypeError: incompatible receiver"
        );

        let test262 = format_test262_error(EvalError::runtime_message(
            "throw statement executed: Test262Error",
        ));
        assert_eq!(
            test262.message,
            "kind=runtime type=Test262Error message=throw statement executed: Test262Error"
        );

        let unspoofed = eval_script(
            "throw new Error('hello RangeError world');",
            &["-e".to_owned()],
            "<eval>",
            HostOptions::default(),
        )
        .expect_err("throw must fail");
        assert_eq!(
            format_test262_error(unspoofed).message,
            "kind=runtime type=Error message=throw statement executed: Error: hello RangeError world"
        );
    }

    #[test]
    fn repl_evaluates_lines_in_persistent_realm_without_reexecuting_prior_lines() {
        let mut input = Cursor::new("let count = 0\ncount += 1\n1 + 2\ncount\n.exit\n");
        let mut output = Vec::new();
        let options = HostOptions {
            raw_output: true,
            ..HostOptions::default()
        };

        run_repl_with_io(&mut input, &mut output, false, options)
            .expect("repl should evaluate input");

        assert_eq!(String::from_utf8(output).unwrap(), "undefined\n1\n3\n1\n");
    }

    #[test]
    fn repl_reports_errors_and_continues() {
        let mut input = Cursor::new("missingName\n1 + 1\n.quit\n");
        let mut output = Vec::new();
        let options = HostOptions {
            raw_output: true,
            ..HostOptions::default()
        };

        run_repl_with_io(&mut input, &mut output, false, options)
            .expect("repl should keep reading after evaluation errors");

        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("error:"));
        assert!(output.ends_with("2\n"));
    }

    #[test]
    fn repl_keeps_successful_input_declarations() {
        let mut input = Cursor::new("let answer = 41\nanswer + 1\n.quit\n");
        let mut output = Vec::new();
        let options = HostOptions {
            raw_output: true,
            ..HostOptions::default()
        };

        run_repl_with_io(&mut input, &mut output, false, options)
            .expect("repl should evaluate later input with earlier declarations");

        assert_eq!(String::from_utf8(output).unwrap(), "undefined\n42\n");
    }

    #[test]
    fn cli_16mib_thread_catches_native_callback_stack_overflow() {
        std::thread::Builder::new()
            .name("qjs-main".into())
            .stack_size(super::CLI_THREAD_STACK_BYTES)
            .spawn(|| {
                let value = eval_script(
                    "let caught = false; var fn = function () { [1].forEach(fn); }; try { fn(); } catch (e) { caught = e instanceof RangeError; } caught;",
                    &["-e".to_owned()],
                    "<eval>",
                    HostOptions::default(),
                )
                .expect("CLI recursion should catch RangeError cleanly");
                assert_eq!(value, Value::boolean(true));
            })
            .expect("spawn 16 MiB qjs-main thread")
            .join()
            .expect("join 16 MiB qjs-main thread");
    }
}
